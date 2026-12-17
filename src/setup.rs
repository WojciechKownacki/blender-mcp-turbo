//! Puts the add-on into Blender and starts Blender.
//!
//! The add-on travels inside this program. Blender installs it with its own command for
//! extensions, so it ends up where Blender expects it and can be removed there.

use crate::link::Link;
use crate::session;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

const START_PATIENCE: Duration = Duration::from_secs(90);

macro_rules! addon_files {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../addon/blender_mcp/", $name)))),*]
    };
}

const ADDON: &[(&str, &[u8])] = addon_files![
    "__init__.py",
    "animate.py",
    "bake.py",
    "bake_frames.py",
    "blender_manifest.toml",
    "catalog.py",
    "code.py",
    "files.py",
    "jobs.py",
    "link.py",
    "look.py",
    "meshops.py",
    "objects.py",
    "render.py",
    "render_frames.py",
    "scene.py",
    "shading.py",
    "steps.py",
    "values.py",
    "waker.py",
];

// --- the extension package ------------------------------------------------------------

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 }
        })
    })
}

/// A zip archive with uncompressed entries, which is all that Blender needs.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    for (name, content) in files {
        let size = (content.len() as u32).to_le_bytes();
        let mut header = Vec::new();
        // Version, UTF-8 names, stored, midnight, 1 January 1980.
        for field in [20u16, 0x0800, 0, 0, 0x0021] {
            header.extend(field.to_le_bytes());
        }
        header.extend(crc32(content).to_le_bytes());
        header.extend([size, size].concat());
        header.extend((name.len() as u32).to_le_bytes()); // and no extra field

        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&header);
        directory.extend([0; 10]);
        directory.extend((archive.len() as u32).to_le_bytes());
        directory.extend(name.as_bytes());

        archive.extend(b"PK\x03\x04");
        archive.extend(&header);
        archive.extend(name.as_bytes());
        archive.extend(*content);
    }
    let start = archive.len() as u32;
    let size = directory.len() as u32;
    let count = (files.len() as u16).to_le_bytes();
    archive.extend(directory);
    archive.extend(b"PK\x05\x06\0\0\0\0");
    archive.extend([count, count].concat());
    archive.extend(size.to_le_bytes());
    archive.extend(start.to_le_bytes());
    archive.extend([0, 0]);
    archive
}

/// The add-on as an extension package that Blender can install.
pub fn package() -> Vec<u8> {
    zip(ADDON)
}

// --- finding Blender --------------------------------------------------------------

/// Entries of `parent` whose name starts with `prefix`, the last in order first.
fn entries(parent: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with(prefix)
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.reverse();
    found
}

/// Library folders named in Steam's own list, whose lines read `"path"  "C:\\Games"`.
fn steam_libraries(steam: &Path) -> Vec<PathBuf> {
    let list = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    list.lines()
        .filter_map(|line| line.trim().strip_prefix("\"path\""))
        .map(|rest| rest.trim().trim_matches('"').replace("\\\\", "\\").into())
        .collect()
}

/// Programs that look like Blender, the best guess first.
pub fn find_blenders() -> Vec<String> {
    let folder = |name: &str| env::var_os(name).map(PathBuf::from);
    let name = if cfg!(windows) {
        "blender.exe"
    } else {
        "blender"
    };
    let mut found: Vec<PathBuf> = Vec::new();
    let mut steam: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for base in ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(folder)
        {
            let versions = entries(&base.join("Blender Foundation"), "blender");
            found.extend(versions.iter().map(|version| version.join(name)));
            steam.push(base.join("Steam"));
        }
    } else if let Some(home) = folder("HOME") {
        if cfg!(target_os = "macos") {
            for place in [PathBuf::from("/Applications"), home.join("Applications")] {
                let apps = entries(&place, "blender");
                found.extend(apps.iter().map(|app| app.join("Contents/MacOS/Blender")));
            }
        } else {
            for place in [home.clone(), PathBuf::from("/opt")] {
                found.extend(
                    entries(&place, "blender")
                        .iter()
                        .map(|version| version.join(name)),
                );
            }
            found.push("/snap/bin/blender".into());
            steam.extend([home.join(".steam/steam"), home.join(".local/share/Steam")]);
        }
    }
    for library in steam.iter().flat_map(|steam| steam_libraries(steam)) {
        found.push(
            library
                .join("steamapps")
                .join("common")
                .join("Blender")
                .join(name),
        );
    }
    if let Some(path) = env::var_os("PATH") {
        found.extend(env::split_paths(&path).map(|folder| folder.join(name)));
    }
    let mut known: Vec<String> = Vec::new();
    for path in found.into_iter().filter(|path| path.is_file()) {
        let text = path.to_string_lossy().into_owned();
        if !known.contains(&text) {
            known.push(text);
        }
    }
    known
}

pub fn choose_blender(wanted: Option<&str>) -> Result<PathBuf, String> {
    match wanted {
        Some(path) if Path::new(path).is_file() => Ok(path.into()),
        Some(path) => Err(format!("there is no program at {path}")),
        None => find_blenders().first().map(PathBuf::from).ok_or_else(|| {
            "Blender was not found; ask the user where it is and pass the path as blender".into()
        }),
    }
}

// --- actions ------------------------------------------------------------------------

/// The part of Blender's output that explains a failure.
fn last_lines(output: &Output) -> String {
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(4)..].join(" / ")
}

/// Installs and enables the add-on for the current user.
pub fn install(blender: &Path) -> Result<String, String> {
    let folder = env::temp_dir().join(format!("blender-mcp-{}", process::id()));
    let file = folder.join("blender_mcp.zip");
    let written = fs::create_dir_all(&folder).and_then(|()| fs::write(&file, package()));
    written.map_err(|error| format!("cannot write to {}: {error}", folder.display()))?;
    let output = Command::new(blender)
        .args(["--command", "extension", "install-file"])
        .args(["--repo", "user_default", "--enable"])
        .arg(&file)
        .stdin(Stdio::null())
        .output();
    fs::remove_dir_all(&folder).ok();
    let output = output.map_err(|error| format!("cannot start {}: {error}", blender.display()))?;
    if !output.status.success() {
        let reason = last_lines(&output);
        return Err(format!("Blender did not install the add-on: {reason}"));
    }
    Ok(format!(
        "The add-on is installed and enabled in {}. If Blender is open, restart it; if not, \
         setup with action 'start' opens it.",
        blender.display()
    ))
}

/// Starts Blender for `start`, in a process of its own that ends at once.
///
/// Clients end their servers together with everything that the servers started. Blender has to
/// survive that, and once the process in between is gone, nothing connects the two any more.
pub fn launch(blender: &Path) -> Result<(), String> {
    let mut command = Command::new(blender);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the job of the client too, where that is allowed.
        command.creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB);
        if command.spawn().is_ok() {
            return Ok(());
        }
        command.creation_flags(DETACHED_PROCESS);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let started = command.spawn();
    started
        .map(drop)
        .map_err(|error| format!("cannot start {}: {error}", blender.display()))
}

/// On Windows every new process inherits the pipes to the client, and through `launch` Blender
/// would as well. The client would then see this server as running until Blender is closed.
#[cfg(windows)]
fn keep_pipes_to_ourselves() {
    use std::ffi::c_void;
    use std::io::{stderr, stdin, stdout};
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for handle in [
        stdin().as_raw_handle(),
        stdout().as_raw_handle(),
        stderr().as_raw_handle(),
    ] {
        // SAFETY: the handles of the standard streams stay open as long as the process runs.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Opens Blender in a window of its own and waits until the add-on answers.
pub fn start(blender: &Path, client: &str) -> Result<String, String> {
    let before: Vec<u32> = session::list().iter().map(|session| session.pid).collect();
    #[cfg(windows)]
    keep_pipes_to_ourselves();
    // No pipe to the launcher either: Blender would inherit it, and waiting for its end would
    // mean waiting for Blender.
    let launched = env::current_exe().and_then(|program| {
        Command::new(program)
            .arg("launch")
            .arg(blender)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    });
    if !launched.is_ok_and(|status| status.success()) {
        return Err(format!("cannot start {}", blender.display()));
    }
    let deadline = Instant::now() + START_PATIENCE;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(200));
        for session in session::list() {
            if !before.contains(&session.pid)
                && let Ok(link) = Link::connect(&session, client)
            {
                link.close();
                return Ok("Blender is open and connected.".into());
            }
        }
    }
    Err(
        "Blender was started, but its add-on did not answer. Run setup with action 'install' and \
         restart Blender"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_the_standard() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn the_package_has_every_file_of_the_addon() {
        let mut on_disk: Vec<String> = fs::read_dir("addon/blender_mcp")
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "__pycache__")
            .collect();
        on_disk.sort();
        let packed: Vec<&str> = ADDON.iter().map(|(name, _)| *name).collect();
        assert_eq!(packed, on_disk);
    }

    #[test]
    fn the_versions_agree() {
        let version = env!("CARGO_PKG_VERSION");
        for (file, line) in [
            (
                include_str!("../addon/blender_mcp/blender_manifest.toml"),
                format!("\nversion = \"{version}\""),
            ),
            (
                include_str!("../addon/blender_mcp/__init__.py"),
                format!("__version__ = \"{version}\""),
            ),
            (
                include_str!("../plugins/blender/.codex-plugin/plugin.json"),
                format!("\"version\": \"{version}\""),
            ),
            (
                include_str!("../plugins/blender/.claude-plugin/plugin.json"),
                format!("\"version\": \"{version}\""),
            ),
        ] {
            assert!(file.contains(&line), "{line}");
        }
    }
}
