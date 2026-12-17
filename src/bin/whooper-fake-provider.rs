//! `whooper-fake-provider serve`: eevee-sandbox's fake provider, which the black-box tests name as a
//! provider's command in eevee's config, with its state in `$FAKE_PROVIDER_STATE`. It serves the
//! contract with each environment as a folder on the Mac. `scripts/build-release` ships only
//! `whooper`, never this.
//!
//! With `$FAKE_PROVIDER_LOG` set, it records every message: it serves through a copy of itself, and
//! appends each line Whooper sends to the log as `> <line>` and each line the provider sends as
//! `< <line>`, so a test can read what was created and check that no message held a secret.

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
        .spawn()?;
    let mut to_child = child.stdin.take().expect("stdin is piped");
    let from_child = child.stdout.take().expect("stdout is piped");
    let out = std::thread::spawn({
        let file = file.clone();
        move || {
            let mut stdout = std::io::stdout();
            for line in BufReader::new(from_child).lines() {
                let Ok(line) = line else { break };
                let _ = writeln!(file.lock().unwrap(), "< {line}");
                if writeln!(stdout, "{line}")
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(file.lock().unwrap(), "> {line}");
        if writeln!(to_child, "{line}")
            .and_then(|()| to_child.flush())
            .is_err()
        {
            break;
        }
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
