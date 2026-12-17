//! The whole chain against a real Blender.
//!
//! Open a Blender with the add-on and an empty scene that may be lost, then run
//! `cargo test --test live -- --ignored`. BLENDER_MCP_HOME selects a separate Blender.

mod common;

use common::{Client, read_frame, write_frame};
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::PathBuf;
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
    let mut stream = raw_connection();
    welcome(&mut stream);
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    assert!(read_frame(&mut stream).unwrap().0["error"].is_string());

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
            for flaw in ["empty_faces", "flipped_neighbours", "double_vertices"] {
                assert!(object["mesh"][flaw].is_null(), "{name}: {object}");
            }
        }
    }
}
