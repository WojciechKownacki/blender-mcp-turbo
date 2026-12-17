//! The whole chain against a real Blender.
//!
//! Open a Blender with the add-on and an empty scene that may be lost, then run
//! `cargo test --test live -- --ignored`. BLENDER_MCP_HOME selects a separate Blender.

mod common;

use common::{Client, read_frame, write_frame};
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{env, fs, process};

const CODEX: &str = "codex-mcp-client";
const CLAUDE: &str = "claude-code";

/// The tests share one Blender, so they take turns. Each begins with an empty scene.
fn blender(name: &str) -> (MutexGuard<'static, ()>, Client) {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut client = Client::start(name, None);
    client.call("replace_file", json!({ "action": "new" }));
    (turn, client)
}

/// The session file of the Blender that the tests use.
fn session() -> Value {
    let home = env::var_os("BLENDER_MCP_HOME").expect("set BLENDER_MCP_HOME");
    let entry = fs::read_dir(PathBuf::from(home).join("sessions"))
        .unwrap()
        .next();
    serde_json::from_slice(&fs::read(entry.unwrap().unwrap().path()).unwrap()).unwrap()
}

fn raw_connection() -> TcpStream {
    let port = session()["port"].as_u64().unwrap() as u16;
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(common::PATIENCE)).unwrap();
    stream
}

fn welcome(stream: &mut TcpStream) {
    let hello = json!({ "token": session()["token"], "client": "test", "server": 1 });
    write_frame(stream, &hello.to_string(), &[]);
    assert!(read_frame(stream).unwrap().0["hello"].is_object());
}

fn same(got: &Value, wanted: &Value) -> bool {
    match (got, wanted) {
        (Value::Array(got), Value::Array(wanted)) => {
            got.len() == wanted.len() && got.iter().zip(wanted).all(|(a, b)| same(a, b))
        }
        (Value::Number(got), Value::Number(wanted)) => {
            (got.as_f64().unwrap() - wanted.as_f64().unwrap()).abs() < 1e-4
        }
        _ => got == wanted,
    }
}

#[test]
#[ignore = "needs a running Blender"]
fn every_area_of_blender_can_be_reached() {
    let (_turn, mut client) = blender(CODEX);
    let areas: Vec<Value> = serde_json::from_str(include_str!("areas.json")).unwrap();
    let mut wrong = Vec::new();
    for area in &areas {
        client.call("replace_file", json!({ "action": "new" }));
        let result = client.raw("run", json!({ "steps": area["steps"] }));
        if result["isError"] == true {
            wrong.push(format!(
                "{}: {}",
                area["area"], result["content"][0]["text"]
            ));
            continue;
        }
        for (path, wanted) in area["expect"].as_object().unwrap() {
            let got = client.value(path);
            if !same(&got, wanted) {
                wrong.push(format!("{}: {path} is {got}", area["area"]));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
#[ignore = "needs a running Blender"]
fn pictures_arrive_as_jpeg_and_first() {
    let (_turn, mut client) = blender(CLAUDE);
    client.run(json!([{ "op": "sphere", "name": "Ball", "radius": 1 }]));
    for angles in [json!(["persp"]), json!(["front", "top", [30, 20]])] {
        let result = client.raw("view", json!({ "angles": angles, "size": [128, 96] }));
        assert_eq!(result["content"][0]["mimeType"], "image/jpeg");
        assert!(
            result["content"][0]["data"]
                .as_str()
                .unwrap()
                .starts_with("/9j/")
        );
        assert!(result["structuredContent"].is_null());
        let info = result["content"][1]["text"].as_str().unwrap();
        assert!(info.contains(r#""max":[1.0,1.0,1.0]"#), "{info}");
    }
    assert!(
        client
            .fail("view", json!({ "angles": ["frnt"] }))
            .contains("front")
    );
}

/// Draws the scene from each angle and says where the red and the green object lie in the picture.
const CENTRES: &str = r#"
import sys, numpy as np
look = next(m for n, m in sys.modules.items() if n.endswith('blender_mcp.look'))
objects = [bpy.data.objects['Red'], bpy.data.objects['Green']]
width, height = 160, 120
def centre(picture, colour):
    rows = np.frombuffer(memoryview(picture).cast('B'), np.uint8).reshape(height, width, 4).astype(int)
    found = np.nonzero(colour(rows[..., 0], rows[..., 1], rows[..., 2]))
    return found[1].mean(), height - 1 - found[0].mean()  # the rows come from the bottom up
result = {}
for angle in ['front', 'back', 'right', 'left', 'top', 'bottom', [0, 90], [90, 90], [0, -90]]:
    picture = look._shoot([angle], objects, (width, height), {'type': 'MATERIAL'})[0][0]
    red = centre(picture, lambda r, g, b: (r > g + 50) & (r > b + 50))
    green = centre(picture, lambda r, g, b: (g > r + 40) & (g > b + 40))
    result[str(angle)] = [round(red[0] - green[0]), round(red[1] - green[1])]
result
"#;

/// The views of Blender's numpad: front has X to the right, right has Y to the right, top has X to
/// the right and Y up the picture. Red lies at X=3, green at Y=3. Each entry is the direction of
/// red seen from green in the picture, to the right and down; 0 means about the same place.
#[test]
#[ignore = "needs a running Blender"]
fn every_view_looks_from_the_side_that_its_name_says() {
    let (_turn, mut client) = blender(CLAUDE);
    client.run(json!([
        { "op": "box", "name": "Red", "location": [3, 0, 0], "size": 1 },
        { "op": "material", "name": "MRed", "color": [1, 0, 0], "target": "Red" },
        { "op": "cylinder", "name": "Green", "location": [0, 3, 0], "radius": 0.5, "height": 1 },
        { "op": "material", "name": "MGreen", "color": [0, 1, 0], "target": "Green" },
    ]));
    let found = client.call("python", json!({ "code": CENTRES }))["result"].clone();
    let wanted = [
        ("front", (1, 0)),
        ("back", (-1, 0)),
        ("right", (-1, 0)),
        ("left", (1, 0)),
        ("top", (1, 1)),
        ("bottom", (1, -1)),
        ("[0, 90]", (1, 1)),
        ("[90, 90]", (-1, 1)),
        ("[0, -90]", (1, -1)),
    ];
    let mut wrong = Vec::new();
    for (angle, (right, down)) in wanted {
        let seen = found[angle]
            .as_array()
            .unwrap_or_else(|| panic!("{angle}: {found}"));
        let (dx, dy) = (seen[0].as_i64().unwrap(), seen[1].as_i64().unwrap());
        // About a third of the picture is far from "the same place" and near enough to "clearly apart".
        let fits = |difference: i64, side: i64, sign: i64| match sign {
            0 => difference.abs() < side / 5,
            _ => difference * sign > side / 4,
        };
        if !fits(dx, 160, right) || !fits(dy, 120, down) {
            wrong.push(format!("{angle}: red is ({dx}, {dy}) from green"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
#[ignore = "needs a running Blender"]
fn a_failing_step_is_named_and_the_earlier_ones_stay() {
    let (_turn, mut client) = blender(CODEX);
    let steps = json!([
        { "op": "empty", "name": "One" },
        { "op": "edit", "target": "Onw", "move": [0, 0, 1] },
        { "op": "empty", "name": "Two" },
    ]);
    let problem = client.fail("run", json!({ "steps": steps }));
    let problem: Value = serde_json::from_str(&problem).unwrap();
    assert_eq!(problem["completed"], 1);
    assert!(
        problem["message"]
            .as_str()
            .unwrap()
            .contains("did you mean 'One'")
    );
    assert_eq!(client.value("data.objects"), json!(["One"]));
}

#[test]
#[ignore = "needs a running Blender"]
fn two_assistants_at_once_do_not_mix() {
    let (_turn, mut codex) = blender(CODEX);
    let work = |client: &mut Client, letter: &str| {
        for number in 0..100 {
            let name = format!("{letter}{number}");
            let made = client.run(json!([{ "op": "empty", "name": name }]));
            assert_eq!(made["results"][0]["name"], *name);
        }
        let found = client.call("scene", json!({ "name": format!("{letter}*") }));
        assert_eq!(found["matching"], 100);
    };
    let mut claude = Client::start(CLAUDE, None);
    std::thread::scope(|scope| {
        scope.spawn(|| work(&mut codex, "x"));
        scope.spawn(|| work(&mut claude, "y"));
    });

    // Without a pause in between, but still two undo steps, each for its owner only.
    codex.run(json!([{ "op": "empty", "name": "codex" }]));
    claude.run(json!([{ "op": "empty", "name": "claude" }]));
    if codex.call("session", json!({}))["running"][0]["background"] == true {
        return; // Blender keeps no undo history without a window
    }
    assert!(codex.fail("undo", json!({})).contains("Claude"));
    claude.call("undo", json!({}));
    let names = codex.value("data.objects").to_string();
    assert!(names.contains("\"codex\"") && !names.contains("\"claude\""));
    codex.call("undo", json!({}));
    assert!(
        !codex
            .value("data.objects")
            .to_string()
            .contains("\"codex\"")
    );
}

/// Requests that follow each other at once still get an undo step each, and a request that only
/// looks at the scene gets none.
#[test]
#[ignore = "needs a running Blender"]
fn undo_takes_back_the_last_request_and_nothing_before_it() {
    let (_turn, mut client) = blender(CODEX);
    if client.call("session", json!({}))["running"][0]["background"] == true {
        return; // Blender keeps no undo history without a window
    }
    let boxes = |first: usize, count: usize| {
        let step = |i: usize| {
            json!({ "op": "box", "name": format!("b{i}"), "size": 0.5,
            "location": [i % 50 * 2, i / 50 * 2, 0] })
        };
        Value::Array((first..first + count).map(step).collect())
    };
    let objects = |client: &mut Client| {
        client.call("scene", json!({ "limit": 1 }))["matching"]
            .as_u64()
            .unwrap() as usize
    };
    for base in [10, 500, 2000] {
        client.call("replace_file", json!({ "action": "new" }));
        client.run(boxes(0, base));
        client.run(boxes(base, 5)); // right after the first, and still its own step
        let counted = client.call("python", json!({ "code": "len(bpy.data.objects)" }));
        assert_eq!(counted["result"], base + 5);
        let began = Instant::now();
        let undone = client.call("undo", json!({}));
        assert!(began.elapsed() < Duration::from_secs(2));
        assert_eq!(undone["undone"].as_array().unwrap().len(), 1, "{undone}");
        assert_eq!(objects(&mut client), base);
        client.call("undo", json!({}));
        assert_eq!(objects(&mut client), 0);
    }
    // Code that changes something has a step of its own; code that only reads has none.
    client.call("replace_file", json!({ "action": "new" }));
    client.run(boxes(0, 5));
    client.call(
        "python",
        json!({ "code": "bpy.data.objects['b0'].location.x = 9" }),
    );
    client.call(
        "python",
        json!({ "code": "bpy.data.objects['b0'].location.x" }),
    );
    client.call("undo", json!({}));
    assert_eq!(client.value("data.objects[\"b0\"].location.x"), json!(0.0));
    assert_eq!(objects(&mut client), 5);
    client.call("undo", json!({}));
    assert_eq!(objects(&mut client), 0);
}

#[test]
#[ignore = "needs a running Blender"]
fn a_long_call_reports_progress_and_can_be_cancelled() {
    let (_turn, mut client) = blender(CODEX);
    let step = json!({ "op": "sphere", "quads": 8, "name": "Many" });
    let steps = vec![step; 3000];
    let id = client.submit(
        "tools/call",
        json!({ "name": "run", "arguments": { "steps": steps }, "_meta": { "progressToken": 7 } }),
    );
    let progress = client
        .wait(common::PATIENCE, |message| {
            message["method"] == "notifications/progress"
        })
        .unwrap();
    assert_eq!(progress["params"]["progressToken"], 7);
    assert_eq!(progress["params"]["total"], 3000);
    client.notify("notifications/cancelled", json!({ "requestId": id }));
    let mut count = || {
        client.call("scene", json!({ "limit": 1 }))["matching"]
            .as_u64()
            .unwrap()
    };
    let made = count();
    assert!((1..3000).contains(&made), "{made}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(), made);
    assert!(
        client
            .wait(Duration::ZERO, |message| message["id"] == id)
            .is_none()
    );
}

#[test]
#[ignore = "needs a running Blender"]
fn python_returns_values_and_can_be_stopped() {
    let (_turn, mut client) = blender(CODEX);
    let answer = client.call("python", json!({ "code": "print('hi')\nx = 2\nx * 21" }));
    assert_eq!(answer, json!({ "result": 42, "output": "hi\n" }));
    let began = Instant::now();
    let endless = json!({ "code": "while True: pass", "timeout": 0.5 });
    assert!(client.fail("python", endless).contains("0.5 s"));
    let endless = json!({ "name": "python", "arguments": { "code": "while True: pass" } });
    let id = client.submit("tools/call", endless);
    std::thread::sleep(Duration::from_millis(300));
    client.notify("notifications/cancelled", json!({ "requestId": id }));
    client.run(json!([{ "op": "empty" }]));
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[test]
#[ignore = "needs a running Blender"]
fn strangers_are_turned_away() {
    let (_turn, mut client) = blender(CODEX);
    for hello in [r#"{"token":"wrong"}"#, "{}", "[]", "not json"] {
        let mut stream = raw_connection();
        write_frame(&mut stream, hello, &[]);
        let answer = read_frame(&mut stream).unwrap().0;
        assert!(answer["hello"].is_null() && answer["error"].is_string());
        assert!(read_frame(&mut stream).is_none());
    }
    // A request before the token, and a hello that is far too long.
    let mut stream = raw_connection();
    write_frame(&mut stream, r#"{"id":1,"method":"scene","params":{}}"#, &[]);
    assert_eq!(read_frame(&mut stream).unwrap().0["error"], "unauthorized");
    let mut stream = raw_connection();
    write_frame(&mut stream, &"x".repeat(5000), &[]);
    assert!(read_frame(&mut stream).is_none_or(|(answer, _)| answer["error"].is_string()));
    client.call("scene", json!({}));
}

#[test]
#[ignore = "needs a running Blender"]
fn broken_frames_and_lost_clients_leave_blender_working() {
    use std::io::Write;
    let (_turn, mut client) = blender(CODEX);
    // Text with more bytes than a frame prefix: if the connection is closed with part of it unread,
    // Windows resets it, and about one answer in ten is lost. So it is tried many times.
    for _ in 0..40 {
        let mut stream = raw_connection();
        welcome(&mut stream);
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        assert!(read_frame(&mut stream).unwrap().0["error"].is_string());
    }

    let mut stream = raw_connection();
    welcome(&mut stream);
    let mut huge = b"BMC1".to_vec();
    huge.extend(u32::MAX.to_le_bytes());
    huge.extend(u64::MAX.to_le_bytes());
    stream.write_all(&huge).unwrap();
    let answer = read_frame(&mut stream).unwrap().0;
    assert!(answer["error"].as_str().unwrap().contains("too large"));

    // Gone in the middle of a frame.
    let mut stream = raw_connection();
    welcome(&mut stream);
    let mut half = b"BMC1".to_vec();
    half.extend(1000u32.to_le_bytes());
    half.extend(0u64.to_le_bytes());
    half.extend(b"{\"id\":1");
    stream.write_all(&half).unwrap();
    drop(stream);

    // Gone while its steps run: they stop.
    let mut stream = raw_connection();
    welcome(&mut stream);
    let steps = vec![json!({ "op": "empty", "name": "orphan" }); 20_000];
    let request = json!({ "id": 1, "method": "run", "params": { "steps": steps } });
    write_frame(&mut stream, &request.to_string(), &[]);
    std::thread::sleep(Duration::from_millis(400));
    drop(stream);
    client.run(json!([{ "op": "empty", "name": "after" }]));
    let left = client.call("scene", json!({ "name": "orphan*", "limit": 1 }));
    assert!(left["matching"].as_u64().unwrap() < 20_000);
}

#[test]
#[ignore = "needs a running Blender"]
fn steps_cannot_run_code_or_touch_what_is_not_the_scene() {
    let (_turn, mut client) = blender(CODEX);
    let folder = env::temp_dir().join(format!("blender-mcp-live-{}", process::id()));
    fs::create_dir_all(&folder).unwrap();
    let proof = folder.join("proof.txt");
    let code = format!("open({proof:?}, 'w').close()");
    client.run(json!([{ "op": "box", "name": "Box" }]));
    let mut refused = |step: Value| client.fail("run", json!({ "steps": [step] }));
    refused(
        json!({ "op": "op", "id": "wm.context_set_value", "args": { "data_path": "x", "value": code } }),
    );
    refused(json!({ "op": "op", "id": "script.python_file_run", "args": { "filepath": "x" } }));
    refused(json!({ "op": "op", "id": "node.add_node",
        "args": { "type": "ShaderNodeValue", "settings": [{ "name": "name", "value": code }] } }));
    refused(json!({ "op": "op", "id": "wm.save_as_mainfile", "args": { "filepath": "x" } }));
    refused(json!({ "op": "set", "path": "context.preferences.view.ui_scale", "value": 2 }));
    refused(
        json!({ "op": "keys", "path": "preferences.view", "property": "ui_scale", "keys": [[1, 2]] }),
    );
    refused(json!({ "op": "call", "path": "data.texts.new(1)" }));
    refused(json!({ "op": "call", "path": "data.objects[\"Box\"].__class__" }));
    client.fail("inspect", json!({ "paths": ["window_manager.clipboard"] }));

    // A driver may hold an expression, but Blender runs it as Python only if the user allowed that.
    client.run(json!([
        { "op": "call", "path": "data.objects[\"Box\"].driver_add", "args": ["location", 0], "as": "curve" },
        { "op": "set", "path": "curve.driver.expression", "value": format!("__import__('builtins').{code}") },
    ]));
    client.raw("view", json!({ "size": [64, 64] }));
    assert!(!proof.exists());

    // Files that exist stay as they are.
    let file = folder.join("model.stl");
    let path = file.to_string_lossy();
    client.call(
        "file",
        json!({ "action": "export", "path": path, "target": "Box" }),
    );
    let before = fs::metadata(&file).unwrap().modified().unwrap();
    assert!(
        client
            .fail("file", json!({ "action": "export", "path": path }))
            .contains("exists")
    );
    assert!(
        client
            .fail("file", json!({ "action": "save" }))
            .contains("never been saved")
    );
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), before);
    client.call("replace_file", json!({ "action": "export", "path": path }));
    fs::remove_dir_all(&folder).ok();
}

/// Blender ends interactive operators when it loads a file, and some of them crash it then.
/// Adding a strip is such a case: even without the mouse it ends in a drag, unless told not to.
#[test]
#[ignore = "needs a running Blender"]
fn nothing_interactive_stays_behind() {
    let (_turn, mut client) = blender(CODEX);
    for kind in ["COLOR", "TEXT", "ADJUSTMENT"] {
        client.run(json!([{ "op": "op", "id": "sequencer.effect_strip_add",
            "args": { "type": kind, "length": 10, "move_strips_after_add": true } }]));
    }
    if client.value("window_manager.windows") == json!([]) {
        return;
    }
    let running = "window_manager.windows[0].modal_operators";
    assert_eq!(client.value(running), json!([]));
    client.call("replace_file", json!({ "action": "new" }));
    let mouse_only = json!([{ "op": "op", "id": "view3d.edit_mesh_extrude_individual_move" }]);
    assert!(
        client
            .fail("run", json!({ "steps": mouse_only }))
            .contains("mouse")
    );
}

#[test]
#[ignore = "needs a running Blender"]
fn common_wishes_are_found() {
    let (_turn, mut client) = blender(CLAUDE);
    for (query, wanted) in [
        ("round corners", "BEVEL"),
        ("noise texture", "ShaderNodeTexNoise"),
        ("boolean difference", "BOOLEAN"),
        ("smart uv project", "uv.smart_project"),
        ("cloth simulation", "CLOTH"),
        ("copy location constraint", "COPY_LOCATION"),
        ("inverse kinematics", "IK"),
        ("merge vertices by distance", "mesh.remove_doubles"),
        ("voxel remesh", "object.voxel_remesh"),
        ("color ramp", "ShaderNodeValToRGB"),
        ("glare bloom", "CompositorNodeGlare"),
        ("depth of field", "CameraDOFSettings"),
    ] {
        let found = client.call("search", json!({ "query": query }))["matches"].clone();
        let ids: Vec<&Value> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| &entry["id"])
            .collect();
        assert!(
            ids.iter().take(6).any(|id| *id == wanted),
            "{query}: {ids:?}"
        );
    }
    let exact = client.call("search", json!({ "query": "bpy.ops.mesh.subdivide" }));
    assert_eq!(exact["details"]["id"], "mesh.subdivide");
    assert!(exact["details"]["parameters"]["number_cuts"].is_string());
}

/// A flat sheet of 10 by 10 squares, each of two triangles, and one triangle that is as large as
/// the whole sheet is wide, a hundred times the area of the others.
#[test]
#[ignore = "needs a running Blender"]
fn a_triangle_far_larger_than_the_rest_is_reported() {
    let (_turn, mut client) = blender(CODEX);
    let at = |x: u32, y: u32| y * 11 + x;
    let mut vertices: Vec<Value> = (0..=10)
        .flat_map(|y| (0..=10).map(move |x| json!([x, y, 0])))
        .collect();
    let mut faces: Vec<Value> = (0..10)
        .flat_map(|y| (0..10).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            [
                json!([at(x, y), at(x + 1, y), at(x + 1, y + 1)]),
                json!([at(x, y), at(x + 1, y + 1), at(x, y + 1)]),
            ]
        })
        .collect();
    let mut sheet = |name: &str, huge: bool| {
        if huge {
            vertices.extend([json!([20, 0, 0]), json!([220, 0, 0]), json!([20, 200, 0])]);
            faces.push(json!([121, 122, 123]));
        }
        let made = json!([{ "op": "mesh", "name": name, "vertices": vertices, "faces": faces }]);
        client.run(made);
    };
    sheet("Fine", false);
    sheet("Huge", true);
    let report = client.call("scene", json!({ "type": "MESH", "check": "mesh" }));
    for object in report["objects"].as_array().unwrap() {
        let found = &object["mesh"]["oversized_triangles"];
        match object["name"].as_str().unwrap() {
            "Fine" => assert!(found.is_null(), "{object}"),
            _ => assert_eq!(found["count"], 1, "{object}"),
        }
    }
}

/// A long list is never cut off without a word: it says how many there are and where the next page starts.
#[test]
#[ignore = "needs a running Blender"]
fn a_long_list_says_how_to_get_the_next_page() {
    let (_turn, mut client) = blender(CODEX);
    let steps: Vec<Value> = (0..300)
        .map(|i| json!({ "op": "empty", "name": format!("e{i:03}") }))
        .collect();
    client.run(json!(steps));
    let mut names = Vec::new();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let asked = json!({ "paths": ["data.objects"], "offset": offset });
        let page = client.call("inspect", asked)["values"]["data.objects"].clone();
        pages += 1;
        assert_eq!(page["count"], 300, "{page}");
        assert_eq!(page["from"], offset);
        names.extend(page["items"].as_array().unwrap().iter().cloned());
        match page["next_offset"].as_u64() {
            Some(next) => {
                assert!(
                    page["more"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("offset {next}"))
                );
                offset = next;
            }
            None => break,
        }
    }
    assert_eq!(pages, 3);
    let mut sorted = names.clone();
    sorted.sort_by_key(|name| name.as_str().unwrap().to_owned());
    sorted.dedup();
    assert_eq!((names.len(), sorted.len()), (300, 300));
    // A short list stays a plain list, a long one inside a struct says where it goes on.
    assert_eq!(client.value("data.objects")["count"], 300);
    let few = client.call(
        "inspect",
        json!({ "paths": ["data.objects"], "limit": 1000 }),
    );
    assert_eq!(few["values"]["data.objects"].as_array().unwrap().len(), 300);
    client.call("replace_file", json!({ "action": "new" }));
    client.run(json!([{ "op": "sphere", "name": "Ball", "quads": 8 }]));
    let ball = client.call("inspect", json!({ "paths": ["data.meshes[\"Ball\"]"] }));
    let vertices = &ball["values"]["data.meshes[\"Ball\"]"]["vertices"];
    assert!(
        vertices["more"].as_str().unwrap().contains("'vertices'"),
        "{vertices}"
    );
}

/// How many vertices of the mesh are no longer on the unit sphere, and how much of it is masked.
const SCULPTED: &str = "import numpy as np\n\
    mesh = bpy.data.objects['Clay'].data\n\
    points = np.empty(len(mesh.vertices) * 3, np.float32)\n\
    mesh.attributes['position'].data.foreach_get('vector', points)\n\
    moved = int((abs(np.linalg.norm(points.reshape(-1, 3), axis=1) - 1) > 1e-4).sum())\n\
    mask = mesh.attributes.get('.sculpt_mask')\n\
    result = [moved, None if mask is None else sum(item.value for item in mask.data) / len(mask.data)]";

/// A brush stroke that is given by locations, a mask and a modifier with levels all work through the
/// bridge, and each leaves its mark on the mesh.
#[test]
#[ignore = "needs a running Blender"]
fn a_mesh_can_be_sculpted_with_a_brush_a_mask_and_levels() {
    let (_turn, mut client) = blender(CLAUDE);
    let points: Vec<Value> = [
        [0.61, -0.68, 0.41],
        [0.72, -0.53, 0.44],
        [0.82, -0.36, 0.45],
    ]
    .iter()
    .map(|place| json!({ "location": place, "size": 100 }))
    .collect();
    client.run(json!([
        { "op": "sphere", "name": "Clay", "radius": 1, "quads": 24, "smooth": true },
        { "op": "op", "id": "brush.asset_activate", "target": "Clay", "mode": "SCULPT",
          "args": { "asset_library_type": "ESSENTIALS",
            "relative_asset_identifier": "brushes/essentials_brushes-mesh_sculpt.blend/Brush/Draw" } },
    ]));
    let before = client.call("python", json!({ "code": SCULPTED }))["result"].clone();
    assert_eq!(before[0], 0);
    client.run(
        json!([{ "op": "op", "id": "sculpt.brush_stroke", "target": "Clay", "mode": "SCULPT",
        "args": { "mode": "NORMAL", "stroke": points } }]),
    );
    let drawn = client.call("python", json!({ "code": SCULPTED }))["result"].clone();
    assert!(drawn[0].as_u64().unwrap() > 100, "{drawn}");

    client.run(
        json!([{ "op": "op", "id": "paint.mask_flood_fill", "target": "Clay", "mode": "SCULPT",
        "args": { "mode": "VALUE", "value": 0.5 } }]),
    );
    let masked = client.call("python", json!({ "code": SCULPTED }))["result"].clone();
    assert!((masked[1].as_f64().unwrap() - 0.5).abs() < 1e-3, "{masked}");

    let level = json!({ "op": "op", "id": "object.multires_subdivide", "target": "Clay",
        "mode": "OBJECT", "args": { "modifier": "Multires", "mode": "CATMULL_CLARK" } });
    client.run(json!([{ "op": "modifier", "target": "Clay", "type": "MULTIRES" }, level, level]));
    assert_eq!(
        client.value("data.objects[\"Clay\"].modifiers[\"Multires\"].total_levels"),
        2
    );

    // A point that cannot be placed is refused with the reason.
    let wrong = json!([{ "op": "op", "id": "sculpt.brush_stroke", "target": "Clay", "mode": "SCULPT",
        "args": { "stroke": [{ "size": 10 }] } }]);
    assert!(
        client
            .fail("run", json!({ "steps": wrong }))
            .contains("needs a 'mouse' position")
    );
}

/// Painting with strokes of locations, and baking a normal map from a heavy model to a light one in
/// a single step that makes the UV map, the image and the node.
#[test]
#[ignore = "needs a running Blender"]
fn a_texture_can_be_painted_and_a_normal_map_baked_in_one_step() {
    let (_turn, mut client) = blender(CLAUDE);
    let place = |name: &str, code: &str| {
        let _ = name;
        json!({ "code": code })
    };
    client.run(json!([
        { "op": "sphere", "name": "Ball", "radius": 1, "quads": 16, "smooth": true },
        { "op": "op", "id": "uv.smart_project", "target": "Ball", "mode": "EDIT", "elements": "all" },
        { "op": "op", "id": "paint.add_texture_paint_slot", "target": "Ball", "mode": "TEXTURE_PAINT",
          "args": { "type": "BASE_COLOR", "slot_type": "IMAGE", "name": "Paint", "width": 128,
            "height": 128, "color": [1, 1, 1, 1] } },
        { "op": "op", "id": "brush.asset_activate", "target": "Ball", "mode": "TEXTURE_PAINT",
          "args": { "asset_library_type": "ESSENTIALS",
            "relative_asset_identifier": "brushes/essentials_brushes-mesh_texture.blend/Brush/Paint Hard" } },
        { "op": "set", "path": "context.tool_settings.image_paint.unified_paint_settings.color", "value": [0.9, 0.1, 0.1] },
    ]));
    let red = "import numpy as np\n\
        pixels = np.array(bpy.data.images['Paint'].pixels).reshape(-1, 4)\n\
        result = int(((pixels[:, 0] - pixels[:, 1]) > 0.3).sum())";
    assert_eq!(client.call("python", place("before", red))["result"], 0);
    let stroke: Vec<Value> = [
        [0.61, -0.68, 0.41],
        [0.72, -0.53, 0.44],
        [0.82, -0.36, 0.45],
    ]
    .iter()
    .map(|spot| json!({ "location": spot, "size": 40 }))
    .collect();
    client.run(
        json!([{ "op": "op", "id": "paint.image_paint", "target": "Ball", "mode": "TEXTURE_PAINT",
        "args": { "mode": "NORMAL", "stroke": stroke } }]),
    );
    let painted = client.call("python", place("after", red))["result"]
        .as_u64()
        .unwrap();
    assert!(painted > 50, "{painted}");

    // Neither the UV map nor the image nor the node exists for the light model.
    client.call("replace_file", json!({ "action": "new" }));
    let made = client.run(json!([
        { "op": "sphere", "name": "Heavy", "radius": 0.5, "quads": 64, "smooth": true,
          "modifiers": [{ "type": "DISPLACE", "strength": 0.05, "texture_coords": "LOCAL" }] },
        { "op": "sphere", "name": "Light", "radius": 0.5, "segments": 24, "rings": 12, "smooth": true },
        { "op": "bake", "high": "Heavy", "low": "Light", "type": "NORMAL", "size": 128,
          "image": "Relief", "samples": 2 },
    ]));
    let baked = &made["results"][2];
    assert_eq!(baked["image"], "Relief");
    assert!(baked["variation"].as_f64().unwrap() > 0.01, "{baked}");
    let engine = client.value("scene.render.engine");
    assert_ne!(engine, "CYCLES");
    let linked = "tree = bpy.data.objects['Light'].active_material.node_tree\n\
        result = [bpy.data.images['Relief'].packed_file is not None, bpy.data.images['Relief'].colorspace_settings.name,\n\
                  [n.bl_idname for n in tree.nodes if n.bl_idname in ('ShaderNodeNormalMap', 'ShaderNodeTexImage')],\n\
                  len(bpy.data.objects['Light'].data.uv_layers)]";
    let state = client.call("python", place("links", linked))["result"].clone();
    assert_eq!(state[0], true);
    assert_eq!(state[1], "Non-Color");
    assert_eq!(state[3], 1);
    assert_eq!(state[2].as_array().unwrap().len(), 2, "{state}");
}

#[test]
#[ignore = "needs a running Blender"]
fn a_million_vertices_pass_at_once() {
    let (_turn, mut client) = blender(CODEX);
    let step = json!([{ "op": "terrain", "name": "Land", "size": [100, 100], "cuts": 1000,
        "height": "5*fbm(x/20, y/20, 6)" }]);
    let made = client.run(step);
    assert_eq!(made["results"][0]["vertices"], 1001 * 1001);
    let report = client.call("scene", json!({ "check": "mesh" }));
    assert_eq!(report["objects"][0]["mesh"]["quads"], 1_000_000);
    assert!(report["objects"][0]["mesh"]["flipped_neighbours"].is_null());
}

/// Every JSON block in the skills is a list of steps that an assistant may copy.
#[test]
#[ignore = "needs a running Blender"]
fn the_examples_in_the_skills_work() {
    let (_turn, mut client) = blender(CLAUDE);
    let mut folders =
        vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugins/blender/skills")];
    let (mut tried, mut wrong) = (0, Vec::new());
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            for block in text.split("```json\n").skip(1) {
                let block = block.split("```").next().unwrap();
                let steps: Value = serde_json::from_str(block)
                    .unwrap_or_else(|error| panic!("{}: {error}\n{block}", path.display()));
                client.call("replace_file", json!({ "action": "new" }));
                let result = client.raw("run", json!({ "steps": steps }));
                if result["isError"] == true {
                    let name = path.file_name().unwrap().to_string_lossy();
                    wrong.push(format!("{name}: {}", result["content"][0]["text"]));
                }
                tried += 1;
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(tried > 10, "{tried}");
}

/// The models whose pictures the README shows.
#[test]
#[ignore = "needs a running Blender"]
fn the_example_models_can_be_built() {
    let (_turn, mut client) = blender(CLAUDE);
    for name in ["sword", "chest", "armchair", "cottage"] {
        let path = format!("{}/docs/examples/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let steps: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        client.call("replace_file", json!({ "action": "new" }));
        client.run(steps);
        let scene = client.call("scene", json!({ "type": "MESH", "check": "mesh" }));
        for object in scene["objects"].as_array().unwrap() {
            let flaws = ["empty_faces", "flipped_neighbours", "double_vertices"];
            for flaw in flaws.into_iter().chain(["oversized_triangles"]) {
                assert!(object["mesh"][flaw].is_null(), "{name}: {object}");
            }
        }
    }
}

/// Steps for a small scene that renders at once.
fn stage() -> Value {
    json!([
        { "op": "box", "name": "Box" },
        { "op": "camera", "name": "Camera", "location": [4, -4, 3], "look_at": [0, 0, 0] },
        { "op": "light", "name": "Sun", "type": "SUN" },
    ])
}

/// An empty folder for the files of one test.
fn folder(name: &str) -> PathBuf {
    let folder = env::temp_dir().join(format!("blender-mcp-{name}-{}", process::id()));
    fs::remove_dir_all(&folder).ok();
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn render(client: &mut Client, path: &Path, more: Value) {
    let mut arguments = json!({ "path": path, "resolution": [160, 90], "samples": 4 });
    let more = more.as_object().unwrap().clone();
    arguments.as_object_mut().unwrap().extend(more);
    let result = client.raw("render", arguments);
    assert_ne!(result["isError"], true, "{result}");
}

/// Keys of the text that a PNG file carries beside the picture.
fn png_texts(file: &[u8]) -> Vec<String> {
    let (mut at, mut found) = (8, Vec::new());
    while let Some(size) = file.get(at..at + 4) {
        let size = u32::from_be_bytes(size.try_into().unwrap()) as usize;
        if [&b"tEXt"[..], b"zTXt", b"iTXt"].contains(&&file[at + 4..at + 8]) {
            let text = &file[at + 8..at + 8 + size];
            let key = text.split(|byte| *byte == 0).next().unwrap();
            found.push(String::from_utf8_lossy(key).into_owned());
        }
        at += size + 12;
    }
    found
}

#[test]
#[ignore = "needs a running Blender"]
fn renders_tell_nothing_about_the_computer() {
    let (_turn, mut client) = blender(CODEX);
    let folder = folder("secret-folder");
    client.run(stage());
    let stamps =
        json!({ "use_stamp_filename": true, "use_stamp_hostname": true, "use_stamp_memory": true });
    let image = json!({ "file_format": "OPEN_EXR", "color_mode": "RGBA", "color_depth": "32" });
    client.run(json!([
        { "op": "set", "path": "scene.render", "props": stamps },
        { "op": "set", "path": "scene.render.image_settings", "props": image },
    ]));
    client.call(
        "file",
        json!({ "action": "save", "path": folder.join("scene.blend") }),
    );
    render(
        &mut client,
        &folder.join("one.png"),
        json!({ "frame": 7, "transparent": true }),
    );
    render(
        &mut client,
        &folder.join("many.png"),
        json!({ "frames": [1, 2] }),
    );
    render(
        &mut client,
        &folder.join("film.mp4"),
        json!({ "frames": [1, 2] }),
    );
    for name in ["one.png", "many0001.png", "many0002.png", "film.mp4"] {
        let file = fs::read(folder.join(name)).unwrap();
        for secret in ["secret-folder", "scene.blend", "blender-mcp-"] {
            let found = file
                .windows(secret.len())
                .any(|part| part == secret.as_bytes());
            assert!(!found, "{name} holds {secret}");
        }
        if name.ends_with(".png") {
            let texts = png_texts(&file);
            assert!(texts.contains(&"Camera".to_owned()), "{name}: {texts:?}");
            for private in ["File", "Hostname", "Memory"] {
                assert!(
                    !texts.contains(&private.to_owned()),
                    "{name} holds {private}"
                );
            }
        }
    }
    // The user's settings are as they were.
    for (name, wanted) in stamps.as_object().unwrap() {
        assert_eq!(&client.value(&format!("scene.render.{name}")), wanted);
    }
    for (name, wanted) in image.as_object().unwrap() {
        let path = format!("scene.render.image_settings.{name}");
        assert_eq!(&client.value(&path), wanted, "{path}");
    }
    assert_eq!(client.value("scene.frame_current"), 1);
    assert_eq!(client.value("scene.render.film_transparent"), false);
    assert_eq!(client.value("scene.render.resolution_x"), 1920);
    fs::remove_dir_all(&folder).ok();
}

/// Blender lists a render as running until the mouse moves, and refuses the next one while the
/// last is closing down.
#[test]
#[ignore = "needs a running Blender"]
fn a_finished_render_is_out_of_the_way() {
    let (_turn, mut client) = blender(CODEX);
    let folder = folder("row");
    client.run(stage());
    for index in 0..20 {
        render(&mut client, &folder.join(format!("{index}.png")), json!({}));
    }
    client.run(json!([{ "op": "edit", "target": "Box", "move": [0, 0, 1] }]));
    client.call("replace_file", json!({ "action": "new" }));
    fs::remove_dir_all(&folder).ok();
}

#[test]
#[ignore = "needs a running Blender"]
fn an_animation_can_be_cancelled_and_shows_unsaved_pixels() {
    let (_turn, mut client) = blender(CODEX);
    let folder = folder("animation");
    client.run(stage());
    let film = folder.join("film.mp4");
    let arguments = json!({ "path": film, "frames": [1, 5000], "resolution": [160, 90] });
    let id = client.submit(
        "tools/call",
        json!({ "name": "render", "arguments": arguments, "_meta": { "progressToken": 7 } }),
    );
    let begun = |message: &Value| message["params"]["progress"].as_f64() > Some(0.0);
    let progress = client.wait(common::PATIENCE, begun).unwrap();
    assert_eq!(progress["params"]["total"], 5000);
    client.notify("notifications/cancelled", json!({ "requestId": id }));

    // A wall with a picture that exists in memory only.
    client.run(json!([
        { "op": "call", "path": "data.images.new", "args": ["Red", 8, 8], "as": "image" },
        { "op": "material", "name": "Wall", "target": "Box" },
        { "op": "nodes", "tree": "material:Wall", "nodes": {
            "Picture": { "type": "TexImage", "image": "Red" }, "Glow": { "type": "Emission" } },
          "links": ["Picture.Color -> Glow.Color", "Glow.Emission -> OutputMaterial.Surface"] },
        { "op": "edit", "target": "Box", "scale": [50, 50, 0.1], "location": [0, 0, 0] },
    ]));
    assert!(!film.exists(), "half a film stays behind");
    client.call(
        "python",
        json!({ "code": "bpy.data.images['Red'].pixels.foreach_set([1.0, 0.0, 0.0, 1.0] * 64)" }),
    );
    render(
        &mut client,
        &folder.join("red.png"),
        json!({ "frames": [1, 1] }),
    );
    let code = format!(
        "image = bpy.data.images.load({:?})\nlist(image.pixels)[:3]",
        folder.join("red0001.png")
    );
    let pixel = client.call("python", json!({ "code": code }))["result"].clone();
    let [red, green, blue] = [0, 1, 2].map(|channel| pixel[channel].as_f64().unwrap());
    assert!(red > 0.5 && green < 0.3 && blue < 0.3, "{pixel}");
    fs::remove_dir_all(&folder).ok();
}

/// Blender goes on with a render that its client has cancelled, and reads the settings meanwhile.
#[test]
#[ignore = "needs a running Blender"]
fn a_cancelled_render_leaves_no_settings_behind() {
    let (_turn, mut client) = blender(CODEX);
    let mut other = Client::start(CLAUDE, None);
    client.run(stage());
    let settings = [
        "scene.render.filepath",
        "scene.render.engine",
        "scene.render.use_stamp_filename",
        "scene.frame_current",
    ];
    let now = |client: &mut Client| settings.map(|path| client.value(path));
    let before = now(&mut client);
    let path = env::temp_dir().join(format!("blender-mcp-cancelled-{}", process::id()));
    for round in 0..3 {
        client.run(json!([{ "op": "empty", "name": "Mark" }]));
        // Long enough for the undo step of the change above.
        std::thread::sleep(Duration::from_millis(500));
        let arguments = json!({ "path": path.with_extension(format!("{round}.png")), "engine": "CYCLES",
            "samples": 2000, "resolution": [640, 360], "frame": 9 });
        let id = client.submit(
            "tools/call",
            json!({ "name": "render", "arguments": arguments }),
        );
        std::thread::sleep(Duration::from_millis(300));
        client.notify("notifications/cancelled", json!({ "requestId": id }));
        match round {
            0 => _ = client.call("undo", json!({})),
            1 => _ = other.run(json!([{ "op": "empty", "name": "Between" }])),
            _ => _ = client.run(json!([{ "op": "empty", "name": "Between" }])),
        }
        let running = json!({ "code": "bpy.app.is_job_running('RENDER')" });
        while client.call("python", running.clone())["result"] == true {
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(now(&mut client), before, "round {round}");
        client.call("undo", json!({ "others": true }));
        assert_eq!(now(&mut client), before, "undo in round {round}");
        fs::remove_file(path.with_extension(format!("{round}.png"))).ok();
    }
}

/// A render that its client gives up goes on in Blender, on a thread that reads the scene. A second
/// assistant that deletes and makes objects at that moment crashed Blender within 150 rounds, in two
/// runs of two. The changes now wait until the render has ended.
#[test]
#[ignore = "needs a running Blender"]
fn changes_wait_for_a_render_that_was_given_up() {
    let (_turn, mut client) = blender(CODEX);
    let mut other = Client::start(CLAUDE, None);
    let calls: Vec<Value> =
        serde_json::from_str(include_str!("../docs/examples/island.json")).unwrap();
    for call in calls.iter().take(15) {
        client.call("run", json!({ "steps": call["steps"] }));
    }
    let folder = folder("given-up");
    for round in 0..500u64 {
        let path = folder.join(format!("{round}.png"));
        let arguments = json!({ "path": path, "resolution": [320, 180], "samples": 64,
            "engine": "CYCLES" });
        let params = json!({ "name": "render", "arguments": arguments });
        let id = client.submit("tools/call", params);
        std::thread::sleep(Duration::from_micros(round % 10 * 4000));
        client.notify("notifications/cancelled", json!({ "requestId": id }));
        let location = [round % 7, 0, 3];
        other.run(json!([{ "op": "box", "name": "X", "replace": true, "location": location }]));
    }
    let scene = other.call("scene", json!({ "limit": 1 }));
    assert!(scene["matching"].as_u64().unwrap() > 15);
    fs::remove_dir_all(&folder).ok();
}

#[test]
#[ignore = "needs a running Blender"]
fn curves_have_the_size_that_they_show() {
    let (_turn, mut client) = blender(CODEX);
    let square = json!([[-0.05, -0.02], [0.05, -0.02], [0.05, 0.02], [-0.05, 0.02]]);
    let made = client.run(json!([
        { "op": "curve", "name": "Plate", "kind": "POLY", "flat": true, "extrude": 0.01, "splines": [square] },
        { "op": "curve", "name": "Pipe", "kind": "POLY", "points": [[0, 0, 0], [2, 0, 0]], "radius": 0.1,
          "modifiers": [{ "type": "ARRAY", "count": 2 }] },
    ]));
    let scene = client.call("scene", json!({}));
    for objects in [&made["objects"], &scene["objects"]] {
        let find = |name: &str| {
            let mut all = objects.as_array().unwrap().iter();
            all.find(|object| object["name"] == name).unwrap().clone()
        };
        let plate = find("Plate");
        assert!(
            same(&plate["min"], &json!([-0.05, -0.02, -0.01])),
            "{plate}"
        );
        assert!(same(&plate["max"], &json!([0.05, 0.02, 0.01])), "{plate}");
        let pipe = find("Pipe");
        assert!(same(&pipe["min"], &json!([0, -0.1, -0.1])), "{pipe}");
        assert!(same(&pipe["max"], &json!([4, 0.1, 0.1])), "{pipe}");
    }
}

#[test]
#[ignore = "needs a running Blender"]
fn keys_evaluate_the_scene_once_and_later_steps_see_them() {
    let (_turn, mut client) = blender(CODEX);
    // Blender evaluates the frame once more by itself, a moment after the request, when it gets to
    // the notice that the frame has changed. Only the evaluations that the request makes are counted.
    let count = "import sys\n\
        jobs = next(m for n, m in sys.modules.items() if n.endswith('blender_mcp.jobs'))\n\
        bpy.app.driver_namespace['count'] = []\n\
        bpy.app.handlers.frame_change_post.append(\n\
            lambda *_: jobs._current and bpy.app.driver_namespace['count'].append(1))";
    client.call("python", json!({ "code": count }));
    let slide = |target: &str| {
        json!({ "op": "keys", "target": target, "property": "location",
        "interpolation": "LINEAR", "keys": [[1, [0, 0, 0]], [11, [10, 0, 0]]] })
    };
    let made = client.run(json!([
        { "op": "set", "path": "scene.frame_current", "value": 6 },
        { "op": "empty", "name": "Cart" }, slide("Cart"),
        { "op": "box", "name": "Load", "location": [5, 0, 1] },
        { "op": "edit", "target": "Load", "parent": "Cart" },
        { "op": "empty", "name": "Other" }, slide("Other"),
        { "op": "light", "name": "Lamp", "type": "POINT" },
        { "op": "keys", "target": "Lamp", "property": "data.energy", "interpolation": "LINEAR",
          "keys": [[1, 0], [11, 100]] },
    ]));
    let evaluated = json!({ "code": "len(bpy.app.driver_namespace['count'])" });
    assert_eq!(client.call("python", evaluated)["result"], 1);
    assert_eq!(client.value("data.lights[\"Lamp\"].energy"), 50.0);
    let load = made["objects"].as_array().unwrap();
    let load = load.iter().find(|object| object["name"] == "Load").unwrap();
    assert!(same(&load["min"], &json!([4.5, -0.5, 0.5])), "{load}");
}

/// The scene of the film: large enough to crash Blender when renders follow each other carelessly.
#[test]
#[ignore = "needs a running Blender"]
fn the_island_can_be_built_and_rendered() {
    let (_turn, mut client) = blender(CODEX);
    let calls: Vec<Value> =
        serde_json::from_str(include_str!("../docs/examples/island.json")).unwrap();
    for call in &calls {
        client.call(
            "run",
            json!({ "label": call["label"], "steps": call["steps"] }),
        );
    }
    let scene = client.call("scene", json!({ "type": "MESH", "limit": 1 }));
    assert_eq!(scene["matching"], 133);
    let checked = client.call(
        "scene",
        json!({ "type": "MESH", "limit": 200, "check": "mesh" }),
    );
    for object in checked["objects"].as_array().unwrap() {
        assert!(object["mesh"]["oversized_triangles"].is_null(), "{object}");
    }
    let folder = folder("island");
    let size = json!({ "resolution": [640, 360], "samples": 16, "frame": 345 });
    for index in 0..5 {
        render(
            &mut client,
            &folder.join(format!("{index}.png")),
            size.clone(),
        );
    }
    let frames = json!({ "resolution": [640, 360], "samples": 16, "frames": [322, 345] });
    render(&mut client, &folder.join("film.png"), frames);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 5 + 24);
    // Both ways show the same.
    let pixels = |name: &str| {
        format!(
            "np.array(bpy.data.images.load({:?}).pixels)",
            folder.join(name)
        )
    };
    let code = format!(
        "float(abs({} - {}).max())",
        pixels("4.png"),
        pixels("film0345.png")
    );
    let difference = client.call("python", json!({ "code": code }))["result"].clone();
    assert!(difference.as_f64().unwrap() < 0.05, "{difference}");
    fs::remove_dir_all(&folder).ok();
}

#[test]
#[ignore = "needs a running Blender"]
fn cloth_and_particles_bake_in_a_second_blender_and_come_back() {
    let (_turn, mut client) = blender(CODEX);
    let setup = "
bpy.context.scene.frame_end = 40
bpy.ops.mesh.primitive_grid_add(x_subdivisions=30, y_subdivisions=30, size=3, location=(0, 0, 3))
bpy.context.object.name = 'Cloth'
bpy.context.object.modifiers.new('Cloth', 'CLOTH')
bpy.ops.mesh.primitive_plane_add(size=1, location=(5, 0, 4))
bpy.context.object.name = 'Emitter'
system = bpy.context.object.modifiers.new('P', 'PARTICLE_SYSTEM').particle_system
system.settings.count = 100
system.settings.frame_end = 10
system.settings.lifetime = 40
# A cloth behind a Subdivision modifier, under a name with a letter outside ASCII.
bpy.ops.mesh.primitive_grid_add(x_subdivisions=10, y_subdivisions=10, size=3, location=(-5, 0, 3))
bpy.context.object.name = 'Płótno'
bpy.context.object.modifiers.new('Sub', 'SUBSURF')
bpy.context.object.modifiers.new('Cloth', 'CLOTH')
bpy.ops.mesh.primitive_ico_sphere_add(radius=1, location=(0, 5, 2))
bpy.context.object.name = 'Hair'
hair = bpy.context.object.modifiers.new('H', 'PARTICLE_SYSTEM').particle_system
hair.settings.type = 'HAIR'
hair.settings.count = 40
hair.settings.hair_length = 0.6
hair.use_hair_dynamics = True
bpy.context.view_layer.update()
";
    client.call("python", json!({ "code": setup }));
    let positions = "
import numpy as np
scene = bpy.context.scene
scene.frame_set(20)
graph = bpy.context.evaluated_depsgraph_get()
def total(points):
    return [round(float(v), 3) for v in np.array(points).sum(0)]
def cloth(name):
    return total([p.co[:] for p in bpy.data.objects[name].evaluated_get(graph).to_mesh().vertices])
particles = bpy.data.objects['Emitter'].evaluated_get(graph).particle_systems[0].particles
hair = bpy.data.objects['Hair'].evaluated_get(graph).particle_systems[0].particles
result = [
    cloth('Cloth'),
    total([p.location[:] for p in particles]),
    cloth('Płótno'),
    total([key.co[:] for p in hair for key in p.hair_keys]),
]
";
    // In the window: the reference. bake_all leaves hair out, so its cache is baked on its own.
    client.call(
        "python",
        json!({ "code": "bpy.ops.ptcache.bake_all(bake=True)
with bpy.context.temp_override(point_cache=bpy.data.objects['Hair'].particle_systems[0].point_cache):
    bpy.ops.ptcache.bake(bake=True)" }),
    );
    let wanted = client.call("python", json!({ "code": positions }))["result"].clone();
    client.call(
        "python",
        json!({ "code": "bpy.ops.ptcache.free_bake_all()" }),
    );

    let answer = client.call("bake", json!({ "frames": [1, 40] }));
    let baked = answer["baked"].as_array().unwrap();
    assert_eq!(baked.len(), 4, "{answer}");
    for entry in baked {
        assert!(entry["frames"].as_u64().unwrap() >= 40, "{entry}");
    }
    let folder = PathBuf::from(answer["folder"].as_str().unwrap());
    assert!(fs::read_dir(&folder).unwrap().count() >= 160);
    let external = "result = [bpy.data.objects['Cloth'].modifiers['Cloth'].point_cache.use_external, \
        bpy.data.objects['Emitter'].modifiers['P'].particle_system.point_cache.use_external, \
        bpy.data.objects['Płótno'].modifiers['Cloth'].point_cache.use_external, \
        bpy.data.objects['Hair'].modifiers['H'].particle_system.point_cache.use_external]";
    assert_eq!(
        client.call("python", json!({ "code": external }))["result"],
        json!([true, true, true, true])
    );

    // The scene reads the baked frames: the same positions as after a bake in the window.
    let got = client.call("python", json!({ "code": positions }))["result"].clone();
    assert!(same(&got, &wanted), "{got} against {wanted}");
    assert!(
        client
            .fail("bake", json!({ "frames": [5, 1] }))
            .contains("frames is")
    );
    fs::remove_dir_all(folder).ok();
}

#[test]
#[ignore = "needs a running Blender"]
fn fluid_bakes_in_a_second_blender_and_replays_from_its_folder() {
    let (_turn, mut client) = blender(CODEX);
    let setup = "
scene = bpy.context.scene
scene.frame_start, scene.frame_end = 1, 20
bpy.ops.mesh.primitive_cube_add(size=4, location=(0, 0, 2))
domain = bpy.context.object
domain.name = 'Domain'
bpy.ops.object.modifier_add(type='FLUID')
domain.modifiers['Fluid'].fluid_type = 'DOMAIN'
settings = domain.modifiers['Fluid'].domain_settings
settings.domain_type = 'LIQUID'
settings.resolution_max = 32
settings.cache_frame_start, settings.cache_frame_end = 1, 20
settings.cache_type = 'ALL'
settings.cache_directory = bpy.app.tempdir + 'fluid_window'
bpy.ops.mesh.primitive_uv_sphere_add(radius=0.7, location=(0, 0, 2.5))
bpy.ops.object.modifier_add(type='FLUID')
flow = bpy.context.object.modifiers['Fluid']
flow.fluid_type = 'FLOW'
flow.flow_settings.flow_type = 'LIQUID'
flow.flow_settings.flow_behavior = 'GEOMETRY'
bpy.context.view_layer.update()
";
    client.call("python", json!({ "code": setup }));
    // Playing the timeline up to frame 15 and reading the mesh of the domain.
    let mesh = "
import numpy as np
for frame in range(1, 16):
    bpy.context.scene.frame_set(frame)
graph = bpy.context.evaluated_depsgraph_get()
mesh = bpy.data.objects['Domain'].evaluated_get(graph).to_mesh()
points = np.array([v.co[:] for v in mesh.vertices])
result = [len(mesh.vertices), [round(float(v), 2) for v in points.sum(0)]]
";
    // In the window: the reference. The bake runs as a job, so wait until it has written the mesh.
    client.call(
        "python",
        json!({ "code": "with bpy.context.temp_override(object=bpy.data.objects['Domain']):
    bpy.ops.fluid.bake_all()" }),
    );
    let baked = "result = bpy.data.objects['Domain'].modifiers['Fluid'].domain_settings.has_cache_baked_mesh";
    let began = Instant::now();
    while client.call("python", json!({ "code": baked }))["result"] != json!(true) {
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "the bake in the window did not end"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    let wanted = client.call("python", json!({ "code": mesh }))["result"].clone();
    assert!(wanted[0].as_u64().unwrap() > 8, "{wanted}");
    client.call(
        "python",
        json!({ "code": "with bpy.context.temp_override(object=bpy.data.objects['Domain']):
    bpy.ops.fluid.free_all()
bpy.data.objects['Domain'].modifiers['Fluid'].domain_settings.cache_directory = bpy.app.tempdir + 'fluid_free'" }),
    );

    let answer = client.call("bake", json!({ "frames": [1, 20] }));
    assert_eq!(answer["baked"][0]["kind"], "fluid", "{answer}");
    assert!(
        answer["baked"][0]["frames"].as_u64().unwrap() >= 20,
        "{answer}"
    );

    // A new simulation under other gravity would differ, so the same mesh comes from the folder.
    client.call(
        "python",
        json!({ "code": "bpy.data.objects['Domain'].modifiers['Fluid'].domain_settings.gravity = (0, 0, -3)" }),
    );
    let got = client.call("python", json!({ "code": mesh }))["result"].clone();
    assert!(same(&got, &wanted), "{got} against {wanted}");
    fs::remove_dir_all(answer["folder"].as_str().unwrap()).ok();
}
