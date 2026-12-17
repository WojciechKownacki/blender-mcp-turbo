//! blender-mcp: lets Codex and Claude Code work in a running Blender.
//!
//! Started without arguments it is an MCP server on stdin and stdout, which is how the clients
//! run it. The other commands are for people: they set everything up and show what runs.

mod blend;
mod calls;
mod catalog;
mod check;
mod clients;
mod compare;
mod expr;
mod jpeg;
mod link;
mod mcp;
mod mesh;
mod picture;
mod session;
mod setup;
mod steps;
mod tools;

use std::io::{self, BufReader, IsTerminal, Write};
use std::process::ExitCode;

const HELP: &str = "\
blender-mcp - lets Codex and Claude Code work in Blender

  blender-mcp                  run the MCP server on stdin and stdout
  blender-mcp setup            install everything: the Blender add-on and the plugin
      --client codex|claude|both   which program to set up; asks if left out
      --blender PATH               which Blender; found by itself if left out
      --from FOLDER|OWNER/REPO     where the plugin comes from
      --yes                        do not ask
  blender-mcp start [BLENDER]  open Blender and wait for the add-on
  blender-mcp status           show the Blenders that can be reached
  blender-mcp package FILE     write the add-on as an extension package
  blender-mcp --version";

/// The name under which `start` and `status` connect.
const MYSELF: &str = "blender-mcp";

/// Requests may hold whole meshes, and a small buffer would mean thousands of reads.
const INPUT_BUFFER: usize = 1 << 16;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let outcome = match arguments[..] {
        [] | ["serve"] => {
            if io::stdin().is_terminal() {
                eprintln!("{HELP}\n\nWaiting for an MCP client on standard input.");
            }
            let server = mcp::Server::new(Box::new(io::stdout()));
            let input = BufReader::with_capacity(INPUT_BUFFER, io::stdin());
            server.serve(input).map_err(|error| error.to_string())
        }
        ["setup", ref options @ ..] => set_up(options),
        // For `setup::start`, which explains why there is a process in between.
        ["launch", blender] => setup::launch(blender.as_ref()),
        ["start", ref path @ ..] if path.len() < 2 => setup::choose_blender(path.first().copied())
            .and_then(|path| say(setup::start(&path, MYSELF))),
        ["status"] => {
            status();
            Ok(())
        }
        ["package", file] => std::fs::write(file, setup::package()).map_err(|e| e.to_string()),
        ["--version" | "-V"] => say(Ok(format!("blender-mcp {}", env!("CARGO_PKG_VERSION")))),
        ["--help" | "-h"] => say(Ok(HELP.into())),
        _ => Err(format!("unknown arguments\n\n{HELP}")),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("blender-mcp: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn say(message: Result<String, String>) -> Result<(), String> {
    println!("{}", message?);
    Ok(())
}

fn ask(question: &str) -> Result<String, String> {
    print!("{question}");
    io::stdout().flush().ok();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    Ok(answer.trim().to_owned())
}

/// `blender-mcp setup`: the add-on, then the plugin in the chosen programs.
fn set_up(options: &[&str]) -> Result<(), String> {
    let (mut chosen, mut blender, mut source, mut sure) = (None, None, None, false);
    let mut options = options.iter().copied();
    while let Some(option) = options.next() {
        let mut value = || options.next().ok_or(format!("{option} needs a value"));
        match option {
            "--client" => {
                let name = value()?;
                let clients = clients::parse(name);
                chosen = Some(clients.ok_or("--client is codex, claude or both")?);
            }
            "--blender" => blender = Some(value()?),
            "--from" => source = Some(value()?.to_owned()),
            "--yes" => sure = true,
            _ => return Err(format!("unknown option {option}\n\n{HELP}")),
        }
    }
    let chosen = match chosen {
        Some(chosen) => chosen,
        None if !io::stdin().is_terminal() => {
            return Err("say which program to set up: --client codex, claude or both".into());
        }
        None => clients::parse(&ask(
            "Which program should work with Blender?\n  1  Codex\n  2  Claude Code\n  3  both\n> ",
        )?)
        .ok_or("nothing was changed")?,
    };
    if let Some(missing) = chosen.iter().find(|client| client.program().is_none()) {
        return Err(format!(
            "{} was not found; install it first, or choose the other program with --client",
            missing.name()
        ));
    }
    let blender = setup::choose_blender(blender)?;
    // A checkout next to this program is the newest source there is.
    let source =
        source.or_else(|| clients::own_checkout().map(|path| path.to_string_lossy().into_owned()));
    let names: Vec<&str> = chosen.iter().map(|client| client.name()).collect();
    println!(
        "This will\n  - install the add-on \"Blender MCP\" in {}\n  - add the plugin \"blender\" to {}",
        blender.display(),
        names.join(" and ")
    );
    println!("  - remove the server that version 0.2 registered as \"blender\", if there is one");
    if !sure && !ask("Continue? [y/N] ")?.eq_ignore_ascii_case("y") {
        return Err("nothing was changed".into());
    }
    say(setup::install(&blender))?;
    for client in chosen {
        if client.remove_old_server()? {
            println!("{}: the entry of version 0.2 was removed.", client.name());
        }
        client.add_plugin(source.as_deref())?;
        println!(
            "{}: the plugin is installed. Start a new session to use it.",
            client.name()
        );
    }
    Ok(())
}

fn status() {
    let sessions = session::list();
    let mut reached = 0;
    for session in &sessions {
        if let Ok(link) = link::Link::connect(session, MYSELF) {
            let file = if link.hello.file.is_empty() {
                "not saved yet"
            } else {
                &link.hello.file
            };
            println!(
                "Blender {} (pid {}): {file}",
                link.hello.blender, session.pid
            );
            reached += 1;
        }
    }
    if reached == 0 {
        println!("No running Blender with the add-on.");
        for path in setup::find_blenders() {
            println!("Found {path}");
        }
    }
}
