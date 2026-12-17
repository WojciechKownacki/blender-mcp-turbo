//! Carries out tool calls: most go to Blender, a few are answered here.

use crate::catalog::{Catalog, Row};
use crate::link::{self, Link, Outcome, Request, lock};
use crate::mcp::Call;
use crate::{check, compare, picture, session, setup, steps};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::thread;

pub enum Reply {
    /// A JSON object.
    Data(String),
    /// Base64, and a JSON object that describes the picture.
    Picture { jpeg: String, info: String },
    /// What went wrong, as a JSON object or plain text.
    Problem(String),
}

#[derive(Default)]
pub struct State {
    link: Mutex<Option<Arc<Link>>>,
    /// The process that the client chose, if it chose one.
    selected: Mutex<Option<u32>>,
    /// Search index of the Blender with this process number.
    catalog: Mutex<Option<(u32, Arc<Catalog>)>>,
}

const NOT_RUNNING: &str = "no running Blender with the Blender MCP add-on was found. If Blender is \
closed, call setup with action 'start'. If it is open, the add-on is missing or turned off: call \
setup with action 'install'";

impl State {
    /// The current connection, or a new one to the most recently started Blender.
    fn link(&self, client: &str) -> Result<Arc<Link>, String> {
        let mut current = lock(&self.link);
        if let Some(link) = current.as_ref().filter(|link| link.is_alive()) {
            return Ok(Arc::clone(link));
        }
        let selected = *lock(&self.selected);
        let mut refusal = None;
        for session in session::list() {
            if selected.is_some_and(|pid| pid != session.pid) {
                continue;
            }
            match Link::connect(&session, client) {
                Ok(link) => {
                    *current = Some(Arc::clone(&link));
                    return Ok(link);
                }
                // Nothing listens there any more: Blender crashed and left its file behind.
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionRefused | ErrorKind::TimedOut
                    ) =>
                {
                    fs::remove_file(&session.file).ok();
                }
                Err(error) => refusal = Some(error.to_string()),
            }
        }
        Err(refusal.unwrap_or_else(|| match selected {
            Some(pid) => {
                format!("the selected Blender ({pid}) was closed; select another one with session")
            }
            None => NOT_RUNNING.into(),
        }))
    }
}

/// Sends a request to Blender and passes the call on to `finish` with the outcome.
fn forward(
    call: Call,
    link: &Arc<Link>,
    method: &'static str,
    (params, body): (String, Vec<u8>),
    finish: impl FnOnce(Call, Outcome) + Send + 'static,
) {
    let (server, id) = (Arc::clone(&call.server), call.id.clone());
    let number = link.send(Request {
        method,
        params,
        body,
        on_progress: call.reporter(),
        on_done: Box::new(move |outcome| finish(call, outcome)),
    });
    server.note_work(&id, link, number);
}

fn answer_data(call: Call, outcome: Outcome) {
    call.answer(match outcome {
        Ok((data, _)) => Reply::Data(data),
        Err(problem) => Reply::Problem(problem),
    });
}

fn answer_picture(call: Call, outcome: Outcome) {
    #[derive(Deserialize)]
    struct Answer<'a> {
        #[serde(borrow)]
        info: &'a RawValue,
        picture: picture::Tiles,
    }
    let (data, body) = match outcome {
        Ok(answer) => answer,
        Err(problem) => return call.answer(Reply::Problem(problem)),
    };
    if body.is_empty() {
        return call.answer(Reply::Data(data)); // a video or numbered frames: only their path
    }
    // Encoding takes milliseconds; other answers should not wait behind it.
    thread::spawn(move || {
        let picture = serde_json::from_str(&data)
            .map_err(|error| error.to_string())
            .and_then(|Answer { info, picture }| Ok((picture::encode(&picture, &body)?, info)));
        call.answer(match picture {
            Ok((jpeg, info)) => Reply::Picture {
                jpeg: picture::base64(&jpeg),
                info: info.get().to_owned(),
            },
            Err(problem) => Reply::Problem(problem),
        });
    });
}

fn answer_comparison(call: Call, outcome: Outcome) {
    let (data, body) = match outcome {
        Ok(answer) => answer,
        Err(problem) => return call.answer(Reply::Problem(problem)),
    };
    thread::spawn(move || {
        call.answer(match compare::compare(&data, &body) {
            Ok((jpeg, info)) => Reply::Picture {
                jpeg: picture::base64(&jpeg),
                info,
            },
            Err(problem) => Reply::Problem(problem),
        });
    });
}

/// The overview of the scene. Meshes to be checked arrive as arrays and leave as a report.
fn answer_scene(call: Call, outcome: Outcome) {
    match outcome {
        Ok((data, body)) if !body.is_empty() => {
            thread::spawn(move || {
                call.answer(match check_meshes(&data, &body) {
                    Ok(data) => Reply::Data(data),
                    Err(problem) => Reply::Problem(problem),
                });
            });
        }
        outcome => answer_data(call, outcome),
    }
}

fn check_meshes(data: &str, body: &[u8]) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Place {
        at: usize,
        vertices: usize,
        corners: usize,
        faces: usize,
        loose_edges: usize,
    }
    let mut scene: Value = serde_json::from_str(data).map_err(|error| error.to_string())?;
    let mut seen: HashMap<(&[u8], usize), Value> = HashMap::new();
    for object in scene["objects"].as_array_mut().into_iter().flatten() {
        let Ok(place) = serde_json::from_value::<Place>(object["mesh"].clone()) else {
            continue;
        };
        let words = place.vertices * 3 + place.corners + place.faces;
        let bytes = body.get(place.at..place.at + words * 4);
        let bytes = bytes.ok_or("Blender sent too little")?;
        if let Some(twin) = seen.get(&(bytes, place.loose_edges)) {
            object["mesh"] = json!({ "same_as": twin });
            continue;
        }
        seen.insert((bytes, place.loose_edges), object["name"].clone());
        let words: Vec<u32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        let (points, rest) = words.split_at(place.vertices * 3);
        let (corners, starts) = rest.split_at(place.corners);
        let vertices: Vec<[f32; 3]> = points
            .as_chunks::<3>()
            .0
            .iter()
            .map(|point| point.map(f32::from_bits))
            .collect();
        object["mesh"] = check::Arrays {
            vertices: &vertices,
            corners,
            starts,
            loose_edges: place.loose_edges,
        }
        .report()?;
    }
    Ok(scene.to_string())
}

pub fn dispatch(call: Call, tool: &'static str, arguments: &str) {
    // Mistakes in the geometry show up whether or not Blender runs.
    let payload = match tool {
        "run" => steps::fast(arguments).map_or_else(|| steps::compile(arguments), Ok),
        _ => Ok((arguments.to_owned(), Vec::new())),
    };
    let payload = match payload {
        Ok(payload) => payload,
        Err(problem) => return call.answer(Reply::Problem(problem)),
    };
    match tool {
        "session" => return sessions(call, &payload.0),
        "setup" => {
            thread::spawn(move || run_setup(call, &payload.0));
            return;
        }
        _ => {}
    }
    let link = match call.server.state.link(&call.client) {
        Ok(link) => link,
        Err(problem) => return call.answer(Reply::Problem(problem)),
    };
    match tool {
        "search" => search(call, &link, &payload.0),
        "compare" => forward(call, &link, tool, payload, answer_comparison),
        "view" | "render" => forward(call, &link, tool, payload, answer_picture),
        "inspect" => forward(call, &link, "read", payload, answer_data),
        "scene" => forward(call, &link, tool, payload, answer_scene),
        _ => forward(call, &link, tool, payload, answer_data),
    }
}

// --- search -----------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    kind: Option<String>,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    8
}

fn search(call: Call, link: &Arc<Link>, arguments: &str) {
    let search: Search = match serde_json::from_str(arguments) {
        Ok(search) => search,
        Err(error) => return call.answer(Reply::Problem(error.to_string())),
    };
    let pid = link.hello.pid;
    let known = lock(&call.server.state.catalog)
        .as_ref()
        .filter(|(owner, _)| *owner == pid)
        .map(|(_, catalog)| Arc::clone(catalog));
    if let Some(catalog) = known {
        return search_in(call, link, &catalog, &search);
    }
    let same = Arc::clone(link);
    let nothing = ("{}".to_owned(), Vec::new());
    forward(
        call,
        link,
        "index",
        nothing,
        move |call, outcome| match outcome.and_then(|(data, _)| Catalog::parse(&data)) {
            Ok(catalog) => {
                let catalog = Arc::new(catalog);
                *lock(&call.server.state.catalog) = Some((pid, Arc::clone(&catalog)));
                search_in(call, &same, &catalog, &search);
            }
            Err(problem) => call.answer(Reply::Problem(problem)),
        },
    );
}

fn search_in(call: Call, link: &Arc<Link>, catalog: &Catalog, search: &Search) {
    let kind = search.kind.as_deref();
    let mut found = catalog.search(&search.query, kind, search.limit.clamp(1, 50));
    if let Some(exact) = catalog.exact(&search.query, kind) {
        found.retain(|row| !std::ptr::eq(*row, exact));
        found.insert(0, exact);
    }
    let Some(first) = found.first() else {
        let message = format!(
            "nothing matches {:?}; try other words for the same thing",
            search.query
        );
        return call.answer(Reply::Problem(message));
    };
    let brief = |row: &&Row| {
        let about: String = row.about.chars().take(120).collect();
        let mut entry = json!({ "kind": row.kind, "id": row.id, "name": row.name, "about": about });
        let properties = Catalog::properties(row, &search.query);
        if !properties.is_empty() {
            entry["properties"] = properties.into();
        }
        entry
    };
    let matches: Vec<Value> = found.iter().map(brief).collect();
    let params = json!({ "kind": first.kind, "id": first.id }).to_string();
    let request = (params, Vec::new());
    forward(call, link, "details", request, move |call, outcome| {
        let details = match &outcome {
            Ok((details, _)) => details,
            Err(problem) => problem,
        };
        let matches = Value::from(matches);
        call.answer(Reply::Data(format!(
            r#"{{"matches":{matches},"details":{details}}}"#
        )));
    });
}

// --- sessions and setup --------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionArguments {
    select: Option<u32>,
}

fn sessions(call: Call, arguments: &str) {
    let select = match serde_json::from_str(arguments) {
        Ok(SessionArguments { select }) => select,
        Err(error) => return call.answer(Reply::Problem(error.to_string())),
    };
    let state = &call.server.state;
    if let Some(pid) = select {
        if !session::list().iter().any(|session| session.pid == pid) {
            let message = format!("no Blender with pid {pid} is running with the add-on");
            return call.answer(Reply::Problem(message));
        }
        *lock(&state.selected) = Some(pid);
        if let Some(old) = lock(&state.link).take() {
            old.close();
        }
    }
    let current = state.link(&call.client);
    let in_use = current.as_ref().ok().map(|link| link.hello.pid);
    let running: Vec<Value> = session::list()
        .iter()
        .filter_map(|session| {
            // A new connection, because the open file may have changed since the last one.
            let link = Link::connect(session, &call.client).ok()?;
            link.close();
            let hello = &link.hello;
            let file = if hello.file.is_empty() {
                "(not saved yet)"
            } else {
                &hello.file
            };
            Some(json!({
                "pid": session.pid,
                "blender": hello.blender,
                "addon": hello.addon,
                "file": file,
                "background": hello.background,
                "in_use": in_use == Some(session.pid),
            }))
        })
        .collect();
    let mut answer = json!({ "running": running, "server": env!("CARGO_PKG_VERSION") });
    if let Err(problem) = current {
        answer["problem"] = problem.into();
        answer["installed"] = setup::find_blenders().into();
    }
    call.answer(Reply::Data(answer.to_string()));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupArguments {
    action: String,
    blender: Option<String>,
}

fn run_setup(call: Call, arguments: &str) {
    let outcome = serde_json::from_str(arguments)
        .map_err(|error| error.to_string())
        .and_then(|SetupArguments { action, blender }| {
            let blender = setup::choose_blender(blender.as_deref())?;
            match action.as_str() {
                "install" => setup::install(&blender),
                "start" => setup::start(&blender, &call.client),
                _ => Err("action must be install or start".into()),
            }
        });
    call.answer(match outcome {
        Ok(message) => Reply::Data(json!({ "done": message }).to_string()),
        Err(problem) => Reply::Problem(link::error_json(problem)),
    });
}
