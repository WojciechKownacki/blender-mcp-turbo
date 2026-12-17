//! The MCP side: JSON-RPC 2.0, one message per line on stdin and stdout.
//!
//! Requests are answered in whatever order they finish. The server speaks the stateless
//! protocol of 2026-07-28 and the older ones that begin with `initialize`; a request says
//! by its `_meta` which kind it is.

use crate::calls::{self, Reply};
use crate::link::{Link, lock};
use crate::tools;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The first protocol with structured tool results.
const FIRST_STRUCTURED: &str = "2025-06-18";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const UNSUPPORTED_VERSION: i32 = -32022;

/// Memory that stays reserved for the next message.
const LINE_KEPT: usize = 1 << 20;

/// Codex reads the first 512 characters when it decides how to use a server, Claude Code the
/// first 4096 to know when to look for these tools.
const INSTRUCTIONS: &str = "Models, shades, animates and renders in the user's running Blender. \
Build with run: one call takes a whole list of steps, so send complete models, not single parts. \
Check with view after each bigger change and fix what looks wrong. Start with scene if the file \
is not empty. For anything unknown ask search, which gives parameters and an example. python, \
replace_file and setup ask the user first; prefer run. If Blender cannot be reached, call setup. \
The skills of this plugin hold recipes for modelling, materials, animation and export.";

#[derive(Deserialize)]
struct Message<'a> {
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    #[serde(borrow)]
    method: Option<Cow<'a, str>>,
    #[serde(borrow)]
    params: Option<&'a RawValue>,
}

/// A message of the usual shape, read in one pass. A request can carry a whole mesh, and every
/// further pass over its text costs as much as the first. What does not fit goes through
/// `Message`, which finds out what is wrong with it.
#[derive(Deserialize)]
struct Usual<'a> {
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    #[serde(borrow)]
    method: Option<Cow<'a, str>>,
    #[serde(borrow)]
    params: Option<Params<'a>>,
}

#[derive(Deserialize, Default)]
struct Params<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    arguments: Option<&'a RawValue>,
    #[serde(borrow, rename = "_meta")]
    meta: Option<Meta<'a>>,
    #[serde(borrow, rename = "protocolVersion")]
    protocol: Option<Cow<'a, str>>,
    #[serde(rename = "clientInfo")]
    client: Option<ClientInfo>,
    #[serde(borrow, rename = "requestId")]
    cancelled: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct Meta<'a> {
    #[serde(borrow, rename = "progressToken")]
    progress: Option<&'a RawValue>,
    #[serde(borrow, rename = "io.modelcontextprotocol/protocolVersion")]
    protocol: Option<Cow<'a, str>>,
    #[serde(rename = "io.modelcontextprotocol/clientInfo")]
    client: Option<ClientInfo>,
}

#[derive(Deserialize)]
struct ClientInfo {
    name: String,
}

/// Who sent a request, and in which form its model reads results for the fewest tokens.
#[derive(Clone)]
struct Style {
    /// Shown in Blender, for example in the names of undo steps.
    client: Arc<str>,
    modern: bool,
    /// Send JSON results as `structuredContent` and announce their schemas.
    structured: bool,
    /// Send JSON results as text.
    text: bool,
}

impl Style {
    /// `structured` says whether the protocol version knows structured results at all.
    fn of(client: Option<&ClientInfo>, modern: bool, structured: bool) -> Style {
        let name = client.map_or("MCP client", |client| client.name.trim());
        let lower = name.to_ascii_lowercase();
        if lower.contains("codex") {
            // Models call tools from JavaScript here. They get the structured result typed by its
            // schema, and a copy as text would only cost tokens.
            return Style {
                client: "Codex".into(),
                modern,
                structured,
                text: !structured,
            };
        }
        if lower.contains("claude") {
            // Models call tools directly and read the text.
            return Style {
                client: "Claude".into(),
                modern,
                structured: false,
                text: true,
            };
        }
        // Unknown: both, as the specification recommends.
        let client = name.chars().take(40).collect::<String>().into();
        Style {
            client,
            modern,
            structured,
            text: true,
        }
    }
}

/// A request that Blender works on: the connection and the number there.
type Work = (Weak<Link>, u64);

pub struct Server {
    output: Mutex<Box<dyn Write + Send>>,
    /// Calls without an answer, by the text of their id. `None` until Blender has the request.
    running: Mutex<HashMap<String, Option<Work>>>,
    style: Mutex<Style>,
    stopped: AtomicBool,
    pub state: calls::State,
}

/// The notice of progress. A total of 0 means that nobody knows it, as in a long picture whose
/// render says only how many seconds it has been running; the notice then has none.
fn progress_message(token: &str, done: u64, total: u64) -> String {
    let total = if total > 0 {
        format!(r#","total":{total}"#)
    } else {
        String::new()
    };
    format!(
        r#"{{"jsonrpc":"2.0","method":"notifications/progress","params":{{"progressToken":{token},"progress":{done}{total}}}}}"#
    )
}

/// One tools/call, from its arrival to its single answer.
pub struct Call {
    pub server: Arc<Server>,
    pub id: String,
    /// Who called, for people to read.
    pub client: Arc<str>,
    style: Style,
    progress: Option<String>,
}

impl Call {
    /// Sends progress, if the client asked for it.
    pub fn reporter(&self) -> Option<Box<dyn Fn(u64, u64) + Send>> {
        let (server, token) = (Arc::clone(&self.server), self.progress.clone()?);
        Some(Box::new(move |done, total| {
            server.write(&progress_message(&token, done, total));
        }))
    }

    pub fn answer(self, reply: Reply) {
        if lock(&self.server.running).remove(&self.id).is_none() {
            return; // cancelled, so the client does not expect an answer
        }
        let text = |text: &str| format!(r#"{{"type":"text","text":{}}}"#, Value::from(text));
        let result = match &reply {
            Reply::Data(data) => {
                let copy = if self.style.text {
                    text(data)
                } else {
                    String::new()
                };
                if self.style.structured {
                    format!(r#"{{"content":[{copy}],"structuredContent":{data}}}"#)
                } else {
                    format!(r#"{{"content":[{copy}]}}"#)
                }
            }
            Reply::Picture { jpeg, info } => format!(
                r#"{{"content":[{{"type":"image","mimeType":"image/jpeg","data":"{jpeg}"}},{}]}}"#,
                text(info)
            ),
            Reply::Problem(problem) => {
                format!(r#"{{"content":[{}],"isError":true}}"#, text(problem))
            }
        };
        self.server.respond(&self.id, self.style.modern, result);
    }
}

impl Server {
    pub fn new(output: Box<dyn Write + Send>) -> Arc<Server> {
        Arc::new(Server {
            output: Mutex::new(output),
            running: Mutex::new(HashMap::new()),
            style: Mutex::new(Style::of(None, false, true)),
            stopped: AtomicBool::new(false),
            state: calls::State::default(),
        })
    }

    /// Reads messages until the client closes its end.
    pub fn serve(self: &Arc<Self>, mut input: impl BufRead) -> io::Result<()> {
        let mut line = Vec::new();
        while !self.stopped.load(Ordering::Relaxed) {
            line.clear();
            line.shrink_to(LINE_KEPT); // after a message with a whole mesh in it
            if input.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if !line.trim_ascii().is_empty() {
                self.receive(&line);
            }
        }
        Ok(())
    }

    /// Notes which request in Blender belongs to a call, so that it can be cancelled there.
    pub fn note_work(&self, id: &str, link: &Arc<Link>, number: u64) {
        match lock(&self.running).get_mut(id) {
            Some(entry) => *entry = Some((Arc::downgrade(link), number)),
            // Answered already, or cancelled while the request was on its way.
            None => link.cancel(number),
        }
    }

    fn write(&self, message: &str) {
        let mut output = lock(&self.output);
        let sent = output
            .write_all(message.as_bytes())
            .and_then(|()| output.write_all(b"\n"))
            .and_then(|()| output.flush());
        if sent.is_err() {
            self.stopped.store(true, Ordering::Relaxed); // nobody listens any more
        }
    }

    /// `result` is a JSON object with at least one field; the newer protocol adds two.
    fn respond(&self, id: &str, modern: bool, mut result: String) {
        if modern {
            result.pop();
            result.push_str(&format!(
                r#","resultType":"complete","_meta":{{"io.modelcontextprotocol/serverInfo":{}}}}}"#,
                server_info()
            ));
        }
        self.write(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#
        ));
    }

    fn refuse(&self, id: &str, code: i32, message: &str, data: Option<Value>) {
        let mut error = json!({ "code": code, "message": message });
        if let Some(data) = data {
            error["data"] = data;
        }
        self.write(&format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{error}}}"#));
    }

    fn receive(self: &Arc<Self>, line: &[u8]) {
        let (id, method, params): (_, _, Result<Params, serde_json::Error>) =
            match serde_json::from_slice::<Usual>(line) {
                Ok(usual) => (usual.id, usual.method, Ok(usual.params.unwrap_or_default())),
                Err(_) => {
                    let message: Message = match serde_json::from_slice(line) {
                        Ok(message) => message,
                        Err(error) if error.is_data() => {
                            return self.refuse(
                                "null",
                                INVALID_REQUEST,
                                "not a JSON-RPC request",
                                None,
                            );
                        }
                        Err(error) => {
                            return self.refuse("null", PARSE_ERROR, &error.to_string(), None);
                        }
                    };
                    let params = message.params.map_or(Ok(Params::default()), |params| {
                        serde_json::from_str(params.get())
                    });
                    (message.id, message.method, params)
                }
            };
        let Some(method) = method else {
            return; // a response; this server never asks anything
        };
        let Some(id) = id.map(RawValue::get) else {
            if method == "notifications/cancelled"
                && let Ok(Params {
                    cancelled: Some(id),
                    ..
                }) = params
            {
                self.cancel(id.get());
            }
            return;
        };
        if !id.starts_with('"') && id.parse::<f64>().is_err() {
            return self.refuse("null", INVALID_REQUEST, "id must be text or a number", None);
        }
        let mut params = match params {
            Ok(params) => params,
            Err(error) => return self.refuse(id, INVALID_PARAMS, &error.to_string(), None),
        };
        let meta = params.meta.take().unwrap_or_default();
        let style = match &meta.protocol {
            None => lock(&self.style).clone(),
            Some(version) if version == MODERN => Style::of(meta.client.as_ref(), true, true),
            Some(version) => {
                let supported = [&[MODERN], &LEGACY[..]].concat();
                let data = json!({ "supported": supported, "requested": version });
                let message = "Unsupported protocol version";
                return self.refuse(id, UNSUPPORTED_VERSION, message, Some(data));
            }
        };
        let modern = style.modern;
        // How long and for whom the two static answers may be kept.
        let caching = if modern {
            r#","ttlMs":86400000,"cacheScope":"private""#
        } else {
            ""
        };
        match (&*method, modern) {
            ("initialize", false) => self.initialize(id, &params),
            ("ping", false) => {
                self.write(&format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{}}}}"#));
            }
            ("server/discover", true) => {
                let instructions = Value::from(INSTRUCTIONS);
                let result = format!(
                    r#"{{"supportedVersions":["{MODERN}"],"capabilities":{{"tools":{{}}}},"instructions":{instructions}{caching}}}"#
                );
                self.respond(id, modern, result);
            }
            ("tools/list", _) => {
                let tools = tools::listing(style.structured);
                self.respond(id, modern, format!(r#"{{"tools":{tools}{caching}}}"#));
            }
            ("tools/call", _) => self.call(id, style, &params, &meta),
            _ => {
                let message = format!("unknown method {method}");
                self.refuse(id, METHOD_NOT_FOUND, &message, None);
            }
        }
    }

    fn initialize(&self, id: &str, params: &Params) {
        let wanted = params.protocol.as_deref().unwrap_or_default();
        let version = LEGACY
            .into_iter()
            .find(|version| *version == wanted)
            .unwrap_or(LEGACY[0]);
        let structured = version >= FIRST_STRUCTURED;
        let style = Style::of(params.client.as_ref(), false, structured);
        *lock(&self.style) = style;
        let result = json!({
            "protocolVersion": version,
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        });
        self.respond(id, false, result.to_string());
    }

    fn call(self: &Arc<Self>, id: &str, style: Style, params: &Params, meta: &Meta) {
        let name = params.name.as_deref().unwrap_or_default();
        let Some(tool) = tools::TOOLS.iter().find(|tool| tool.name == name) else {
            return self.refuse(id, INVALID_PARAMS, &format!("unknown tool {name:?}"), None);
        };
        let arguments = params.arguments.map_or("{}", RawValue::get);
        if !arguments.starts_with('{') {
            return self.refuse(id, INVALID_PARAMS, "arguments must be an object", None);
        }
        lock(&self.running).insert(id.to_owned(), None);
        let call = Call {
            server: Arc::clone(self),
            id: id.to_owned(),
            client: Arc::clone(&style.client),
            style,
            progress: meta.progress.map(|token| token.get().to_owned()),
        };
        calls::dispatch(call, tool.name, arguments);
    }

    fn cancel(&self, id: &str) {
        let entry = lock(&self.running).remove(id);
        if let Some(Some((link, number))) = entry
            && let Some(link) = link.upgrade()
        {
            link.cancel(number);
        }
    }
}

fn server_info() -> Value {
    json!({
        "name": "blender-mcp",
        "title": "Blender MCP",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_without_a_total_names_none() {
        let known: Value = serde_json::from_str(&progress_message("7", 3, 10)).unwrap();
        assert_eq!(known["params"]["total"], 10);
        let unknown: Value = serde_json::from_str(&progress_message("\"a\"", 95, 0)).unwrap();
        assert_eq!(unknown["params"]["progress"], 95);
        assert!(unknown["params"]["total"].is_null());
        assert_eq!(unknown["params"]["progressToken"], "a");
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            lock(&self.0).extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn talk(lines: &[&str]) -> Vec<Value> {
        let output = Shared::default();
        let server = Server::new(Box::new(output.clone()));
        server.serve(lines.join("\n").as_bytes()).unwrap();
        let bytes = lock(&output.0).clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn the_old_handshake_agrees_on_a_version() {
        let hello = |version: &str| {
            let line = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": version, "clientInfo": {"name": "x", "version": "1"}}});
            talk(&[&line.to_string()])[0]["result"]["protocolVersion"].clone()
        };
        assert_eq!(hello("2025-06-18"), "2025-06-18");
        assert_eq!(hello("2024-11-05"), "2024-11-05");
        assert_eq!(hello("1999-01-01"), LEGACY[0]);
    }

    #[test]
    fn the_new_protocol_needs_no_handshake() {
        let request = |id: i32, method: &str, version: &str| {
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {"_meta": {
                "io.modelcontextprotocol/protocolVersion": version,
                "io.modelcontextprotocol/clientCapabilities": {}}}})
            .to_string()
        };
        let replies = talk(&[
            &request(1, "server/discover", MODERN),
            &request(2, "tools/list", MODERN),
            &request(3, "tools/list", "2099-01-01"),
        ]);
        assert_eq!(replies[0]["result"]["supportedVersions"], json!([MODERN]));
        assert_eq!(replies[0]["result"]["resultType"], "complete");
        assert_eq!(replies[1]["result"]["cacheScope"], "private");
        assert_eq!(replies[2]["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(replies[2]["error"]["data"]["requested"], "2099-01-01");
    }

    #[test]
    fn a_probe_without_metadata_falls_back() {
        let replies = talk(&[r#"{"jsonrpc":"2.0","id":"a","method":"server/discover"}"#]);
        assert_eq!(replies[0]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(replies[0]["id"], "a");
    }

    #[test]
    fn bad_messages_get_an_error_and_do_not_stop_the_server() {
        let replies = talk(&[
            "{nonsense",
            "[1,2]",
            "",
            r#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nothing"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run","arguments":[1]}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":77}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/unknown"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        ]);
        let codes: Vec<i64> = replies
            .iter()
            .filter_map(|reply| reply["error"]["code"].as_i64())
            .collect();
        let expected = [
            PARSE_ERROR,
            INVALID_REQUEST,
            INVALID_REQUEST,
            INVALID_PARAMS,
            INVALID_PARAMS,
        ];
        assert_eq!(codes, expected.map(i64::from));
        assert_eq!(replies[5], json!({"jsonrpc": "2.0", "id": 3, "result": {}}));
    }

    #[test]
    fn a_mistake_in_a_step_is_reported_without_blender() {
        let replies = talk(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run","arguments":{"steps":[{"op":"box","sizes":1}]}}}"#,
        ]);
        assert_eq!(replies[0]["result"]["isError"], true);
        let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("unknown key"), "{text}");
    }

    #[test]
    fn every_client_gets_results_in_the_form_it_reads() {
        let ask = |name: &str, version: &str| {
            let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": version, "clientInfo": {"name": name, "version": "1"}}});
            let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
            let schema = talk(&[&hello.to_string(), list])[1]["result"]["tools"][0]["outputSchema"]
                .is_object();
            let info = ClientInfo { name: name.into() };
            let style = Style::of(Some(&info), false, version >= FIRST_STRUCTURED);
            assert_eq!(schema, style.structured);
            (style.client.to_string(), style.structured, style.text)
        };
        assert_eq!(
            ask("codex-mcp-client", "2025-06-18"),
            ("Codex".into(), true, false)
        );
        assert_eq!(
            ask("claude-code", "2025-11-25"),
            ("Claude".into(), false, true)
        );
        assert_eq!(ask("other", "2025-11-25"), ("other".into(), true, true));
        for name in ["codex-mcp-client", "claude-code", "other"] {
            let (_, structured, text) = ask(name, "2025-03-26");
            assert!(!structured && text, "{name}");
        }
    }

    #[test]
    fn instructions_start_with_what_matters() {
        assert!(INSTRUCTIONS[..512].contains("search"));
    }
}
