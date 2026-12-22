//! A review eevee's run_once can't run, or can't show as it goes: one at [agents.<agent>] review_level
//! ask, which run_once refuses since nobody answers its approvals there; Devin's at auto, whose smart
//! mode under `devin -p` rejects the first call it won't run on its own and so ends the review without
//! findings; Codex's at full, which run_once runs only on a provider; or Devin's at full, whose
//! `devin -p` exports its transcript only once it ends, so the review's activity (src/activity.rs)
//! would show none of its tool calls as it runs. It runs as an eevee Session: Devin's ACP server
//! (`devin acp`) or Codex's app-server, at the same level and with the same profile and options its
//! one-shot run would have: at full Devin's bypass mode, with the same deny rules and reject hook in
//! its config. At auto Devin's smart mode still runs on its own what it judges safe.
//! A fix agent's ask at [agents.<agent>] fixes_level ask or full (Devin's and Claude's default) runs
//! the same way, on Claude's session too, and its answer is the last message of its last turn.
//!
//! Each approval the agent asks for waits in Whooper's state (src/approvals.rs), which whooper status
//! shows on the review's page and in the queue, until the user answers it there and Prompting Time
//! confirms the answer. The session keeps each request in memory and sends an answer through
//! Turn::respond only when it names one of that request's options and the fingerprint of that request
//! with it, so an answer the agent planted, or one confirmed for a request rewritten since the session
//! wrote it, approves nothing. An answer with the user's guidance rejects the call once and then gives
//! the agent the guidance as its next message: Turn::steer, which ends the turn and sends it as the
//! next, or, when the turn ended before the steer, a turn of its own once it has. Once the turn is
//! interrupted, by a stop, the watchdog, or the time limit, no answer is read, and eevee cancels what
//! still waits. A question is cancelled: a review's prompt asks
//! none. The time limit keeps running while an approval waits and across the turns guidance starts:
//! eevee ends a turn at the spec's timeout, and the session interrupts one that runs past the review's. Waiting on the user counts as the agent's activity, so the watchdog doesn't restart it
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

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use eevee::error::{Error, Kind};
use eevee::events::{EndReason, Event};
use eevee::session::{Answer, Session};

use super::Start;
use super::broker::Broker;
use super::once::{Once, Ran};
use crate::fsx::Result;
use crate::proc::{self, Ended};

/// How often the session's events and the user's answers are read.
const LOOK: Duration = Duration::from_millis(50);

/// Whether eevee runs once as a session: at level ask or full, or at auto on Devin, whose smart mode
/// asks about what it won't run on its own. Claude's and Codex's auto ask nothing, so they keep
/// run_once.
pub(super) fn needed(once: &Once) -> bool {
    use eevee::spec::Level;
    let devin = matches!(once.agent, eevee::spec::Agent::Devin { .. });
    match once.profile.level {
        Level::Ask | Level::Full => true,
        Level::Auto => devin,
        _ => false,
    }
}

/// Runs the job once says in a session within limit, with approvals where its approvals wait,
/// telling watch it started and when it shows activity, and returns how it ended with its answer, the
/// last message of its last turn. A signal that stops this command, or the watchdog, interrupts it.
pub(super) fn run(
    s: &Start,
    name: &str,
    mut once: Once,
    approvals: &crate::approvals::Place,
    limit: Duration,
    broker: Option<&Broker>,
    watch: Option<&crate::watch::Watch>,
) -> Result<Ran> {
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
            return Ok(Ran {
                ended: ended_by(name, &e, &cancel),
                answer: String::new(),
            });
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
    let deadline = Instant::now() + limit;
    let mut ran = Ran {
        ended: Ended::Exited(1),
        answer: String::new(),
    };
    let mut prompt = Some(once.prompt.clone());
    // The job's turn, then a turn for guidance that came after a turn ended.
    while let Some(text) = prompt.take() {
        let (ended, answer, guidance) =
            turn(&session, &text, approvals, &cancel, &active, name, deadline);
        ran.ended = ended;
        if !answer.is_empty() {
            ran.answer = answer;
        }
        if matches!(ran.ended, Ended::Exited(0)) {
            prompt = guidance;
        }
    }
    let _ = session.stop();
    super::once::settle(Some(&transcript), &once);
    eprintln!(
        "{}: the {name} session ran {} minutes",
        approvals.command,
        started.elapsed().as_secs() / 60
    );
    Ok(ran)
}

/// Runs a turn of the session with prompt, and those steered after it, answering its approvals from
/// the approvals folder until deadline, and says how it ended, with its last message and the
/// guidance the user gave once it could no longer be steered in, which the next turn sends.
fn turn(
    session: &Session,
    prompt: &str,
    place: &crate::approvals::Place,
    cancel: &AtomicBool,
    active: &dyn Fn(),
    name: &str,
    deadline: Instant,
) -> (Ended, String, Option<String>) {
    let turn = match session.turn(prompt) {
        Ok(turn) => turn,
        Err(e) => return (ended_by(name, &e, cancel), String::new(), None),
    };
    // Guidance the user gave after the turn ended, for a turn of its own.
    let mut later: Option<String> = None;
    let mut timed_out = false;
    let (approvals, command) = (place.folder.as_path(), place.command);
    let mut answer = String::new();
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
                        eprintln!("{command}: the agent waits on your approval: {title}");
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
                                    "{command}: could not save the approval, so it is cancelled: {}",
                                    e.message
                                );
                                let _ = turn.respond(&request_id, Answer::Cancel);
                            }
                        }
                    }
                    // Neither a review's prompt nor a fix agent's asks the user anything.
                    Event::QuestionAsked { request_id, .. } => {
                        let _ = turn.respond(&request_id, Answer::Cancel);
                    }
                    Event::Message { text, .. } => answer = text,
                    // A turn's end, a steered one's too, cancelled what still waited.
                    Event::TurnEnded { error, .. } => {
                        gave_up = error.is_some_and(|e| e.contains(super::devin::GAVE_UP));
                        for (id, _, _) in waiting.drain(..) {
                            crate::approvals::done(approvals, &id);
                        }
                    }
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
                let Some(answer) = crate::approvals::take_answer(approvals, id) else {
                    return true;
                };
                // Only an answer to the request the session holds, with one of its options and the
                // guidance the user confirmed.
                if !crate::approvals::answers(request, &answer) {
                    eprintln!(
                        "{command}: ignored an answer to approval {id} that is not the request it asked; it waits for yours"
                    );
                    if let Err(e) = crate::approvals::ask(approvals, request) {
                        eprintln!("{command}: could not write approval {id} back: {}", e.message);
                    }
                    return true;
                }
                let option = &answer.option;
                let responded = turn.respond(request_id, Answer::Option(option.clone()));
                match &responded {
                    Ok(()) => eprintln!("{command}: you answered approval {id}: {option}"),
                    Err(e) => eprintln!("{command}: approval {id} took no answer: {e}"),
                }
                if let Some(guidance) = answer.guidance.as_deref().filter(|_| responded.is_ok()) {
                    let text = guided(request["title"].as_str().unwrap_or_default(), guidance);
                    match turn.steer(&text) {
                        Ok(()) => eprintln!("{command}: the agent gets your guidance next"),
                        // The turn ended first: the guidance goes as a turn of its own.
                        Err(_) => {
                            later = Some(match later.take() {
                                Some(held) => format!("{held}\n\n{text}"),
                                None => text,
                            })
                        }
                    }
                }
                crate::approvals::done(approvals, id);
                false
            });
        }
        if !interrupted && Instant::now() >= deadline {
            interrupted = true;
            timed_out = true;
            let _ = turn.interrupt();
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
    let ended = match turn.wait() {
        _ if timed_out && !proc::stopping() => Ended::TimedOut,
        Ok(EndReason::Completed) => Ended::Exited(0),
        Ok(EndReason::Interrupted) if proc::stopping() => Ended::Stopped,
        // The watchdog stopped it to start it again (Watch::started_agent), as a TERM did.
        Ok(EndReason::Interrupted) if cancel.load(Ordering::SeqCst) => {
            Ended::Exited(128 + libc::SIGTERM)
        }
        // The review waits for the network and starts the agent again, as for `devin -p`.
        Ok(EndReason::Failed) if gave_up => {
            eprintln!("{command}: the {name} session gave up reaching the model");
            Ended::Exited(super::DROPPED)
        }
        Ok(reason) => {
            eprintln!("{command}: the {name} session's turn ended {reason:?}");
            Ended::Exited(1)
        }
        Err(e) => ended_by(name, &e, cancel),
    };
    (ended, answer, later)
}

/// The message that gives the agent the user's guidance about the call titled title, which the user
/// rejected.
fn guided(title: &str, guidance: &str) -> String {
    format!(
        "The user rejected the call you just tried ({title}). Their guidance about the call you just tried: {guidance}"
    )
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
