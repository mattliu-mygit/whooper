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
//! Each approval the agent asks for waits in Whooper's state, <state>/approvals/<run-id>/, as
//! eevee_chat::approvals keeps a job's (src/answer.rs), which whooper status shows on the review's
//! page and in the queue, until the user answers it there and Prompting Time confirms the answer. The
//! session's Job keeps each request in memory and sends an answer through Turn::respond only when its
//! fingerprint is that of the text made from that request with the answer, guidance included, so an
//! answer the agent planted, or one confirmed for a request rewritten since the session wrote it,
//! approves nothing. An approval offers no option that would allow such calls from then on. An answer
//! with the user's guidance rejects the call once and then gives the agent the guidance as its next
//! message, in the user's words: Turn::steer, which ends the turn and sends it as the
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
//!
//! A Devin review on a provider runs this way too, in the review's sandbox (agent::live_on_provider),
//! so its tool calls show while it runs: eevee's session there streams the agent's output back a line
//! at a time through its redactor, in bypass mode, with only the config's review_deny rules, as
//! `devin -p` ran there. Its spec is run_once's (once::provider_spec), and Session::finish brings back
//! the review's files (env_place's OUTPUTS) through the same redaction, and the bridges that broke,
//! which once::brought_back takes as run_once's Outcome. Its setup there counts as the agent's
//! activity, as a run_once's whole run does. eevee gives /workspace to its agent's user (uid 10001)
//! for the session; root takes it back once the session ends (env_place::GIVE_BACK), so the steps
//! after the agent, which root readies there, run as they did when the agent ran as root, and the
//! steps' copies go back to each step's own user as the session starts, before its prompt, for the
//! connections and test-gaps steps, which run beside the agent, and the run directory, in Whooper's
//! mount, which eevee leaves root's, goes to the agent's user then, so it can write its findings
//! there. A session that can't start there, as when Devin's
//! ACP server offers no bypass mode, leaves the review to run once, saying so. Claude's and Codex's
//! reviews there run this way too, at their review_level (Claude's session, Codex's app-server):
//! Claude's writes findings.json, as the others do, since a session has no structured output
//! (claude::as_session), and what either asks to run there is declined, nobody answering (turn).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use eevee::error::{Error, Kind};
use eevee::events::{EndReason, Event};
use eevee::session::{Answer, Session, Turn};
use eevee_chat::approvals::{Answered, Job};
use eevee_chat::format::Item;

use super::Start;
use super::broker::Broker;
use super::once::{Once, Ran};
use crate::fsx::Result;
use crate::proc::{self, Ended};
use crate::review::env_place::Step;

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
/// On a provider, in the review's sandbox of place (a review's step), its files come back as it
/// ends; None when the session couldn't start there for a reason of the
/// environment's or the CLI's mode, not a stop, a restart, the time limit, or an exit eevee gives the
/// agent's status for, for the review to run once instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    s: &Start,
    name: &str,
    mut once: Once,
    approvals: &crate::answer::Place,
    limit: Duration,
    broker: Option<&Broker>,
    watch: Option<&crate::watch::Watch>,
    place: Option<&Step>,
    review: Option<(&Path, Option<&Path>)>,
) -> Result<Option<Ran>> {
    once.export = None;
    let transcripts = tempfile::tempdir()?;
    let spec = match place {
        Some(step) => {
            super::once::provider_spec(&once, limit, broker, transcripts.path(), step, &s.marker)
        }
        None => super::once::spec(s, &once, limit, broker, transcripts.path()),
    };
    // On a provider the review's deadline counts the environment's setup too, as run_once's does.
    let deadline = Instant::now() + limit;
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
    let opened = match place {
        // The setup in the provider's environment shows nothing, so it counts as activity.
        Some(_) => {
            let done = AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !done.load(Ordering::SeqCst) {
                        active();
                        std::thread::sleep(LOOK);
                    }
                });
                let opened = Session::start(&spec);
                done.store(true, Ordering::SeqCst);
                opened
            })
        }
        None => Session::start(&spec),
    };
    let session = match opened {
        Ok(session) => session,
        Err(e) => {
            let transcript = e.transcript.as_deref().cloned();
            super::once::settle(transcript.as_ref(), &once);
            // A session the provider's environment or the CLI's mode can't start there leaves the
            // review to run_once, as before sessions; a stop, a restart, or the time limit doesn't.
            let ended = matches!(e.kind, Kind::Timeout | Kind::Cancelled)
                || e.exit_code.is_some()
                || e.signal.is_some()
                || proc::stopping()
                || cancel.load(Ordering::SeqCst);
            if let Some(step) = place {
                step.give_back(true);
            }
            // An environment without the agent's CLI would fail run_once too (env_place::cli_check).
            if let Some(why) = place.and_then(|step| step.missing_cli(&e)) {
                return Err(crate::fsx::Exit::new(1, why));
            }
            if let Some(step) = place.filter(|_| !ended) {
                eprintln!(
                    "{}: the {name} agent's session didn't start in the {}'s environment, so it runs once, showing its tool calls only as it ends: {e}",
                    step.command(),
                    step.what()
                );
                return Ok(None);
            }
            return Ok(Some(Ran {
                ended: ended_by(name, &e, &cancel),
                answer: String::new(),
            }));
        }
    };
    // eevee gave the agent's user the snapshot's folder; each step's copies there go back to that
    // step's user, whose step may run beside the agent (env_place::GIVE_BACK).
    if let Some(step) = place {
        step.give_back(false);
    }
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
    // Findings written elsewhere count only from here on (recover::stray).
    let since = std::time::SystemTime::now();
    let mut ran = Ran {
        ended: Ended::Exited(1),
        answer: String::new(),
    };
    let mut prompt = Some(once.prompt.clone());
    let mut asked = Approvals::new(approvals);
    // The job's turn, then a turn for guidance that came after a turn ended.
    while let Some(text) = prompt.take() {
        let (ended, answer, guidance) = turn(
            &session,
            &text,
            &mut asked,
            place.is_some(),
            &cancel,
            &active,
            name,
            deadline,
        );
        ran.ended = ended;
        if !answer.is_empty() {
            ran.answer = answer;
        }
        if matches!(ran.ended, Ended::Exited(0)) {
            prompt = guidance;
        }
    }
    // A review's agent that finished without findings where Whooper reads them (recover.rs).
    let mut from_message = None;
    if let Some((run, head)) = review
        && ran.ended == Ended::Exited(0)
    {
        from_message = recover(
            &session, run, head, since, place, &mut ran, &mut asked, &cancel, &active, name,
            deadline,
        );
    }
    approvals.forget_shown(&asked.asked);
    drop(asked);
    approvals.tidy();
    // On a provider, finish brings back the step's files, through the redaction, as run_once's end.
    let finished = match place {
        Some(_) => match session.finish() {
            Ok(finished) => Some(finished),
            Err(e) => {
                eprintln!("whooper: could not run {name}: {e}");
                if ran.ended == Ended::Exited(0) {
                    ran.ended = Ended::Exited(1);
                }
                None
            }
        },
        None => {
            let _ = session.stop();
            None
        }
    };
    super::once::settle(Some(&transcript), &once);
    eprintln!(
        "{}: the {name} session ran {} minutes",
        approvals.command,
        started.elapsed().as_secs() / 60
    );
    if let Some(step) = place {
        step.give_back(true);
        let finished = finished.unwrap_or_default();
        super::once::brought_back(step, &once, &finished.outputs, &finished.bridges_failed)?;
    }
    if let (Some((run, _)), Some(findings)) = (review, from_message)
        && !super::recover::present(run)
    {
        super::recover::take(run, &findings)?;
    }
    Ok(Some(ran))
}

/// Finds the findings of a review's agent that ended its turn, as ran says, without findings.json
/// in its run directory: run on this Mac, or the agent's in place's sandbox. It takes them from its
/// last message, which it returns to write once the session's files came back, or from where else
/// it wrote them since since, so never a file the PR committed (recover::stray,
/// Step::gather_findings); without either it asks the agent once,
/// in the same session, to write them, and looks again. Findings.json that doesn't fit the schema,
/// wherever it came from, it asks the agent once, in the same session, to fix, naming every place
/// it breaks it (recover::fix_up), and leaves one that still doesn't to fail the review. Each says
/// so in the review's log.
#[allow(clippy::too_many_arguments)]
fn recover(
    session: &Session,
    run: &Path,
    head: Option<&Path>,
    since: std::time::SystemTime,
    place: Option<&Step>,
    ran: &mut Ran,
    approvals: &mut Approvals,
    cancel: &AtomicBool,
    active: &dyn Fn(),
    name: &str,
    deadline: Instant,
) -> Option<serde_json::Value> {
    use super::recover;
    let command = approvals.place.command;
    // Unknown on a provider that couldn't say counts as there, so the agent isn't asked for nothing.
    let there = || match place {
        Some(step) => step.findings_there().unwrap_or(true),
        None => recover::present(run),
    };
    let elsewhere = || match place {
        Some(step) => step.gather_findings(),
        None => recover::stray(run, head, since).and_then(|(at, findings)| {
            recover::take(run, &findings)
                .ok()
                .map(|()| at.display().to_string())
        }),
    };
    let from_message = |answer: &str| {
        let findings = recover::from_message(answer)?;
        if place.is_none() {
            recover::take(run, &findings).ok()?;
        }
        Some(findings)
    };
    // What the agent's last turn was asked: to write its findings, or to fix them.
    let (mut asked, mut fix_asked, mut last) = (false, false, None);
    loop {
        let mut written = there();
        if written {
            if last == Some(Asked::Write) {
                eprintln!("{command}: the {name} agent wrote its findings once asked");
            }
        } else if let Some(findings) = from_message(&ran.answer) {
            eprintln!(
                "{command}: the {name} agent wrote no findings.json in its run directory, so its findings are the JSON of its last message"
            );
            return place.map(|_| findings);
        } else if let Some(at) = elsewhere() {
            eprintln!(
                "{command}: the {name} agent wrote its findings in {at} rather than its run directory, so Whooper took them from there"
            );
            written = true;
        }
        let at = match place {
            Some(_) => crate::review::env_place::RUN_AT.to_string(),
            None => run.display().to_string(),
        };
        let prompt = if written {
            // Findings Whooper can't read or check stay for the review's own check, as before.
            let text = match place {
                Some(step) => step.read_findings(),
                None => std::fs::read_to_string(run.join("findings.json")).ok(),
            };
            let problems = text
                .as_deref()
                .and_then(recover::problems)
                .unwrap_or_default();
            // On a provider the log names only where, as the file didn't come through eevee's
            // redaction; the agent, whose file it is, gets the whole of each.
            let said = match place {
                Some(_) => recover::places(&problems),
                None => problems.clone(),
            }
            .join("; ");
            if problems.is_empty() {
                if last == Some(Asked::Fix) {
                    eprintln!("{command}: the {name} agent fixed its findings once asked");
                }
                return None;
            }
            if fix_asked {
                eprintln!(
                    "{command}: the {name} agent's findings.json still doesn't fit the schema once asked to fix it: {said}"
                );
                return None;
            }
            fix_asked = true;
            last = Some(Asked::Fix);
            eprintln!(
                "{command}: the {name} agent's findings.json doesn't fit the schema, so Whooper asks it once to fix it: {said}"
            );
            recover::fix_up(&at, &problems)
        } else {
            if asked {
                eprintln!("{command}: the {name} agent wrote no findings even once asked");
                return None;
            }
            asked = true;
            last = Some(Asked::Write);
            eprintln!(
                "{command}: the {name} agent ended without findings in {at}, so Whooper asks it once to write them"
            );
            recover::follow_up(&at)
        };
        let (ended, answer, _) = turn(
            session,
            &prompt,
            approvals,
            place.is_some(),
            cancel,
            active,
            name,
            deadline,
        );
        ran.ended = ended;
        if !answer.is_empty() {
            ran.answer = answer;
        }
        if ran.ended != Ended::Exited(0) {
            return None;
        }
    }
}

/// What recover last asked a review's agent for.
#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Write,
    Fix,
}

/// The approvals of one session, held as its agent asked them (eevee_chat::approvals::Job), whose
/// folder in Whooper's state is made as the agent first asks, so a session asked nothing leaves none.
struct Approvals<'a> {
    place: &'a crate::answer::Place,
    job: Option<Job>,
    /// How many requests the agent waits on.
    held: usize,
    /// The id of each request the agent asked, whose saved confirmation the session's end forgets.
    asked: Vec<String>,
}

impl<'a> Approvals<'a> {
    fn new(place: &'a crate::answer::Place) -> Approvals<'a> {
        Approvals {
            place,
            job: None,
            held: 0,
            asked: Vec::new(),
        }
    }

    /// Shows the user the approval event asks for, holding it as asked; one that can't be saved is
    /// cancelled, which denies it.
    fn ask(&mut self, turn: &Turn, event: &Event, request_id: &str) {
        let command = self.place.command;
        if self.job.is_none() {
            match self.place.job() {
                Ok(job) => self.job = Some(job),
                Err(e) => {
                    eprintln!(
                        "{command}: could not save the approval, so it is cancelled: {}",
                        e.message
                    );
                    let _ = turn.respond(request_id, Answer::Cancel);
                    return;
                }
            }
        }
        let job = self.job.as_mut().expect("a job");
        match job.ask(turn, event) {
            Ok(Some(item)) => {
                self.held += 1;
                self.asked.push(item.id().to_string());
            }
            Ok(None) => {}
            // The job denied it already.
            Err(e) => eprintln!(
                "{command}: could not save the approval, so it is cancelled: {}",
                e.message
            ),
        }
    }

    /// Sends the agent each answer the user confirmed for a request it holds, and returns the
    /// guidance of those answered with some, each the message that gives it to the agent.
    fn answer(&mut self, turn: &Turn) -> Vec<String> {
        let command = self.place.command;
        let Some(job) = self.job.as_mut().filter(|_| self.held > 0) else {
            return Vec::new();
        };
        let answered = match job.answer(turn) {
            Ok(answered) => answered,
            Err(e) => {
                eprintln!(
                    "{command}: could not read the answers to approvals: {}",
                    e.message
                );
                return Vec::new();
            }
        };
        let mut guidance = Vec::new();
        for outcome in answered {
            match outcome {
                Answered::Sent {
                    item,
                    guidance: guided,
                } => {
                    self.held -= 1;
                    let option = match &item {
                        Item::Approval { answer, .. } => answer.clone().unwrap_or_default(),
                        _ => String::new(),
                    };
                    eprintln!("{command}: you answered approval {}: {option}", item.id());
                    guidance.extend(guided);
                }
                Answered::NotTaken { item, why } => {
                    self.held -= 1;
                    eprintln!("{command}: approval {} took no answer: {why}", item.id());
                }
                // Only an answer to the request the session holds, with one of its options and the
                // guidance the user confirmed.
                Answered::NotConfirmed { request } | Answered::NotAsked { request } => eprintln!(
                    "{command}: ignored an answer to approval {request} that is not the request it asked; it waits for yours"
                ),
            }
        }
        guidance
    }

    /// The turn ended, which denied every request still waiting.
    fn end_turn(&mut self) {
        if let Some(job) = &mut self.job {
            job.end_turn();
        }
        self.held = 0;
    }
}

/// Runs a turn of the session with prompt, and those steered after it, answering its approvals from
/// the approvals folder until deadline, and says how it ended, with its last message and the
/// guidance the user gave once it could no longer be steered in, which the next turn sends. On a
/// provider (remote), where reviews run at auto or full, nobody answers: what Claude's auto mode or
/// Codex's sandbox asks about is declined at once, as their run_once there refuses it.
#[allow(clippy::too_many_arguments)]
fn turn(
    session: &Session,
    prompt: &str,
    approvals: &mut Approvals,
    remote: bool,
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
    let command = approvals.place.command;
    let mut answer = String::new();
    let mut interrupted = false;
    // Whether Devin's ACP server gave up reaching the model, as it does after about 9 minutes offline.
    let mut gave_up = false;
    loop {
        match turn.events().recv_timeout(LOOK) {
            Ok(event) => {
                active();
                match &event {
                    Event::ApprovalRequested {
                        request_id, title, ..
                    } if remote => {
                        eprintln!(
                            "{command}: the agent asked to run what its mode doesn't on its own, which nobody answers on a provider, so it is declined: {title}"
                        );
                        let _ = turn.respond(request_id, Answer::Cancel);
                    }
                    Event::ApprovalRequested {
                        request_id, title, ..
                    } => {
                        eprintln!("{command}: the agent waits on your approval: {title}");
                        approvals.ask(&turn, &event, request_id);
                    }
                    // Neither a review's prompt nor a fix agent's asks the user anything.
                    Event::QuestionAsked { request_id, .. } => {
                        let _ = turn.respond(request_id, Answer::Cancel);
                    }
                    Event::Message { text, .. } => answer = text.clone(),
                    // A turn's end, a steered one's too, cancelled what still waited.
                    Event::TurnEnded { error, .. } => {
                        gave_up = error
                            .as_deref()
                            .is_some_and(|e| e.contains(super::devin::GAVE_UP));
                        approvals.end_turn();
                    }
                    _ => {}
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if approvals.held > 0 {
            // Waiting on the user is no stall.
            active();
        }
        if !interrupted {
            for text in approvals.answer(&turn) {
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
    approvals.end_turn();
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
