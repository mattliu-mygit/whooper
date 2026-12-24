//! What Whooper adds to eevee-os's process control (eevee_os::process and eevee_os::signals, which
//! every product shares): the exit code a stopped command returns, its 4-second grace, waits that
//! say how a child ended (Ended), and the restart that outlives its starter (spawn_apart).
//!
//! Every program Whooper starts runs in a session of its own (eevee_os::process::spawn_in_session),
//! so it and everything it starts form one process group, and none of it reads the terminal. When
//! the program ends, passes its time limit, or the command that started it stops, its tree is
//! stopped (stop_tree): a TERM to its group, then, once the group ended or 4 seconds later, a SIGKILL
//! to whatever is left of it and of every group below it, so no part of a review, such as a server a
//! probe started, keeps running. A child in this command's own group, as ask-read starts git, is
//! stopped the same way process by process.

use eevee_os::process::{self, Limits, RunError};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

/// How long stop_tree, and the waits below, give a child's tree after its TERM before they SIGKILL
/// what is left: under the 5 seconds Prompting Time gives whooper run between its TERM and its
/// SIGKILL, so whooper run's own stop ends what it started first.
pub const TERM_GRACE: Duration = Duration::from_secs(4);
const _: () = assert!(TERM_GRACE.as_millis() < 5000);

/// The error a command returns when a signal stopped it: exit code 130, as a shell's.
pub fn stopped() -> crate::fsx::Exit {
    crate::fsx::Exit::new(130, "")
}

/// Fails with stopped once a signal asked this command to stop.
pub fn check() -> crate::fsx::Result<()> {
    if eevee_os::signals::stopping() {
        return Err(stopped());
    }
    Ok(())
}

/// Starts whooper with args through a shell that starts it in the background and ends at once, in a
/// session of its own, so its parent is gone once it starts: stop_tree, which finds what to stop
/// through parent process IDs, never reaches it, and it outlives a stop that kills the command that
/// started it. What it prints is appended to log.
pub fn spawn_apart<S: AsRef<std::ffi::OsStr>>(
    args: &[S],
    log: &std::path::Path,
) -> std::io::Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >>\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(log)
        .arg(crate::fsx::me()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    process::spawn_in_session(&mut command)?.wait()?;
    Ok(())
}

/// How a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exited(i32),
    TimedOut,
    Stopped,
}

impl From<Result<ExitStatus, RunError>> for Ended {
    /// How an eevee_os::process wait ended; exit code 1 when the child couldn't be waited for.
    fn from(waited: Result<ExitStatus, RunError>) -> Ended {
        match waited {
            Ok(status) => Ended::Exited(code(status)),
            Err(RunError::TimedOut) => Ended::TimedOut,
            Err(RunError::Stopped) => Ended::Stopped,
            Err(RunError::Spawn(_) | RunError::Output(_)) => Ended::Exited(1),
        }
    }
}

/// The exit code of status, with 128 plus the signal for a program a signal ended.
pub fn code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// What ends a wait besides the child's exit: limit, and a signal that asks this command to stop.
fn limits(limit: Option<Duration>) -> Limits<'static> {
    Limits {
        limit,
        stop: Some(&eevee_os::signals::stopping),
    }
}

/// Stops the child pid's whole tree (eevee_os::process::stop_tree) with TERM_GRACE.
pub fn stop_tree(pid: i32) {
    process::stop_tree(pid as u32, TERM_GRACE);
}

/// Waits for child until it exits, passes limit, or a signal asks this command to stop, and stops its
/// whole tree with TERM_GRACE before returning, whatever happened.
pub fn wait(child: &mut Child, limit: Option<Duration>) -> Ended {
    wait_ticking(child, limit, || {})
}

/// wait that calls tick between its looks at child, such as whooper run's check for a sync that is
/// due while its round runs. The wait goes on while tick runs.
pub fn wait_ticking(child: &mut Child, limit: Option<Duration>, tick: impl FnMut()) -> Ended {
    process::wait(child, limits(limit), TERM_GRACE, tick).into()
}

/// wait_ticking for this process's child pid, which it knows by process ID only, as whooper run knows
/// the round it started before it restarted in place (eevee_os::process::is_child).
pub fn wait_pid_ticking(pid: i32, tick: impl FnMut()) -> Ended {
    process::wait_pid(pid as u32, limits(None), TERM_GRACE, tick).into()
}

/// What run_captured returns: the exit code, or None once the command passed its limit or this
/// command was stopped, with its output and error output.
pub struct Captured {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Runs command in a session of its own with no input and its output captured. Unlike
/// eevee_os::process::run, whose child shares the terminal's session, none of it can read the
/// terminal, such as git asking for a password, and its tree gets TERM_GRACE.
pub fn run_captured(command: &mut Command, limit: Option<Duration>) -> std::io::Result<Captured> {
    use std::io::{Read, Seek};
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    command
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = process::spawn_in_session(command)?;
    let ended = wait(&mut child, limit);
    let read = |mut f: std::fs::File| -> String {
        let mut bytes = Vec::new();
        let _ = f.rewind();
        let _ = f.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(Captured {
        code: match ended {
            Ended::Exited(c) => Some(c),
            _ => None,
        },
        out: read(out),
        err: read(err),
    })
}

/// wait, for a wait whose end means a process failed to do what it should have by then, such as an
/// ask that saved no record after its stop, times WHOOPER_WAIT_SCALE when that is a number above 1.
/// The black-box tests set it, so a loaded machine's slow process starts don't run such waits out;
/// unset, the wait is as given.
pub fn give_up_after(wait: Duration) -> Duration {
    let scale = std::env::var("WHOOPER_WAIT_SCALE")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 1.0)
        .unwrap_or(1.0);
    wait.mul_f64(scale)
}
