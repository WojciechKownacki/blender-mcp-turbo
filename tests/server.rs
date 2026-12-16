//! The server against an add-on that the tests play themselves. Needs no Blender.

mod common;

use common::{Client, read_frame, write_frame};
use serde_json::{Value, json};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

/// A folder for session files that disappears with the test.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let folder = env::temp_dir().join(format!("blender-mcp-test-{}-{name}", process::id()));
        fs::create_dir_all(folder.join("sessions")).unwrap();
        Home(folder)
    }

    fn announce(&self, pid: u32, port: u16, started: u32) -> PathBuf {
        let file = self.0.join(format!("sessions/{pid}.json"));
        let data = json!({ "pid": pid, "port": port, "token": "secret", "started": started });
        fs::write(&file, data.to_string()).unwrap();
        file
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Accepts connections, checks the token and lets `answer` deal with each request.
fn fake_blender(
    home: &Home,
    pid: u32,
    protocol: u32,
    answer: fn(&mut TcpStream, Value),
) -> Receiver<Value> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    home.announce(pid, listener.local_addr().unwrap().port(), pid);
    let (sender, hellos) = channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, sender) = (stream.unwrap(), sender.clone());
            thread::spawn(move || {
                let (hello, _) = read_frame(&mut stream).unwrap();
                assert_eq!(hello["token"], "secret");
                sender.send(hello).ok();
                let welcome = json!({ "protocol": protocol, "pid": pid, "addon": "0.9" });
                write_frame(&mut stream, &json!({ "hello": welcome }).to_string(), &[]);
                while let Some((request, _)) = read_frame(&mut stream) {
                    answer(&mut stream, request);
                }
            });
        }
    });
    hellos
}

fn echo(stream: &mut TcpStream, request: Value) {
    let result = json!({ "objects": [], "matching": 0, "method": request["method"] });
    let reply = json!({ "id": request["id"], "ok": true, "result": result });
    write_frame(stream, &reply.to_string(), &[]);
}

#[test]
fn without_blender_the_answer_says_what_to_do() {
    let home = Home::new("none");
    let mut client = Client::start("codex-mcp-client", Some(&home.0));
    assert!(client.fail("scene", json!({})).contains("setup"));
    assert!(client.call("session", json!({}))["problem"].is_string());
}

#[test]
fn a_session_file_of_a_dead_blender_is_removed() {
    let home = Home::new("stale");
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let file = home.announce(1, free.port(), 1);
    let mut client = Client::start("claude-code", Some(&home.0));
    assert!(
        client
            .fail("scene", json!({}))
            .contains("no running Blender")
    );
    assert!(!file.exists());
}

#[test]
fn the_newest_blender_is_used_until_another_is_selected() {
    let home = Home::new("two");
    let older = fake_blender(&home, 100, 1, echo);
    let newer = fake_blender(&home, 200, 1, echo);
    let mut client = Client::start("claude-code", Some(&home.0));
    client.call("scene", json!({}));
    let hello = newer.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(hello["client"], "Claude");
    assert!(older.try_recv().is_err());

    let answer = client.call("session", json!({ "select": 100 }));
    let used: Vec<&Value> = answer["running"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|blender| blender["in_use"] == true)
        .map(|blender| &blender["pid"])
        .collect();
    assert_eq!(used, [100]);
    assert!(
        client
            .fail("session", json!({ "select": 5 }))
            .contains("pid 5")
    );
}

#[test]
fn an_addon_of_another_version_is_named() {
    let home = Home::new("version");
    fake_blender(&home, 100, 7, echo);
    let mut client = Client::start("codex-mcp-client", Some(&home.0));
    let problem = client.fail("scene", json!({}));
    assert!(
        problem.contains("0.9") && problem.contains("install"),
        "{problem}"
    );
}

#[test]
fn answers_are_matched_by_number_and_not_by_order() {
    let home = Home::new("order");
    fake_blender(&home, 100, 1, |stream, request| {
        // The first request waits for the second one.
        let mut stream = stream.try_clone().unwrap();
        let wait = if request["params"]["limit"] == 1 {
            300
        } else {
            0
        };
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(wait));
            let result = json!({ "objects": [], "matching": request["params"]["limit"] });
            let reply = json!({ "id": request["id"], "ok": true, "result": result });
            write_frame(&mut stream, &reply.to_string(), &[]);
        });
    });
    let mut client = Client::start("codex-mcp-client", Some(&home.0));
    let ask = |client: &mut Client, limit: u32| {
        let params = json!({ "name": "scene", "arguments": { "limit": limit } });
        client.submit("tools/call", params)
    };
    let (slow, quick) = (ask(&mut client, 1), ask(&mut client, 2));
    let began = Instant::now();
    assert_eq!(
        client.reply(quick)["result"]["structuredContent"]["matching"],
        2
    );
    assert!(began.elapsed() < Duration::from_millis(250));
    assert_eq!(
        client.reply(slow)["result"]["structuredContent"]["matching"],
        1
    );
}

#[test]
fn a_blender_that_disappears_fails_the_call_and_a_new_one_is_found() {
    let home = Home::new("lost");
    fake_blender(&home, 100, 1, |stream, _| {
        stream.shutdown(std::net::Shutdown::Both).ok();
    });
    let mut client = Client::start("codex-mcp-client", Some(&home.0));
    assert!(
        client
            .fail("scene", json!({}))
            .contains("connection to Blender was lost")
    );
    fake_blender(&home, 200, 1, echo);
    assert_eq!(client.call("scene", json!({}))["matching"], 0);
}

#[test]
fn nonsense_from_the_other_side_ends_the_connection_only() {
    let home = Home::new("nonsense");
    fake_blender(&home, 100, 1, |stream, _| {
        std::io::Write::write_all(stream, b"HTTP/1.1 400 Bad Request\r\n\r\n").ok();
    });
    let mut client = Client::start("codex-mcp-client", Some(&home.0));
    assert!(client.fail("scene", json!({})).contains("lost"));
    assert!(client.request("ping", json!({}))["result"].is_object());
}
