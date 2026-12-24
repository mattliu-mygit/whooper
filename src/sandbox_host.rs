//! `whooper sandbox` for an agent that has no Forge key: whooper run runs it for the agent.
//!
//! No agent, setup script, or step on this machine gets WANDB_API_KEY (agent::github::seal), which
//! eevee's CoreWeave provider reads its Forge key from, else from the macOS Keychain. So when an
//! agent's command runs `whooper sandbox` and finds neither (key_reachable), it sends its arguments
//! and folder over a socket whooper run serves, in a folder of the user's temporary folder only the
//! user can open, named in <state>/SOCKET_FILE. whooper run, whose own environment holds the key,
//! runs `whooper sandbox` with them in that folder, as sandbox_check.rs runs it for anyone else, and
//! sends back what it prints and its exit code; the key stays in whooper run and the provider it
//! starts, and never reaches the agent. One request per connection, a line of JSON each way:
//!
//! ```text
//! -> {"sandbox": {"args": [...], "cwd": "/path"}}
//! <- {"out": "line\n"} | {"err": "line\n"} ... then {"exit": 0} or {"error": "why"}
//! ```
//!
//! A connection that closes before the command ends, as when the agent stops it, stops it.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

use crate::agent::github::FORGE_KEY;
use crate::fsx::{self, Exit, Result};
use crate::proc;

/// The JSON lines a stream sends, as a channel that closes when the stream does.
fn lines(stream: &UnixStream) -> Result<Receiver<Value>> {
    let reader = BufReader::new(stream.try_clone()?);
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in reader.lines() {
            let Ok(line) = line else {
                return;
            };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if send.send(value).is_err() {
                return;
            }
        }
    });
    Ok(lines)
}

/// Sends value on stream as one JSON line.
fn send(stream: &mut UnixStream, value: &Value) -> std::io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())
}

/// The file in Whooper's state naming the socket whooper run serves.
const SOCKET_FILE: &str = "sandbox-host.json";
/// How often a side looks for a stop.
const LOOK: Duration = Duration::from_millis(50);

/// Whether a provider started here finds a Forge key: in WANDB_API_KEY, or on macOS in the
/// Keychain item eevee's CoreWeave provider reads.
pub fn key_reachable() -> bool {
    std::env::var_os(FORGE_KEY).is_some_and(|k| !k.is_empty())
        || cfg!(target_os = "macos")
            && Command::new("security")
                .args(["find-generic-password", "-s", "eevee.coreweave"])
                .args(["-a", "forge-api-key"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status_locked()
                .is_ok_and(|s| s.success())
}

/// Whether this `whooper sandbox` goes to whooper run: an agent started it, and it finds no key.
pub fn relayed() -> bool {
    eevee_os::agent::started_by_agent() && !key_reachable()
}

/// Has whooper run run `whooper sandbox` with args in this folder, printing what it prints and
/// exiting with its exit code.
pub fn relay(state: &Path, args: &[String]) -> Result<()> {
    let not_running = || {
        Exit::new(
            1,
            "whooper sandbox: an agent's commands get no Forge key, so whooper run starts the sandbox for them, and whooper run isn't running; Start in Prompting Time, or bin/whooper run, starts it",
        )
    };
    let socket = fsx::read_json(&state.join(SOCKET_FILE))
        .and_then(|v| v["socket"].as_str().map(PathBuf::from))
        .ok_or_else(not_running)?;
    let mut stream = UnixStream::connect(&socket).map_err(|_| not_running())?;
    let cwd = std::env::current_dir()?;
    send(&mut stream, &json!({"sandbox": {"args": args, "cwd": cwd}}))?;
    let said = lines(&stream)?;
    loop {
        let line = match said.recv_timeout(LOOK) {
            Ok(line) => line,
            // Returning closes the connection, which stops the command.
            Err(RecvTimeoutError::Timeout) => {
                proc::check()?;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                crate::fail!("whooper sandbox: whooper run ended before the command did")
            }
        };
        if let Some(text) = line["out"].as_str() {
            let mut out = std::io::stdout();
            let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        } else if let Some(text) = line["err"].as_str() {
            let _ = std::io::stderr().write_all(text.as_bytes());
        } else if let Some(code) = line["exit"].as_i64() {
            return match code {
                0 => Ok(()),
                code => Err(Exit::new(code.clamp(1, 255) as i32, "")),
            };
        } else {
            crate::fail!(
                "whooper sandbox: {}",
                line["error"]
                    .as_str()
                    .unwrap_or("whooper run sent nothing it knows")
            )
        }
    }
}

/// Serves `whooper sandbox` for agents on a thread of whooper run's own, until it exits.
pub fn serve(state: &Path) {
    let served =
        crate::agent::broker::private_socket("whooper-sandbox", true).and_then(|(l, socket)| {
            let named = json!({"pid": std::process::id(), "socket": socket});
            eevee_os::fs::write_atomic(
                &state.join(SOCKET_FILE),
                fsx::pretty(&named).as_bytes(),
                0o600,
            )?;
            Ok(l)
        });
    let listener: UnixListener = match served {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("whooper-run: agents can't run whooper sandbox through it: {e}");
            return;
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
}

/// Runs the request a connection sends, sending back what the command prints and how it ended.
fn answer(stream: UnixStream) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut first = String::new();
    let _ = reader.read_line(&mut first);
    let request: Value = serde_json::from_str(&first).unwrap_or_default();
    let stream = Arc::new(Mutex::new(stream));
    let say = |value: Value| {
        let mut stream = stream.lock().unwrap_or_else(|p| p.into_inner());
        let _ = send(&mut stream, &value);
    };
    let args: Vec<String> = request["sandbox"]["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect();
    let cwd = request["sandbox"]["cwd"].as_str().unwrap_or_default();
    if args.is_empty() || !Path::new(cwd).is_absolute() {
        return say(json!({"error": "whooper run takes a whooper sandbox command and its folder"}));
    }
    if !key_reachable() {
        return say(
            json!({"error": "whooper run has no Forge key either. Allow Whooper your Forge key in Prompting Time → Settings → Access"}),
        );
    }
    let child = fsx::me().and_then(|me| {
        Command::new(me)
            .arg("sandbox")
            .args(&args)
            .current_dir(cwd)
            .env_remove(eevee_os::agent::AGENT_VAR)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_locked()
    });
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return say(json!({"error": format!("whooper sandbox didn't start: {e}")})),
    };
    // The connection's end, before the command's, stops it.
    let gone = Arc::new(AtomicBool::new(false));
    std::thread::spawn({
        let gone = Arc::clone(&gone);
        move || {
            let _ = reader.read_to_end(&mut Vec::new());
            gone.store(true, Ordering::SeqCst);
        }
    });
    let copies = [
        (
            "out",
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
        ),
        (
            "err",
            child
                .stderr
                .take()
                .map(|e| Box::new(e) as Box<dyn Read + Send>),
        ),
    ]
    .map(|(key, from)| {
        let stream = Arc::clone(&stream);
        std::thread::spawn(move || {
            let Some(from) = from else { return };
            let mut from = BufReader::new(from);
            let mut line = Vec::new();
            while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let text = String::from_utf8_lossy(&line).into_owned();
                let mut stream = stream.lock().unwrap_or_else(|p| p.into_inner());
                let _ = send(&mut stream, &json!({ key: text }));
                line.clear();
            }
        })
    });
    let mut stopped = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        if gone.load(Ordering::SeqCst) && !stopped {
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            stopped = true;
        }
        std::thread::sleep(LOOK);
    };
    for copy in copies {
        let _ = copy.join();
    }
    say(json!({"exit": status.and_then(|s| s.code()).unwrap_or(1)}));
}
