//! `whooper-fake-provider serve`: eevee-sandbox's fake provider, which the black-box tests name as a
//! provider's command in eevee's config, with its state in `$FAKE_PROVIDER_STATE`. It serves the
//! contract with each environment as a folder on the Mac. `scripts/build-release` ships only
//! `whooper`, never this.
//!
//! With `$FAKE_PROVIDER_LOG` set, it records every message: it serves through a copy of itself, and
//! appends each line Whooper sends to the log as `> <line>` and each line the provider sends as
//! `< <line>`, so a test can read what was created and check that no message held a secret. With
//! `$FAKE_PROVIDER_DELETE_SECONDS` set too, it holds back each delete that many seconds, as a slow
//! provider's. With `$FAKE_PROVIDER_QUOTA` set to a file's path too, it answers each `create`
//! with a `quota` error while that file exists, or, when the file says `snapshot`, each `create` from a
//! snapshot alone, such as an agent step's, as a provider whose quota is used up. With
//! `$FAKE_PROVIDER_NO_START` set to a file's path too, it answers each `create` with a `no_response`
//! error, as CoreWeave's when a sandbox didn't reach running in time, while the file holds a number
//! above 0, which each such answer counts down. With `$FAKE_PROVIDER_SNAPSHOT_QUOTA` set to a file's
//! path too, it answers each `snapshot` with a `quota` error while the file holds a number above 0,
//! which each such answer counts down, as a provider out of room for snapshots.

use eevee_sandbox::spawn::Spawn;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args != ["serve"] {
        eprintln!("usage: whooper-fake-provider serve");
        return ExitCode::from(2);
    }
    if let Some(log) = std::env::var_os("FAKE_PROVIDER_LOG") {
        return match recorded(Path::new(&log)) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("whooper-fake-provider: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(state) = std::env::var_os("FAKE_PROVIDER_STATE") else {
        eprintln!("whooper-fake-provider: set FAKE_PROVIDER_STATE to the folder for its state");
        return ExitCode::from(2);
    };
    match eevee_sandbox::fake::serve(Path::new(&state)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("whooper-fake-provider: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Serves through a copy of this program, without the log's variable, copying each line both ways
/// and appending it to log.
fn recorded(log: &Path) -> std::io::Result<ExitCode> {
    let file = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?,
    ));
    let mut child = Command::new(std::env::current_exe()?)
        .arg("serve")
        .env_remove("FAKE_PROVIDER_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_locked()?;
    let to_child = Arc::new(Mutex::new(child.stdin.take().expect("stdin is piped")));
    // FAKE_PROVIDER_DELETE_SECONDS holds back each delete that long, as a slow provider's.
    let delay = std::env::var("FAKE_PROVIDER_DELETE_SECONDS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(std::time::Duration::from_secs);
    let quota = std::env::var_os("FAKE_PROVIDER_QUOTA").map(std::path::PathBuf::from);
    let no_start = std::env::var_os("FAKE_PROVIDER_NO_START").map(std::path::PathBuf::from);
    let snapshot_quota =
        std::env::var_os("FAKE_PROVIDER_SNAPSHOT_QUOTA").map(std::path::PathBuf::from);
    let mut held = Vec::new();
    let from_child = child.stdout.take().expect("stdout is piped");
    let out = std::thread::spawn({
        let file = file.clone();
        move || {
            let mut stdout = std::io::stdout();
            for line in BufReader::new(from_child).lines() {
                let Ok(line) = line else { break };
                record(&file, '<', &line);
                if writeln!(stdout, "{line}")
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    let send = |line: &str| {
        let mut to_child = to_child.lock().unwrap();
        writeln!(to_child, "{line}").and_then(|()| to_child.flush())
    };
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        record(&file, '>', &line);
        let message = serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default();
        if let Some(answer) = quota
            .as_deref()
            .and_then(|file| no_room(file, &message))
            .or_else(|| {
                no_start
                    .as_deref()
                    .and_then(|file| not_started(file, &message))
            })
            .or_else(|| {
                snapshot_quota
                    .as_deref()
                    .and_then(|file| no_snapshot_room(file, &message))
            })
        {
            record(&file, '<', &answer);
            let mut stdout = std::io::stdout();
            if writeln!(stdout, "{answer}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                break;
            }
            continue;
        }
        if let Some(delay) = delay.filter(|_| {
            matches!(
                message["method"].as_str(),
                Some("delete" | "delete_snapshot")
            )
        }) {
            let to_child = to_child.clone();
            held.push(std::thread::spawn(move || {
                std::thread::sleep(delay);
                let mut to_child = to_child.lock().unwrap();
                let _ = writeln!(to_child, "{line}").and_then(|()| to_child.flush());
            }));
            continue;
        }
        if send(&line).is_err() {
            break;
        }
    }
    for held in held {
        let _ = held.join();
    }
    drop(to_child);
    let status = child.wait()?;
    let _ = out.join();
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The `quota` error the provider answers message with while the file quota exists: to each
/// `create`, or, when the file says `snapshot`, each `create` from a snapshot.
fn no_room(quota: &Path, message: &serde_json::Value) -> Option<String> {
    let from_snapshot = !message["params"]["from_snapshot"].is_null();
    let only_snapshots = std::fs::read_to_string(quota).ok()?.trim() == "snapshot";
    (message["method"] == "create" && (from_snapshot || !only_snapshots)).then(|| {
        serde_json::json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32000,
            "message": "the fake provider's quota is used up",
            "data": {"kind": "quota", "retry_after_seconds": null}}})
        .to_string()
    })
}

/// The `quota` error the provider answers a `snapshot` with while the file quota holds a number
/// above 0, which it counts down.
fn no_snapshot_room(quota: &Path, message: &serde_json::Value) -> Option<String> {
    if message["method"] != "snapshot" {
        return None;
    }
    let left: u32 = std::fs::read_to_string(quota).ok()?.trim().parse().ok()?;
    if left == 0 {
        return None;
    }
    std::fs::write(quota, (left - 1).to_string()).ok()?;
    Some(
        serde_json::json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32000,
            "message": "CWSANDBOX_FSS_QUOTA_EXCEEDED",
            "data": {"kind": "quota", "retry_after_seconds": null}}})
        .to_string(),
    )
}

/// The `no_response` error the provider answers a `create` with while the file no_start holds a
/// number above 0, which it counts down.
fn not_started(no_start: &Path, message: &serde_json::Value) -> Option<String> {
    if message["method"] != "create" {
        return None;
    }
    let left: u32 = std::fs::read_to_string(no_start)
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if left == 0 {
        return None;
    }
    std::fs::write(no_start, (left - 1).to_string()).ok()?;
    Some(
        serde_json::json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32000,
            "message": "Timed out waiting for sandbox to reach status 'running'.",
            "data": {"kind": "no_response", "retry_after_seconds": null}}})
        .to_string(),
    )
}

/// Appends `<way> <line>` to the log in one write, so the lines of two providers that share the log,
/// such as a review's and the cleanup a stop starts beside it, never interleave.
fn record(file: &Mutex<std::fs::File>, way: char, line: &str) {
    let _ = file
        .lock()
        .unwrap()
        .write_all(format!("{way} {line}\n").as_bytes());
}
