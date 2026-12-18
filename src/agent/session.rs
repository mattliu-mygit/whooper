//! A review eevee's run_once can't run: one at [agents.<agent>] review_level ask, which run_once
//! refuses since nobody answers its approvals there, or Codex's at full, which run_once runs only on a
//! provider. It runs as an eevee Session with one turn: Devin's ACP server (`devin acp`) or Codex's
//! app-server, at the same level and with the same profile and options its one-shot run would have.
//!
//! Each approval the agent asks for waits in Whooper's state (src/approvals.rs), which whooper status
//! shows on the review's page and in the queue, until the user answers it there and Prompting Time
//! confirms the answer. The session keeps each request in memory and sends an answer through
//! Turn::respond only when it names one of that request's options and the fingerprint of that request
//! with it, so an answer the agent planted, or one confirmed for a request rewritten since the session
//! wrote it, approves nothing. Once the turn is interrupted, by a stop or the watchdog, no answer is
//! read, and eevee cancels what still waits. A question is cancelled: a review's prompt asks
//! none. The time limit keeps running while an approval waits, since eevee ends the turn at the spec's
//! timeout. Waiting on the user counts as the agent's activity, so the watchdog doesn't restart it
//! as stalled. A review of several sessions also has a watchdog of its own, which sees only its
//! files, so it may say the review stalled while a session waits on the user; the queue still says
//! it waits on an approval (watch::words).
//!
//! A turn that Devin's ACP server ends because it gave up reaching the model ("Connection error, send
//! a message to continue retrying") ends as DROPPED, as `devin -p`'s does, so the review waits for the
//! network and starts the agent again.
//!
//! The session's stream (ACP's or the app-server's JSON-RPC lines) becomes the run's
//! transcript.jsonl, and its error output stderr.log, linked live as once.rs links a one-shot run's.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use eevee::error::{Error, Kind};
use eevee::events::{EndReason, Event};
use eevee::session::{Answer, Session};

use super::Start;
use super::broker::Broker;
use super::once::Once;
use crate::fsx::Result;
use crate::proc::{self, Ended};

/// How often the session's events and the user's answers are read.
const LOOK: Duration = Duration::from_millis(50);

/// Whether eevee runs once only as a session: at level ask, or at full on any CLI but Devin.
pub(super) fn needed(once: &Once) -> bool {
    use eevee::spec::Level;
    match once.profile.level {
        Level::Ask => true,
        Level::Full => !matches!(once.agent, eevee::spec::Agent::Devin { .. }),
        _ => false,
    }
}

/// Runs the review once says in a session within limit, with run its run folder and approvals where
/// its approvals wait, telling watch it started and when it shows activity. A signal that
/// stops this command, or the watchdog, interrupts it.
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    s: &Start,
    name: &str,
    mut once: Once,
    run: &Path,
    approvals: &crate::approvals::Place,
    limit: Duration,
    broker: Option<&Broker>,
    watch: Option<&crate::watch::Watch>,
) -> Result<Ended> {
    once.raw = Some(run.join("transcript.jsonl"));
    once.export = None;
    let transcripts = tempfile::tempdir()?;
    let spec = super::once::spec(s, &once, limit, broker, transcripts.path());
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(watch) = watch {
        watch.started_agent(cancel.clone());
    }
    let clock = watch.map(crate::watch::Watch::progress_clock);
    let active = || {
        if let Some(clock) = &clock {
            clock.store(jiff::Timestamp::now().as_millisecond(), Ordering::SeqCst);
        }
    };
    let session = match Session::start(&spec) {
        Ok(session) => session,
        Err(e) => {
            let transcript = e.transcript.as_deref().cloned();
            super::once::settle(transcript.as_ref(), &once);
            return Ok(ended_by(name, &e, &cancel));
        }
    };
    let transcript = session.transcript().clone();
    for (from, to) in [
        (&transcript.raw, &once.raw),
        (&transcript.stderr, &once.stderr),
    ] {
        if let Some(to) = to {
            let _ = std::fs::remove_file(to);
            let _ = std::os::unix::fs::symlink(from, to);
        }
    }
    let started = Instant::now();
    let ended = turn(&session, &once.prompt, approvals, &cancel, &active, name);
    let _ = session.stop();
    super::once::settle(Some(&transcript), &once);
    eprintln!(
        "whooper-review: the {name} session ran {} minutes",
        started.elapsed().as_secs() / 60
    );
    Ok(ended)
}

/// Runs the session's one turn with prompt, answering its approvals from the approvals folder, and
/// says how it ended.
fn turn(
    session: &Session,
    prompt: &str,
    place: &crate::approvals::Place,
    cancel: &AtomicBool,
    active: &dyn Fn(),
    name: &str,
) -> Ended {
    let turn = match session.turn(prompt) {
        Ok(turn) => turn,
        Err(e) => return ended_by(name, &e, cancel),
    };
    let approvals = place.folder.as_path();
    // The approvals that wait: Whooper's id, eevee's request id, and the request the session showed.
    let mut waiting: Vec<(String, String, serde_json::Value)> = Vec::new();
    let mut interrupted = false;
    // Whether Devin's ACP server gave up reaching the model, as it does after about 9 minutes offline.
    let mut gave_up = false;
    loop {
        match turn.events().recv_timeout(LOOK) {
            Ok(event) => {
                active();
                match event {
                    Event::ApprovalRequested {
                        request_id,
                        title,
                        detail,
                        options,
                        ..
                    } => {
                        eprintln!("whooper-review: the agent waits on your approval: {title}");
                        let asked = crate::approvals::new_id().and_then(|id| {
                            let request = crate::approvals::request(
                                place,
                                &id,
                                &title,
                                detail.as_deref(),
                                &options,
                            );
                            crate::approvals::ask(approvals, &request)?;
                            Ok((id, request))
                        });
                        match asked {
                            Ok((id, request)) => waiting.push((id, request_id, request)),
                            Err(e) => {
                                eprintln!(
                                    "whooper-review: could not save the approval, so it is cancelled: {}",
                                    e.message
                                );
                                let _ = turn.respond(&request_id, Answer::Cancel);
                            }
                        }
                    }
                    // A review's prompt asks the user nothing.
                    Event::QuestionAsked { request_id, .. } => {
                        let _ = turn.respond(&request_id, Answer::Cancel);
                    }
                    Event::TurnEnded {
                        error: Some(error), ..
                    } => gave_up = error.contains(super::devin::GAVE_UP),
                    _ => {}
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if !waiting.is_empty() {
            // Waiting on the user is no stall.
            active();
        }
        if !interrupted {
            waiting.retain(|(id, request_id, request)| {
                let Some((option, fingerprint)) = crate::approvals::take_answer(approvals, id)
                else {
                    return true;
                };
                // Only an answer to the request the session holds, with one of its options.
                let ours = crate::approvals::shown(request, &option)
                    .is_some_and(|(_, shown)| shown == fingerprint);
                if !ours {
                    eprintln!(
                        "whooper-review: ignored an answer to approval {id} that is not the request it asked; it waits for yours"
                    );
                    if let Err(e) = crate::approvals::ask(approvals, request) {
                        eprintln!("whooper-review: could not write approval {id} back: {}", e.message);
                    }
                    return true;
                }
                match turn.respond(request_id, Answer::Option(option.clone())) {
                    Ok(()) => eprintln!("whooper-review: you answered approval {id}: {option}"),
                    Err(e) => eprintln!("whooper-review: approval {id} took no answer: {e}"),
                }
                crate::approvals::done(approvals, id);
                false
            });
        }
        if !interrupted && (proc::stopping() || cancel.load(Ordering::SeqCst)) {
            interrupted = true;
            let _ = turn.interrupt();
        }
    }
    // The turn ended, which cancelled what still waited.
    for (id, _, _) in &waiting {
        crate::approvals::done(approvals, id);
    }
    match turn.wait() {
        Ok(EndReason::Completed) => Ended::Exited(0),
        Ok(EndReason::Interrupted) if proc::stopping() => Ended::Stopped,
        // The watchdog stopped it to start it again (Watch::started_agent), as a TERM did.
        Ok(EndReason::Interrupted) if cancel.load(Ordering::SeqCst) => {
            Ended::Exited(128 + libc::SIGTERM)
        }
        // The review waits for the network and starts the agent again, as for `devin -p`.
        Ok(EndReason::Failed) if gave_up => {
            eprintln!("whooper-review: the {name} session gave up reaching the model");
            Ended::Exited(super::DROPPED)
        }
        Ok(reason) => {
            eprintln!("whooper-review: the {name} session's turn ended {reason:?}");
            Ended::Exited(1)
        }
        Err(e) => ended_by(name, &e, cancel),
    }
}

/// How a session that failed with e ended, said on the error output as once.rs says a run's.
fn ended_by(name: &str, e: &Error, cancel: &AtomicBool) -> Ended {
    match e.kind {
        Kind::Timeout => Ended::TimedOut,
        _ if proc::stopping() => Ended::Stopped,
        Kind::Cancelled if cancel.load(Ordering::SeqCst) => Ended::Exited(128 + libc::SIGTERM),
        Kind::CliMissing => {
            eprintln!("whooper: could not start {name}: {}", e.message);
            Ended::Exited(127)
        }
        _ => {
            eprintln!("whooper: could not run {name}: {e}");
            Ended::Exited(1)
        }
    }
}
