//! The jobs eevee runs (`eevee::once::run_once`): a review, a judgment on the poll model, and an ask
//! (a Devin ask only when its ACP server does not start), which each adapter says as eevee takes a
//! run (Once): the CLI with its model and options, what the run may do (a level, whose settings
//! load, its folders, network, web, effort, and whether its session is kept), where it starts, the
//! JSON Schema its answer fits, the session it resumes, and its prompt, which eevee gives the CLI on
//! stdin, or in a file for Devin. While an ask runs, whooper ask reads its transcript as it grows,
//! through the link below, for the answer so far and the steps (src/ask.rs).
//!
//! eevee runs the CLI in a process group of its own with a minimal environment: the platform's
//! essentials, the CLI's login, and what Whooper adds. Whooper adds this process's whole
//! environment, as every agent got before eevee, with the caller's variables, the job's tools on
//! PATH, and the agents' GitHub access laid over it (github::additions), which also takes out every
//! variable that hands gh or git a credential. A run in an isolated home (a Codex poll) gets all of
//! it but the variables that say where the CLI keeps its files (eevee's ISOLATED_HOME_ENV), which
//! eevee refuses there. eevee writes the CLI's output to a temporary folder of the run's own. While
//! the run goes, the files Whooper's records keep link to eevee's, so a watch of their folder sees
//! them grow as the CLI's own files did before eevee; once it ends, eevee's files take their place.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use eevee::error::{Kind, Stage};
use eevee::once::Transcript;
use eevee::spec::{
    Additions, Effort, ISOLATED_HOME_ENV, Level, Login, Placement, Profile, ProviderPlacement,
    RunSpec, Settings,
};
use eevee_sandbox::error::ErrorKind;
use serde_json::Value;

use super::broker::Broker;
use super::{Job, Start, answered, github};
use crate::config::{ReviewLevel, Whooper};
use crate::fsx::{self, Result};
use crate::proc::{self, Ended};
use crate::review::env_place::{Step, StepKind};

/// One job's run as eevee takes it, and where its transcript files go once it ends.
#[derive(Clone)]
pub(super) struct Once {
    pub agent: eevee::spec::Agent,
    pub profile: Profile,
    /// The folder the run starts in.
    pub workdir: PathBuf,
    pub answer_schema: Option<Value>,
    /// The session an ask resumes, which its conversation's last ask ran in.
    pub resume: Option<String>,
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
        // Codex's alone, as is ultra; eevee refuses both for Claude, naming them.
        "minimal" => Effort::Minimal,
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::XHigh,
        "max" => Effort::Max,
        "ultra" => Effort::Ultra,
        other => crate::fail!(
            "whooper: [agents.{agent}] effort is {other}, but Whooper runs minimal (Codex only), low, medium, high, xhigh, max, or ultra (Codex only)"
        ),
    })
}

/// The level a review on agent runs at ([agents.<agent>] review_level), and whether eevee may run it
/// at full on this Mac, which only that setting allows.
pub(super) fn review_level(whooper: &Whooper, agent: &str) -> (Level, bool) {
    level(whooper.review_level(agent))
}

fn level(level: ReviewLevel) -> (Level, bool) {
    match level {
        ReviewLevel::Auto => (Level::Auto, false),
        ReviewLevel::Ask => (Level::Ask, false),
        ReviewLevel::Full => (Level::Full, true),
    }
}

/// The level an ask on agent runs at, and whether eevee may run it at full on this Mac: a fix agent's
/// ([agents.<agent>] fixes_level, ReviewLevel::fixes_default when left out); on a provider (place), a
/// swarm agent's its review_level, as a review's there, and any other ask's full, the environment
/// being the boundary (src/ask_place.rs); and any other ask at auto, whose approvals nobody answers.
pub(super) fn ask_level(
    whooper: &Whooper,
    agent: &str,
    fix: bool,
    place: Option<&Step>,
) -> (Level, bool) {
    level(match (fix, place.map(|step| step.kind)) {
        (true, _) => whooper.fixes_level(agent),
        (false, Some(StepKind::Swarm)) => whooper.review_level(agent),
        (false, Some(_)) => ReviewLevel::Full,
        (false, None) => ReviewLevel::Auto,
    })
}

/// Says on this command's error output, once per process and CLI, that a run on agent is at level
/// full on this Mac, where nothing asks; as the run starts rather than as the config loads, so the
/// page's frequent status reads print nothing.
fn warn_full(agent: &eevee::spec::Agent) {
    static DEVIN: std::sync::Once = std::sync::Once::new();
    static CLAUDE: std::sync::Once = std::sync::Once::new();
    static CODEX: std::sync::Once = std::sync::Once::new();
    let (once, warning) = match agent {
        eevee::spec::Agent::Devin { .. } => (
            &DEVIN,
            "whooper: warning: Devin reviews and fixes run in dangerous mode with Whooper's deny list; set review_level = \"auto\" (and fixes_level = \"auto\") under [agents.devin] to be asked instead",
        ),
        eevee::spec::Agent::Claude { .. } => (
            &CLAUDE,
            "whooper: warning: Claude Code's fix agent runs in bypassPermissions mode with Whooper's deny list; set fixes_level = \"ask\" under [agents.claude] to be asked instead",
        ),
        _ => (
            &CODEX,
            "whooper: warning: Codex runs at [agents.codex] review_level or fixes_level full, with no sandbox and no approvals, so every command the agent asks for runs; set it to \"auto\" to keep Codex in its sandbox",
        ),
    };
    once.call_once(|| eprintln!("{warning}"));
}

/// The JSON Schema in file.
pub(super) fn schema(file: &Path) -> Result<Value> {
    Ok(serde_json::from_str(&fs::read_to_string(file)?)?)
}

/// once as an agent step on a provider runs it (src/review/env_place.rs): at the level review_level
/// gives it, as on this Mac (env_place::check_level refused what can't run there), starting in the
/// head's checkout there (Step::start_in) and writing besides only in the run directory
/// (Step::folders), which Devin, whose level there is full, needs no folder for; with none of the
/// user's settings or sessions, which exist only on this Mac, but the session a step that carries
/// one resumes and keeps (Step::session); and with the tools that environment puts on its PATH
/// rather than this Mac's.
pub(super) fn on_provider(mut once: Once, s: &mut Start, step: &Step) -> Result<Once> {
    if once.profile.level == Level::Ask {
        crate::fail!(
            "{}: a {} on provider {} can't run at level ask, whose approvals nobody there answers",
            step.command(),
            step.what(),
            step.name
        )
    }
    once.profile.settings = Settings::None;
    once.profile.folders = match once.agent {
        eevee::spec::Agent::Devin { .. } => Vec::new(),
        _ => step.folders(),
    };
    // A conversation keeps its session between turns: carried across pauses, or, in its review's
    // kept sandbox, where it never pauses, held there (src/kept.rs), which only Claude, a process
    // a turn that resumes the turn before's, needs; Devin's and Codex's sessions live in one.
    once.profile.keep_session = step.carry.is_some()
        || (step.kind == crate::review::env_place::StepKind::Ask
            && matches!(once.agent, eevee::spec::Agent::Claude { .. }));
    once.allow_full_locally = false;
    // A conversation's session resumes through eevee's Session (src/ask_host.rs).
    once.resume = None;
    // A Devin ask's ACP server runs on this Mac only.
    s.acp = None;
    once.workdir = s.empty_folder()?;
    s.path = None;
    match &mut once.agent {
        eevee::spec::Agent::Devin { options, .. } => options.sessions_dir = None,
        eevee::spec::Agent::Codex { options, .. } => {
            options.disabled_mcp_servers.clear();
            options.skip_git_repo_check = true;
        }
        _ => {}
    }
    Ok(once)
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
    place: Option<&Step>,
) -> Result<Ran> {
    let transcripts = tempfile::tempdir()?;
    let raw_name = match once.agent {
        eevee::spec::Agent::Devin { .. } => "stdout.log",
        _ => "stream.jsonl",
    };
    let spec = match place {
        Some(step) => provider_spec(&once, limit, broker, transcripts.path(), step, &s.marker),
        None => spec(s, &once, limit, broker, transcripts.path()),
    };
    // On a provider the review's deadline ends the run, setup included (provider_spec).
    let deadline = std::time::Instant::now() + limit;
    let late = AtomicBool::new(false);
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(watch) = watch {
        watch.started_agent(cancel.clone());
    }
    let clock = watch.map(crate::watch::Watch::progress_clock);
    let done = AtomicBool::new(false);
    let (sender, events) = mpsc::channel();
    let result = std::thread::scope(|scope| {
        let (done, cancel, clock, once, late) = (&done, &cancel, &clock, &once, &late);
        let remote = place.is_some();
        let transcripts = transcripts.path();
        scope.spawn(move || {
            let mut linked = false;
            let mut listed = std::time::Instant::now();
            while !done.load(Ordering::SeqCst) {
                linked = linked || link_live(transcripts, raw_name, once);
                if proc::stopping() {
                    cancel.store(true, Ordering::SeqCst);
                }
                if let Some(step) = place {
                    if std::time::Instant::now() >= deadline && !late.swap(true, Ordering::SeqCst) {
                        cancel.store(true, Ordering::SeqCst);
                    }
                    // run.json records the step's environment while it lives, for whooper clean.
                    if listed.elapsed() >= Duration::from_secs(1) {
                        step.record_listed();
                        listed = std::time::Instant::now();
                    }
                }
                // The watchdog sees nothing of an agent in a provider's environment, whose output
                // comes back only once it ends, so the step counts as active while it runs; the
                // review's time limit still ends it.
                if remote && let Some(clock) = clock {
                    clock.store(jiff::Timestamp::now().as_millisecond(), Ordering::SeqCst);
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
        // Set however run_once ends, a panic included, so the scope's thread ends and the scope
        // returns.
        let _done = SetOnDrop(done);
        eevee::once::run_once(
            &spec,
            &once.prompt,
            cancel,
            (clock.is_some() || remote).then_some(&sender),
        )
    });
    let (outputs, bridges_failed) = match &result {
        Ok(outcome) if place.is_some() => (outcome.outputs.clone(), outcome.bridges_failed.clone()),
        _ => Default::default(),
    };
    // A setup that ran out of its budget on a provider ended before the agent started, which the
    // review's time limit didn't end, so the review says so rather than that it ran past that limit.
    let setup_timed_out = match (&result, &spec.placement) {
        (Err(e), Placement::Provider(placement))
            if e.kind == Kind::Timeout && e.stage == Some(Stage::Setup) =>
        {
            Some(format!(
                "{}: provider {} didn't finish setting up the {} agent's environment within its {} setup budget, so the agent didn't start: {}",
                place.map_or("whooper-review", Step::command),
                place.map_or("", |step| step.name.as_str()),
                place.map_or("review", Step::what),
                fsx::limit_text(placement.setup_timeout.as_secs_f64().round()),
                e.message
            ))
        }
        _ => None,
    };
    // An environment without the agent's CLI ends the job saying so (env_place::cli_check).
    let missing_cli = match (&result, place) {
        (Err(e), Some(step)) => step.missing_cli(e),
        _ => None,
    };
    // A provider with no room for the agent's environment, past eevee's retries, ends the review as
    // no failure (env_place::QUOTA).
    let no_room = match (&result, place) {
        (Err(e), Some(step)) if e.kind == Kind::Sandbox(ErrorKind::Quota) => Some(format!(
            "{}: provider {} has no room for the {} agent's environment: {}",
            step.command(),
            step.name,
            step.what(),
            e.message
        )),
        _ => None,
    };
    let (ended, answer, transcript) = match result {
        Ok(outcome) => (
            Ended::Exited(status(outcome.exit_code, outcome.signal)),
            outcome.answer,
            Some(outcome.transcript),
        ),
        Err(e) => {
            let ended = match e.kind {
                _ if setup_timed_out.is_some() => Ended::Exited(1),
                Kind::Timeout => Ended::TimedOut,
                Kind::Cancelled if late.load(Ordering::SeqCst) => Ended::TimedOut,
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
    settle(transcript.as_ref(), &once);
    // A run that failed brought nothing back and broke no bridge.
    if let Some(step) = place {
        brought_back(step, &once, &outputs, &bridges_failed)?;
    }
    if let Some(why) = setup_timed_out.or(missing_cli) {
        return Err(fsx::Exit::new(1, why));
    }
    if let Some(why) = no_room {
        return Err(fsx::Exit::new(crate::review::env_place::QUOTA, why));
    }
    Ok(Ran { ended, answer })
}

/// Takes what came back of step's files from the provider's environment once its agent, run once
/// or as a session (session.rs), ended, and fails when the bridge to Whooper's GitHub reader broke
/// while it ran.
pub(super) fn brought_back(
    step: &Step,
    once: &Once,
    outputs: &std::collections::BTreeMap<PathBuf, Vec<u8>>,
    bridges_failed: &[String],
) -> Result<()> {
    step.record_listed();
    step.take_outputs(outputs)?;
    if !bridges_failed.is_empty() {
        crate::fail!(
            "{}: the bridge from the provider's environment to Whooper's GitHub reader broke while the {}'s agent ran, so its GitHub reads failed from then on; see {}",
            step.command(),
            step.what(),
            once.stderr
                .as_deref()
                .map_or(String::from("the review's error output"), |p| p
                    .display()
                    .to_string())
        )
    }
    Ok(())
}

/// The spec eevee runs once in on a provider, from step's snapshot, within limit, with broker
/// reached through a bridge, the job's marker (agent::marker), and its transcript in a folder of its
/// own in transcripts.
pub(super) fn provider_spec(
    once: &Once,
    limit: Duration,
    broker: Option<&Broker>,
    transcripts: &Path,
    step: &Step,
    marker: &str,
) -> RunSpec {
    let mut env = step.env.clone();
    env.insert(eevee_os::agent::AGENT_VAR.to_string(), marker.to_string());
    env.insert(
        super::broker::VAR.to_string(),
        broker.map_or(String::new(), |b| Step::reader(b.pass())),
    );
    RunSpec {
        agent: once.agent.clone(),
        profile: once.profile.clone(),
        workdir: once.workdir.clone(),
        placement: Placement::Provider(ProviderPlacement {
            provider: step.provider.clone(),
            image: step.image.clone(),
            labels: step.labels.clone(),
            cpu: step.resources.cpu.clone(),
            memory: step.resources.memory.clone(),
            read_only: Vec::new(),
            mounts: step.mounts(),
            outputs: step.outputs(),
            from_snapshot: step.snapshot.clone(),
            // The review's sandbox, when it opened, rather than an environment of the run's own.
            environment: step.sandbox.clone(),
            // The environment's setup shares the review's time limit with the agent: the run
            // ends by the review's deadline, which run cancels it at.
            setup_timeout: eevee::spec::DEFAULT_SETUP_TIMEOUT.min(limit),
            start_in: Some(step.start_in()),
            session: step.session(),
            idle: None,
            // Whooper's environments hold no provider secret but the agent's login.
            secrets: Vec::new(),
        }),
        login: Login::Secret,
        additions: Additions {
            env,
            hosts: step.hosts.clone(),
            sockets: broker
                .map(|b| step.bridge(b.socket()))
                .into_iter()
                .collect(),
            ..Additions::default()
        },
        system_prompt: None,
        answer_schema: once.answer_schema.clone(),
        resume: once.resume.clone(),
        timeout: limit,
        transcript_dir: transcripts.to_path_buf(),
        allow_full_locally: false,
        parent_env: None,
        before: step.before(),
        services: step.services(),
        after: step.after(),
    }
}

/// The spec eevee runs once in, within limit, with broker as its GitHub reader and its transcript
/// in a folder of its own in transcripts.
pub(super) fn spec(
    s: &Start,
    once: &Once,
    limit: Duration,
    broker: Option<&Broker>,
    transcripts: &Path,
) -> RunSpec {
    if once.allow_full_locally {
        warn_full(&once.agent);
    }
    let mut env = eevee::env::process_env();
    if matches!(once.agent, eevee::spec::Agent::Devin { .. }) {
        for name in super::devin::DESKTOP_ENV {
            env.remove(name);
        }
    }
    env.extend(s.env.iter().cloned());
    env.insert(eevee_os::agent::AGENT_VAR.to_string(), s.marker.clone());
    if let Some(path) = &s.path {
        env.insert("PATH".into(), path.to_string_lossy().into_owned());
    }
    github::additions(s.whooper, broker, &mut env);
    if once.profile.settings == Settings::None {
        // A Codex poll ran with them before eevee, and with the user's HOME; now it runs with its
        // login alone.
        for name in ISOLATED_HOME_ENV {
            env.remove(name);
        }
    }
    RunSpec {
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
        resume: once.resume.clone(),
        timeout: limit,
        transcript_dir: transcripts.to_path_buf(),
        allow_full_locally: once.allow_full_locally,
        parent_env: None,
        before: Vec::new(),
        services: Vec::new(),
        after: Vec::new(),
    }
}

/// Moves the run's transcript files where once says, and removes a link to one that didn't come.
pub(super) fn settle(transcript: Option<&Transcript>, once: &Once) {
    if let Some(transcript) = transcript {
        keep(transcript, once);
    }
    // A link keep didn't replace points into the folder that goes now.
    for to in [once.raw.as_deref(), once.stderr.as_deref()]
        .into_iter()
        .flatten()
    {
        if fs::symlink_metadata(to).is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = fs::remove_file(to);
        }
    }
}

/// Sets its flag when dropped.
struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Links once's raw and stderr files to eevee's, raw_name and stderr.log, in the run folder eevee
/// made in transcripts, once it has made one; whether it had.
fn link_live(transcripts: &Path, raw_name: &str, once: &Once) -> bool {
    let Some(folder) = fsx::entries(transcripts).into_iter().find(|p| p.is_dir()) else {
        return false;
    };
    for (name, to) in [(raw_name, &once.raw), ("stderr.log", &once.stderr)] {
        if let Some(to) = to {
            let _ = fs::remove_file(to);
            let _ = std::os::unix::fs::symlink(folder.join(name), to);
        }
    }
    true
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

/// A judgment's or an ask's answer, Codex's or Devin's, saved to its answer file once the run exited
/// 0 with one.
pub(super) fn answered_with(job: &Job, status: i32, answer: &str) -> Result<Ended> {
    let file = match *job {
        Job::Judge { answer: file, .. } | Job::Ask { answer: file, .. } => file,
        _ => unreachable!("only a judgment and an ask answer this way"),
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
