//! Adds the plugin to Codex and Claude Code, and takes out what version 0.2 left there.
//!
//! Everything goes through the clients' own commands. Their settings files are never touched.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

/// Where the clients get the plugin from, unless `--from` names a folder.
const SOURCE: &str = "WojciechKownacki/blender-mcp-turbo";
const PLUGIN: &str = "blender@blender-mcp";
/// The name under which the README of version 0.2 told people to register the server.
const OLD_SERVER: &str = "blender";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Client {
    Codex,
    Claude,
}

/// Reads `codex`, `claude` or `both`.
pub fn parse(name: &str) -> Option<Vec<Client>> {
    match name.trim().to_ascii_lowercase().as_str() {
        "codex" | "1" => Some(vec![Client::Codex]),
        "claude" | "2" => Some(vec![Client::Claude]),
        "both" | "3" => Some(vec![Client::Codex, Client::Claude]),
        _ => None,
    }
}

impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Client::Codex => "Codex",
            Client::Claude => "Claude Code",
        }
    }

    /// The command line program, if it is installed.
    pub fn program(self) -> Option<PathBuf> {
        let name = match self {
            Client::Codex => "codex",
            Client::Claude => "claude",
        };
        // npm puts a .cmd file on the path on Windows, the installers an .exe.
        let endings: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd"]
        } else {
            &[""]
        };
        env::split_paths(&env::var_os("PATH")?)
            .flat_map(|folder| {
                endings
                    .iter()
                    .map(move |ending| folder.join(format!("{name}{ending}")))
            })
            .find(|path| path.is_file())
    }

    /// Registers the marketplace and installs the plugin. Both commands may be repeated.
    pub fn add_plugin(self, source: Option<&str>) -> Result<(), String> {
        let source = source.unwrap_or(SOURCE);
        self.run(&["plugin", "marketplace", "add", source])?;
        match self {
            Client::Codex => self.run(&["plugin", "add", PLUGIN]),
            Client::Claude => self.run(&["plugin", "install", PLUGIN]),
        }
        .map(drop)
    }

    /// Removes the hand-made entry of version 0.2, so that the tools do not appear twice.
    /// Only an entry that starts this program is touched. Returns whether there was one.
    pub fn remove_old_server(self) -> Result<bool, String> {
        let entry = match self {
            Client::Codex => self.run(&["mcp", "get", OLD_SERVER, "--json"]),
            Client::Claude => self.run(&["mcp", "get", OLD_SERVER]),
        };
        if !entry.is_ok_and(|text| starts_this_program(&text)) {
            return Ok(false);
        }
        self.run(&["mcp", "remove", OLD_SERVER]).map(|_| true)
    }

    fn run(self, arguments: &[&str]) -> Result<String, String> {
        let program = self
            .program()
            .ok_or_else(|| format!("{} is not installed", self.name()))?;
        let output = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run {}: {error}", self.name()))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            return Ok(text);
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{} refused \"{}\": {} {}",
            self.name(),
            arguments.join(" "),
            text.trim(),
            errors.trim()
        ))
    }
}

/// Whether the description of a server names a program called blender-mcp. The server of the
/// plugin has the same name in Codex and does not count.
fn starts_this_program(entry: &str) -> bool {
    entry.lines().any(|line| {
        let line = line.trim().to_ascii_lowercase();
        line.trim_start_matches('"').starts_with("command")
            && line.contains("blender-mcp")
            && !line.contains("\"./server/")
    })
}

/// The checkout that this program lies in, if it was built or downloaded together with the plugin.
pub fn own_checkout() -> Option<PathBuf> {
    let program = fs::canonicalize(env::current_exe().ok()?).ok()?;
    program
        .ancestors()
        .find(|folder| is_checkout(folder))
        .map(|folder| plain(&folder.to_string_lossy()).into())
}

/// Windows returns resolved paths as `\\?\C:\...`, which Claude Code does not accept.
fn plain(path: &str) -> &str {
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

fn is_checkout(folder: &Path) -> bool {
    folder.join(".claude-plugin/marketplace.json").is_file()
        && folder.join(".agents/plugins/marketplace.json").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clients_are_chosen_by_name_or_number() {
        assert_eq!(parse("codex"), Some(vec![Client::Codex]));
        assert_eq!(parse(" Claude\r\n"), Some(vec![Client::Claude]));
        assert_eq!(parse("3"), Some(vec![Client::Codex, Client::Claude]));
        assert_eq!(parse("cursor"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn only_entries_of_this_program_are_old_ones() {
        assert!(starts_this_program(
            "blender:\n  Scope: User config\n  Command: C:\\tools\\blender-mcp.exe\n"
        ));
        assert!(starts_this_program(
            "{\n  \"transport\": {\n    \"command\": \"/opt/blender-mcp\"\n  }\n}"
        ));
        // As `claude mcp get` prints what the README of version 0.2 told people to register.
        assert!(starts_this_program(
            "blender:\n  Scope: User config (available in all your projects)\n  Status: \u{2713} Connected\n  Type: stdio\n  Command: C:\\tools\\blender-mcp\\target\\release\\blender-mcp.exe\n  Args:\n  Environment:\n    BLENDER_MCP_TOKEN=abc\n"
        ));
        assert!(!starts_this_program(
            "blender:\n  Command: uvx\n  Args: other-mcp\n"
        ));
        assert!(!starts_this_program("no server blender-mcp"));
        assert!(!starts_this_program(
            "{\n  \"transport\": {\n    \"command\": \"./server/blender-mcp\"\n  }\n}"
        ));
    }

    #[test]
    fn paths_are_handed_over_in_their_usual_form() {
        assert_eq!(plain(r"\\?\C:\tools\blender"), r"C:\tools\blender");
        assert_eq!(plain("/opt/blender-mcp"), "/opt/blender-mcp");
    }

    #[test]
    fn both_marketplaces_offer_the_same_plugin() {
        let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let codex = read(include_str!("../.agents/plugins/marketplace.json"));
        let claude = read(include_str!("../.claude-plugin/marketplace.json"));
        for market in [&codex, &claude] {
            let name = market["plugins"][0]["name"].as_str().unwrap();
            let market = market["name"].as_str().unwrap();
            assert_eq!(format!("{name}@{market}"), PLUGIN);
        }
        assert_eq!(
            codex["plugins"][0]["source"]["path"],
            claude["plugins"][0]["source"]
        );
    }
}
