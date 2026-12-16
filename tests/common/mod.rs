//! An MCP client for the tests, and the frames of the connection to Blender.

#![allow(dead_code)] // each test file uses a part of this

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

pub const PATIENCE: Duration = Duration::from_secs(60);

/// Starts the real program and talks to it as an assistant would.
pub struct Client {
    process: Child,
    input: ChildStdin,
    messages: Receiver<Value>,
    waiting: Vec<Value>,
    next: u64,
}

impl Client {
    /// `home` replaces the folder with the session files; `None` keeps that of the environment.
    pub fn start(name: &str, home: Option<&Path>) -> Client {
        let mut command = Command::new(env!("CARGO_BIN_EXE_blender-mcp"));
        if let Some(home) = home {
            command.env("BLENDER_MCP_HOME", home);
        }
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let (sender, messages) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut client = Client {
            input: process.stdin.take().unwrap(),
            process,
            messages,
            waiting: Vec::new(),
            next: 1,
        };
        let info = json!({ "name": name, "version": "1" });
        let hello = client.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": info }),
        );
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        client.notify("notifications/initialized", json!({}));
        client
    }

    pub fn send(&mut self, message: &Value) {
        writeln!(self.input, "{message}").unwrap();
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn submit(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    /// The next message that fits, in whatever order they arrive.
    pub fn wait(&mut self, patience: Duration, fits: impl Fn(&Value) -> bool) -> Option<Value> {
        if let Some(place) = self.waiting.iter().position(&fits) {
            return Some(self.waiting.remove(place));
        }
        let deadline = Instant::now() + patience;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.messages.recv_timeout(left) {
                Ok(message) if fits(&message) => return Some(message),
                Ok(message) => self.waiting.push(message),
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => panic!("the server ended"),
            }
        }
    }

    pub fn reply(&mut self, id: u64) -> Value {
        self.wait(PATIENCE, |message| message["id"] == id)
            .expect("no answer")
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.submit(method, params);
        self.reply(id)
    }

    /// The whole result of a tool call.
    pub fn raw(&mut self, tool: &str, arguments: Value) -> Value {
        let params = json!({ "name": tool, "arguments": arguments });
        let reply = self.request("tools/call", params);
        assert!(reply["error"].is_null(), "{reply}");
        reply["result"].clone()
    }

    /// The data of a call that must succeed.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.raw(tool, arguments);
        assert_ne!(result["isError"], true, "{tool}: {result}");
        if result["structuredContent"].is_null() {
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
        } else {
            result["structuredContent"].clone()
        }
    }

    /// The message of a call that must fail.
    pub fn fail(&mut self, tool: &str, arguments: Value) -> String {
        let result = self.raw(tool, arguments);
        assert_eq!(
            result["isError"], true,
            "{tool} should have failed: {result}"
        );
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    pub fn run(&mut self, steps: Value) -> Value {
        self.call("run", json!({ "steps": steps }))
    }

    /// The value at one data path.
    pub fn value(&mut self, path: &str) -> Value {
        self.call("inspect", json!({ "paths": [path] }))["values"][path].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

pub fn write_frame(stream: &mut TcpStream, header: &str, body: &[u8]) {
    let mut frame = b"BMC1".to_vec();
    frame.extend((header.len() as u32).to_le_bytes());
    frame.extend((body.len() as u64).to_le_bytes());
    frame.extend(header.as_bytes());
    frame.extend(body);
    stream.write_all(&frame).unwrap();
}

/// The header and body of the next frame, or `None` when the other side hung up.
pub fn read_frame(stream: &mut TcpStream) -> Option<(Value, Vec<u8>)> {
    let mut prefix = [0; 16];
    stream.read_exact(&mut prefix).ok()?;
    let header_size = u32::from_le_bytes(prefix[4..8].try_into().unwrap());
    let body_size = u64::from_le_bytes(prefix[8..].try_into().unwrap());
    let mut header = vec![0; header_size as usize];
    let mut body = vec![0; body_size as usize];
    stream.read_exact(&mut header).ok()?;
    stream.read_exact(&mut body).ok()?;
    Some((serde_json::from_slice(&header).unwrap(), body))
}
