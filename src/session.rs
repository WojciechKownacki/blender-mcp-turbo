//! Finds running Blenders. Each one with the add-on enabled keeps a small file in a
//! per-user folder with its port and a random token; nothing has to be configured.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Deserialize, Clone, Debug)]
pub struct Session {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub started: f64,
    #[serde(skip)]
    pub file: PathBuf,
}

/// Must match `home()` in the add-on's link.py.
pub fn home() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("BLENDER_MCP_HOME") {
        return Ok(dir.into());
    }
    let (variable, below) = if cfg!(windows) {
        ("LOCALAPPDATA", "blender-mcp")
    } else if cfg!(target_os = "macos") {
        ("HOME", "Library/Application Support/blender-mcp")
    } else {
        ("HOME", ".local/state/blender-mcp")
    };
    env::var_os(variable)
        .map(|base| Path::new(&base).join(below))
        .ok_or_else(|| io::Error::other(format!("{variable} is not set")))
}

/// Every announced session, the most recently started first.
pub fn list() -> Vec<Session> {
    let Ok(folder) = home().map(|dir| dir.join("sessions")) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<Session> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| {
            let mut session: Session = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            session.file = path;
            Some(session)
        })
        .collect();
    found.sort_by(|a, b| b.started.total_cmp(&a.started));
    found
}
