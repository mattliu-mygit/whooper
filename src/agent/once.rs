//! The jobs eevee runs (`eevee::once::run_once`): a review and a judgment on the poll model, which
//! each adapter says as eevee takes a run (Once): the CLI with its model and options, what the run
//! may do (a level, whose settings load, its folders, network, web, effort, and whether its session
//! is kept), where it starts, the JSON Schema its answer fits, and its prompt, which eevee gives the
//! CLI on stdin, or in a file for Devin.
//!
//! eevee runs the CLI in a process group of its own with a minimal environment: the platform's
//! essentials, the CLI's login, and what Whooper adds. Whooper adds this process's whole
//! environment, as every agent got before eevee, with the caller's variables, the job's tools on
//! PATH, and the agents' GitHub access laid over it (github::additions), which also takes out every
//! variable that hands gh or git a credential. A run in an isolated home (a Codex poll) gets all of
//! it but the variables that say where the CLI keeps its files (ISOLATED_HOME_ENV), which eevee
//! refuses there. eevee writes the CLI's output to a folder of the run's own, whose files go where
//! Whooper's records keep them once the run ends.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use eevee::error::Kind;
use eevee::once::Transcript;
use eevee::spec::{Additions, Effort, Login, Placement, Profile, RunSpec, Settings};
use serde_json::Value;

use super::broker::Broker;
use super::{Job, Start, answered, github};
use crate::config::Whooper;
use crate::fsx::Result;
use crate::proc::{self, Ended};

/// The variables eevee refuses in additions for a run in an isolated home, which it gives a HOME of
/// its own: the run's CLI would find the user's files by them (eevee's spec::check_isolated_env).
/// A Codex poll ran with them before eevee, and with the user's HOME; now it runs with the login
/// alone.
const ISOLATED_HOME_ENV: [&str; 5] = [
    "HOME",
    "CODEX_HOME",
    "DEVIN_SESSIONS_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// One job's run as eevee takes it, and where its transcript files go once it ends.
pub(super) struct Once {
    pub agent: eevee::spec::Agent,
    pub profile: Profile,
    /// The folder the run starts in.
    pub workdir: PathBuf,
    pub answer_schema: Option<Value>,
    /// Lets level full run on this Mac, as a Devin review does in Devin's dangerous mode.
    pub allow_full_locally: bool,
    pub prompt: String,
    /// Where the CLI's output goes: Claude's and Codex's JSON lines, or what Devin prints; None
    /// drops it.
    pub raw: Option<PathBuf>,
    /// Where the CLI's error output goes; None writes it to this command's, as a Claude poll's went.
    pub stderr: Option<PathBuf>,
    /// Where Devin's export of its session goes; None drops it.
    pub export: Option<PathBuf>,
}

/// How a run ended, and its answer: Codex's last message, Devin's answer file or what it printed,
/// or Claude's result.
pub(super) struct Ran {
    pub ended: Ended,
    pub answer: String,
}

/// The effort [agents.<agent>] effort names, medium by default, as eevee takes it.
pub(super) fn effort(whooper: &Whooper, agent: &str) -> Result<Effort> {
    Ok(match whooper.effort(agent).as_str() {
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::XHigh,
        "max" => Effort::Max,
        other => crate::fail!(
            "whooper: [agents.{agent}] effort is {other}, but Whooper runs low, medium, high, xhigh, or max"
        ),
    })
}

/// The JSON Schema in file.
pub(super) fn schema(file: &Path) -> Result<Value> {
    Ok(serde_json::from_str(&fs::read_to_string(file)?)?)
}

/// The folder a run starts in: folder, else this command's.
pub(super) fn workdir(folder: Option<&Path>) -> Result<PathBuf> {
    match folder {
        Some(folder) => Ok(folder.to_path_buf()),
        None => Ok(std::env::current_dir()?),
    }
}

/// Runs once within limit, with broker as the job's GitHub reader, telling watch it started and
/// what it does as eevee reads it, so the watchdog counts it as activity and can stop it to start it
/// again. A signal that stops this command stops the run.
pub(super) fn run(
    s: &Start,
    name: &str,
    once: Once,
    limit: Duration,
    broker: Option<&Broker>,
    watch: Option<&crate::watch::Watch>,
) -> Result<Ran> {
    let mut env = eevee::env::process_env();
    if matches!(once.agent, eevee::spec::Agent::Devin { .. }) {
        for name in super::devin::DESKTOP_ENV {
            env.remove(name);
        }
    }
    env.extend(s.env.iter().cloned());
    if let Some(path) = &s.path {
        env.insert("PATH".into(), path.to_string_lossy().into_owned());
    }
    github::additions(s.whooper, broker, &mut env);
    if once.profile.settings == Settings::None {
        for name in ISOLATED_HOME_ENV {
            env.remove(name);
        }
    }
    let transcripts = tempfile::tempdir()?;
    let spec = RunSpec {
        agent: once.agent.clone(),
        profile: once.profile.clone(),
        workdir: once.workdir.clone(),
        placement: Placement::Local,
        login: Login::Stored,
        additions: Additions {
            env,
            ..Additions::default()
        },
        system_prompt: None,
        answer_schema: once.answer_schema.clone(),
        resume: None,
        timeout: limit,
        transcript_dir: transcripts.path().to_path_buf(),
        allow_full_locally: once.allow_full_locally,
        parent_env: None,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(watch) = watch {
        watch.started_agent(cancel.clone());
    }
    let clock = watch.map(crate::watch::Watch::progress_clock);
    let done = AtomicBool::new(false);
    let (sender, events) = mpsc::channel();
    let result = std::thread::scope(|scope| {
        let (done, cancel, clock) = (&done, &cancel, &clock);
        scope.spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if proc::stopping() {
                    cancel.store(true, Ordering::SeqCst);
                }
                match events.recv_timeout(Duration::from_millis(20)) {
                    Ok(_) => {
                        if let Some(clock) = clock {
                            clock.store(jiff::Timestamp::now().as_millisecond(), Ordering::SeqCst);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                }
            }
        });
        let result = eevee::once::run_once(
            &spec,
            &once.prompt,
            cancel,
            clock.is_some().then_some(&sender),
        );
        done.store(true, Ordering::SeqCst);
        result
    });
    let (ended, answer, transcript) = match result {
        Ok(outcome) => (
            Ended::Exited(status(outcome.exit_code, outcome.signal)),
            outcome.answer,
            Some(outcome.transcript),
        ),
        Err(e) => {
            let ended = match e.kind {
                Kind::Timeout => Ended::TimedOut,
                Kind::Cancelled if proc::stopping() => Ended::Stopped,
                // The watchdog stopped it to start it again (Watch::started_agent), as a TERM did.
                Kind::Cancelled => Ended::Exited(128 + libc::SIGTERM),
                // It ran and exited, with no result or an answer that doesn't fit its schema, which
                // the job's finish reads from its transcript as it did before eevee checked it.
                _ if e.exit_code.is_some() || e.signal.is_some() => {
                    Ended::Exited(status(e.exit_code, e.signal))
                }
                Kind::CliMissing => {
                    eprintln!("whooper: could not start {name}: {}", e.message);
                    Ended::Exited(127)
                }
                _ => {
                    eprintln!("whooper: could not run {name}: {e}");
                    Ended::Exited(1)
                }
            };
            (ended, String::new(), e.transcript.map(|t| *t))
        }
    };
    if let Some(transcript) = transcript {
        keep(&transcript, &once);
    }
    Ok(Ran { ended, answer })
}

/// The exit code of a CLI that exited with code, or 128 plus the signal that ended it.
fn status(code: Option<i32>, signal: Option<i32>) -> i32 {
    code.unwrap_or_else(|| 128 + signal.unwrap_or(0))
}

/// Moves the run's transcript files where once says.
fn keep(transcript: &Transcript, once: &Once) {
    move_to(&transcript.raw, once.raw.as_deref());
    match &once.stderr {
        Some(to) => move_to(&transcript.stderr, Some(to)),
        None => {
            if let Ok(text) = fs::read(&transcript.stderr) {
                let _ = std::io::stderr().write_all(&text);
            }
        }
    }
    if let Some(export) = &transcript.export {
        move_to(export, once.export.as_deref());
    }
}

/// Moves from to to, replacing what was there, as the CLI's own file would have.
fn move_to(from: &Path, to: Option<&Path>) {
    let Some(to) = to else {
        return;
    };
    let _ = fs::remove_file(to);
    if fs::rename(from, to).is_err() {
        let _ = fs::copy(from, to);
    }
}

/// A judgment's answer, Codex's or Devin's, saved to its answer file once the run exited 0 with one.
pub(super) fn judged(job: &Job, status: i32, answer: &str) -> Result<Ended> {
    let Job::Judge { answer: file, .. } = *job else {
        unreachable!("only a judgment answers this way");
    };
    if status != 0 {
        return Ok(Ended::Exited(status));
    }
    let ok = !answer.trim().is_empty();
    if ok {
        fs::write(file, answer)?;
    }
    Ok(answered(status, ok))
}
