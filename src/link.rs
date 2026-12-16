//! The connection to the Blender add-on.
//!
//! One socket carries any number of requests at once. Every request has a number and a
//! callback; a reader thread matches replies to requests by that number and runs the
//! callback. The wire format is described in the add-on's link.py.

use crate::session::Session;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const MAGIC: &[u8; 4] = b"BMC1";
const PROTOCOL: u32 = 1;
const PREFIX: usize = 16;
const MAX_HEADER: u32 = 64 << 20;
const MAX_BODY: u64 = 1 << 30;
/// Loopback connects take microseconds. Windows retries a refused one for two seconds.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// After this long without an answer, ask the add-on whether Blender is still moving.
const PATIENCE: Duration = Duration::from_secs(15);

/// What Blender said about itself when we connected.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Hello {
    pub protocol: u32,
    pub pid: u32,
    #[serde(default)]
    pub addon: String,
    #[serde(default)]
    pub blender: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub background: bool,
}

/// JSON result and binary body of a finished request, or an error object as JSON text.
pub type Outcome = Result<(String, Vec<u8>), String>;

pub struct Request {
    pub method: &'static str,
    /// A JSON object.
    pub params: String,
    pub body: Vec<u8>,
    pub on_progress: Option<Box<dyn Fn(u64, u64) + Send>>,
    pub on_done: Box<dyn FnOnce(Outcome) + Send>,
}

struct Pending {
    sent: Instant,
    on_progress: Option<Box<dyn Fn(u64, u64) + Send>>,
    on_done: Box<dyn FnOnce(Outcome) + Send>,
}

pub struct Link {
    pub hello: Hello,
    writer: Mutex<TcpStream>,
    pending: Mutex<HashMap<u64, Pending>>,
    alive: AtomicBool,
    next: AtomicU64,
}

#[derive(Deserialize)]
struct Header<'a> {
    id: Option<u64>,
    ok: Option<bool>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
    progress: Option<(u64, u64)>,
    pong: Option<u64>,
    silent: Option<f64>,
    running: Option<u64>,
    hello: Option<Hello>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An error object like those the add-on sends.
pub fn error_json(message: impl AsRef<str>) -> String {
    serde_json::json!({ "message": message.as_ref() }).to_string()
}

impl Link {
    /// `client` is the program that this server works for; Blender shows it to the user.
    pub fn connect(session: &Session, client: &str) -> io::Result<Arc<Link>> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, session.port));
        let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(HELLO_TIMEOUT))?;
        let token = serde_json::json!({
            "token": session.token,
            "client": client,
            "server": std::process::id(),
        })
        .to_string();
        write_frame(&mut stream, &token, &[])?;
        let mut header = Vec::new();
        read_frame(&mut stream, &mut header)?;
        let reply: Header = parse(&header)?;
        let hello = reply.hello.ok_or_else(|| {
            io::Error::other("Blender refused the connection: the session file is out of date")
        })?;
        if hello.protocol != PROTOCOL {
            return Err(io::Error::other(format!(
                "the Blender add-on ({}) does not match this server ({}); run setup with action \
                 'install' and restart Blender",
                hello.addon,
                env!("CARGO_PKG_VERSION")
            )));
        }
        stream.set_read_timeout(None)?;
        let reader = stream.try_clone()?;
        let link = Arc::new(Link {
            hello,
            writer: Mutex::new(stream),
            pending: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            next: AtomicU64::new(1),
        });
        let for_reader = Arc::clone(&link);
        thread::spawn(move || for_reader.read_replies(reader));
        let for_watch = Arc::downgrade(&link);
        thread::spawn(move || {
            while let Some(link) = for_watch.upgrade().filter(|link| link.is_alive()) {
                link.check_silence();
                drop(link);
                thread::sleep(PATIENCE / 3);
            }
        });
        Ok(link)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Sends a request. `on_done` runs exactly once, on another thread.
    /// Returns the number to pass to `cancel`.
    pub fn send(&self, request: Request) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let header = format!(
            r#"{{"id":{id},"method":"{}","params":{}}}"#,
            request.method, request.params
        );
        lock(&self.pending).insert(
            id,
            Pending {
                sent: Instant::now(),
                on_progress: request.on_progress,
                on_done: request.on_done,
            },
        );
        let sent = write_frame(&mut lock(&self.writer), &header, &request.body);
        if sent.is_err() || !self.is_alive() {
            self.close();
        }
        id
    }

    /// Asks Blender to stop and forgets the request; its callback never runs.
    pub fn cancel(&self, id: u64) {
        if lock(&self.pending).remove(&id).is_some() {
            let header = format!(r#"{{"cancel":{id}}}"#);
            if write_frame(&mut lock(&self.writer), &header, &[]).is_err() {
                self.close();
            }
        }
    }

    fn read_replies(&self, mut stream: TcpStream) {
        let mut header = Vec::new();
        while let Ok(body) = read_frame(&mut stream, &mut header) {
            let Ok(reply) = parse(&header) else { break };
            if reply.pong.is_some() {
                self.explain_silence(reply.silent.unwrap_or(0.0), reply.running);
                continue;
            }
            let Some(id) = reply.id else { break };
            if let Some((done, total)) = reply.progress {
                if let Some(Pending {
                    on_progress: Some(report),
                    ..
                }) = lock(&self.pending).get(&id)
                {
                    report(done, total);
                }
                continue;
            }
            let Some(pending) = lock(&self.pending).remove(&id) else {
                continue; // cancelled
            };
            (pending.on_done)(match (reply.ok, reply.result, reply.error) {
                (Some(true), Some(result), _) => Ok((result.get().to_owned(), body)),
                (_, _, Some(error)) => Err(error.get().to_owned()),
                _ => Err(error_json("Blender sent an unreadable reply")),
            });
        }
        self.close();
    }

    /// Fails everything that still waits. Safe to call more than once.
    pub fn close(&self) {
        self.alive.store(false, Ordering::Release);
        lock(&self.writer).shutdown(Shutdown::Both).ok();
        let waiting = std::mem::take(&mut *lock(&self.pending));
        for (_, pending) in waiting {
            (pending.on_done)(Err(error_json(
                "the connection to Blender was lost while it worked on this; look at the scene \
                 before repeating the call, part of it may have been done",
            )));
        }
    }

    fn check_silence(&self) {
        let overdue = lock(&self.pending)
            .values()
            .any(|pending| pending.sent.elapsed() > PATIENCE);
        if overdue && write_frame(&mut lock(&self.writer), r#"{"ping":1}"#, &[]).is_err() {
            self.close();
        }
    }

    /// The main thread has been silent. If it is not busy with one of our requests, something
    /// in the interface holds it, and waiting longer would only leave the user puzzled.
    fn explain_silence(&self, silent: f64, running: Option<u64>) {
        if silent < PATIENCE.as_secs_f64() / 2.0 || running.is_some() {
            return;
        }
        let overdue: Vec<u64> = lock(&self.pending)
            .iter()
            .filter(|(_, pending)| pending.sent.elapsed() > PATIENCE)
            .map(|(id, _)| *id)
            .collect();
        for id in overdue {
            let pending = lock(&self.pending).remove(&id);
            let header = format!(r#"{{"cancel":{id}}}"#);
            write_frame(&mut lock(&self.writer), &header, &[]).ok();
            if let Some(pending) = pending {
                (pending.on_done)(Err(error_json(format!(
                    "Blender has not reacted for {silent:.0} s and the call was withdrawn, nothing \
                     was changed. A dialog may be open, the window may be dragged, or a long \
                     operation is running. Ask the user to look at Blender"
                ))));
            }
        }
    }
}

fn parse(header: &[u8]) -> io::Result<Header<'_>> {
    serde_json::from_slice(header).map_err(io::Error::from)
}

fn write_frame(stream: &mut TcpStream, header: &str, body: &[u8]) -> io::Result<()> {
    let mut start = Vec::with_capacity(PREFIX + header.len());
    start.extend_from_slice(MAGIC);
    start.extend_from_slice(
        &u32::try_from(header.len())
            .map_err(io::Error::other)?
            .to_le_bytes(),
    );
    start.extend_from_slice(&(body.len() as u64).to_le_bytes());
    start.extend_from_slice(header.as_bytes());
    stream.write_all(&start)?;
    stream.write_all(body)
}

/// Fills `header` and returns the body.
fn read_frame(stream: &mut TcpStream, header: &mut Vec<u8>) -> io::Result<Vec<u8>> {
    let mut prefix = [0u8; PREFIX];
    stream.read_exact(&mut prefix)?;
    let [m0, m1, m2, m3, h0, h1, h2, h3, rest @ ..] = prefix;
    let header_size = u32::from_le_bytes([h0, h1, h2, h3]);
    let body_size = u64::from_le_bytes(rest);
    if &[m0, m1, m2, m3] != MAGIC || header_size > MAX_HEADER || body_size > MAX_BODY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a blender-mcp frame",
        ));
    }
    read_into(stream, header, header_size as usize)?;
    let mut body = Vec::new();
    read_into(stream, &mut body, body_size as usize)?;
    Ok(body)
}

fn read_into(stream: &mut TcpStream, buffer: &mut Vec<u8>, size: usize) -> io::Result<()> {
    buffer.clear();
    buffer.reserve(size);
    if stream.take(size as u64).read_to_end(buffer)? < size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}
