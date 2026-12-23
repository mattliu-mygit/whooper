//! The AI CLIs Whooper's jobs run on, Claude Code, Devin, and Codex CLI, with one adapter file each
//! (claude.rs, devin.rs, codex.rs) that holds everything that differs between them: the CLI's
//! arguments for each job and what the job may do, how the answer and transcript are kept, what the
//! transcript says the run does as it goes, its sessions, and how the prompts name its tools. A new CLI
//! is a new adapter file and a new arm of Agent.
//!
//! What each job may do, on every CLI as far as it can say so:
//!
//! - Every job's programs get no GitHub login, never the user's own gh login, git credentials, or SSH
//!   agent (github::seal). Every job but a poll reads GitHub through a broker of its own, which
//!   Whooper's process answers with the user's login for an allowlist of reads (broker.rs). That is
//!   no OS sandbox: a program that means to can still read the user's login from the keychain or
//!   ~/.ssh.
//! - Every job's agent runs with eevee_os::agent::AGENT_VAR naming its job (marker), on this Mac and on a
//!   provider, which the commands it runs inherit, so the actions the user confirms in Prompting
//!   Time refuse a run it starts.
//! - A review starts in the PR's head worktree and loads what a normal session there loads, with every
//!   Slack write denied. It reads the other PRs
//!   of its stack as an ask does, with whooper ask-read and its read-only checkouts. Claude returns
//!   the findings as its structured output, checked against schemas/findings.json; Devin and Codex
//!   write findings.json themselves.
//! - A poll's prompt holds the ask channel's posts, so the run gets no tools, or none that can change
//!   anything: Slack text it reads cannot make it do anything.
//! - An ask runs like the user's own session, in a writable checkout of the PR's head and merge base
//!   that its conversation keeps (src/ask_workspace.rs), with the user's own settings and MCP
//!   servers, but in Claude's auto mode, Devin's smart mode, or Codex's workspace-write sandbox, so a
//!   call runs only when the mode judges it safe or the sandbox allows it. Its prompt tells it not to
//!   write to Slack unless the user asks in the conversation. It reads GitHub through its
//!   broker only, so it can't post to GitHub or push. It reads any PR's head from read-only checkouts
//!   with whooper ask-read
//!   (src/ask_trees.rs). A conversation's asks run in one session, which each follow-up resumes, and
//!   which goes once the conversation lets its checkout folder go (src/ask_workspace.rs). A fix
//!   agent's ask (src/fixes.rs) runs at [agents.<agent>] fixes_level instead: by default at full on
//!   Devin and Claude Code, denied what deny.rs lists, since their auto modes refuse or ask about the
//!   installs, tests, and commits its fixes need, and at auto on Codex, whose sandbox runs those; at
//!   ask as an eevee session whose approvals wait on the user (session.rs).
//! - A run that only reads a review's record, as whooper rewrite-places's and whooper explain's, may
//!   read the record, read-only checkouts of any PR's head, any PR with gh's PR read commands and
//!   whooper ask-read, and the web, and writes nothing but its answer.
//! - A request's resolution may only run gh pr list, gh pr view, and gh search prs, which read GitHub
//!   through its broker, and writes nothing but its answer.
//!
//! A review, a judgment on the poll model, and an ask run through eevee (once.rs), each adapter saying
//! the job as eevee takes it: a level, whose settings load, and the CLI's own options; an ask also
//! names the session it resumes. A Devin ask runs on Devin's ACP server instead (devin::converse), and
//! through eevee only when the server does not start, or as an eevee session for a fix agent above
//! auto. Every other job, and Devin's ACP server, runs in a session of its own (proc::spawn). Either
//! way a time limit or a stop ends the CLI with everything it started.

pub mod broker;
pub mod chat;
pub(crate) use devin::GAVE_UP;
mod claude;
mod codex;
mod deny;
mod devin;
mod devin_clean;
pub mod github;
mod once;
mod recover;
mod session;

pub use devin::SESSIONS as DEVIN_SESSIONS;
pub use devin_clean::clean as clean_devin_sessions;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use crate::proc::{self, Ended};

/// The exit code of a run whose CLI gave up reaching the model and says a new prompt retries, as
/// Devin's ACP server does after about 10 minutes without a connection (devin::converse): an ask
/// resumes its session once the Mac is online again (src/watch.rs).
pub const DROPPED: i32 = 75;

/// The gh commands a request's resolution may run, each of which only reads.
const GH_READS: [&str; 3] = ["gh pr list", "gh pr view", "gh search prs"];
/// The commands an ask's agent runs by their short names (tools_path): whooper ask-read and whooper
/// ask-setup.
const ASK_TOOLS: [&str; 2] = ["ask-read", "ask-setup"];
/// The gh commands a Read run may run, each of which only reads a PR; whooper ask-read makes its other
/// reads (src/ask_read.rs).
const GH_ASK_READS: [&str; 4] = ["gh pr view", "gh pr diff", "gh pr list", "gh pr checks"];

/// An AI CLI Whooper runs jobs on. The config and the records name each by `name`, and the settings
/// form by `label`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Devin,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 3] = [Agent::Claude, Agent::Devin, Agent::Codex];

    /// The name the config and the records use, which is also the CLI's command.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Devin => "devin",
            Agent::Codex => "codex",
        }
    }

    /// The name the settings form shows.
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Devin => "Devin",
            Agent::Codex => "Codex CLI",
        }
    }

    pub fn from_name(name: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|a| a.name() == name)
    }

    pub fn from_label(label: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|a| a.label() == label)
    }
}

/// The names of every agent, for messages: "claude, devin, or codex".
pub fn names() -> String {
    let names: Vec<&str> = Agent::ALL.map(Agent::name).to_vec();
    fsx::joined(&names, "or")
}

/// What a job runs, with its files.
pub enum Job<'a> {
    /// A review: the prompt file, the run directory, the merge base's worktree, the review's work
    /// folder, which goes with its lock, where its ask-read script goes, and the folder of the
    /// approvals its agent waits on (src/approvals.rs), the review's own for each of
    /// its sessions; it starts in the head's worktree, or, on a provider, in an environment of its
    /// own (once::on_provider).
    Review {
        prompt: &'a Path,
        run: &'a Path,
        base: &'a Path,
        work: &'a Path,
        approvals: &'a crate::approvals::Place,
        /// On a provider, the environment the agent runs in (src/review/env_place.rs).
        place: Option<&'a crate::review::env_place::Step>,
    },
    /// A judgment on the agent's poll model with no tools: the prompt file, the answer file, the prefix
    /// of its record files, and the JSON Schema its answer fits, as a poll's choice of Slack asks
    /// (schemas/slack-asks.json) or which nearby findings of a review's sessions are the same comment
    /// (schemas/same-findings.json).
    Judge {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
        schema: &'a Path,
    },
    /// A request's resolution: which PRs a description names, read with gh's read-only PR commands:
    /// the prompt file, the answer file, and the prefix of its record files.
    Resolve {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
    },
    /// An ask: the prompt file, the answer file, the prefix of its record files, the review's run
    /// directory, the checkout folder it works in, when it has one (src/ask_workspace.rs), the
    /// session of its conversation it resumes, when it has one (ask_session), and, for a fix agent's
    /// (src/fixes.rs), the folder of the approvals it waits on at fixes_level ask (src/approvals.rs).
    /// An ask on a provider runs in an environment of its own there, as a review's agent step does
    /// (once::on_provider): a swarm agent's at its AI's review_level (src/swarm_place.rs), any other at
    /// full (src/ask_place.rs), each resuming its conversation's carried session.
    Ask {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
        run: &'a Path,
        workspace: Option<&'a Path>,
        resume: Option<&'a str>,
        fix: Option<&'a crate::approvals::Place>,
        place: Option<&'a crate::review::env_place::Step>,
    },
    /// A run that only reads a review's record, as whooper rewrite-places's: the prompt file, the
    /// answer file, the prefix of its record files, and the review's run directory. It may read what an
    /// ask read before asks got a workspace, and writes nothing but its answer. With ask_model, it runs
    /// on the agent's ask model, as a question the user waits on does (whooper explain-code); else on its
    /// review model.
    Read {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
        run: &'a Path,
        ask_model: bool,
    },
}

/// What eevee_os::agent::AGENT_VAR holds in job's agent's environment, which the commands it runs inherit,
/// on this Mac and on a provider: review:<run-id>, ask:<run-id>/<n> (a swarm agent's, a capture's,
/// and any other ask's), fix:<run-id>/<n>, read:<run-id>, judge:<name>, or request:<folder>. The
/// actions the user confirms in Prompting Time refuse a run that has it (src/main.rs
/// confirmed_action), as they refuse an Ask conversation's agent, whose chat's id eevee-chat sets
/// there instead (src/ask_chat.rs), so no agent Whooper starts can confirm them itself.
fn marker(job: &Job) -> String {
    let name = |path: &Path| {
        path.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    match job {
        Job::Review { run, .. } => format!("review:{}", name(run)),
        Job::Ask {
            run, prefix, fix, ..
        } => {
            let kind = if fix.is_some() { "fix" } else { "ask" };
            format!("{kind}:{}/{}", name(run), name(prefix))
        }
        Job::Read { run, .. } => format!("read:{}", name(run)),
        Job::Judge { prefix, .. } => format!("judge:{}", name(prefix)),
        Job::Resolve { prefix, .. } => {
            format!("request:{}", prefix.parent().map(name).unwrap_or_default())
        }
    }
}

fn with_suffix(prefix: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", prefix.display()))
}

fn file(path: &Path) -> Result<fs::File> {
    Ok(fs::File::create(path)?)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The JSON lines of a JSON-lines transcript.
fn stream(path: &Path) -> Vec<Value> {
    crate::diff::json_lines(&fsx::read_text(path).unwrap_or_default())
}

/// How a run that exited with status ended: its status, or 1 when it exited 0 without an answer.
fn answered(status: i32, ok: bool) -> Ended {
    Ended::Exited(if status != 0 {
        status
    } else if ok {
        0
    } else {
        1
    })
}

/// What an adapter gets to start a job, and what it leaves for run and its finish.
struct Start<'a> {
    whooper: &'a Whooper,
    /// What the caller adds to the run's environment.
    env: &'a [(String, String)],
    /// The job's value of eevee_os::agent::AGENT_VAR in the agent's environment (marker).
    marker: String,
    /// Whooper's schemas/ folder.
    schemas: PathBuf,
    /// The empty folder of a run that starts in one (empty_folder), deleted once run returns.
    work: Option<tempfile::TempDir>,
    /// The PATH of a run that runs ask-read by its short name (tools_path), set after env, which may
    /// set a PATH of its own, as a repo's setup script may for a review.
    path: Option<OsString>,
    /// An ask's turn on Devin's ACP server, which run drives instead of eevee's `devin -p` run,
    /// which it runs only when the server does not start (devin::converse).
    acp: Option<devin::Acp>,
    started: Instant,
}

impl Start<'_> {
    /// A new empty folder of the run's own. Polls, resolutions, and Read runs start in one, and asks
    /// keep their tools there. A review gets none: its ask-read script goes in its work folder, which
    /// a review a SIGKILL cuts short leaves for the next review of the PR to delete.
    fn empty_folder(&mut self) -> Result<PathBuf> {
        Ok(self.work.insert(tempfile::tempdir()?).path().to_path_buf())
    }
}

/// What a line of a run's transcript says the run did, for the steps and the answer so far that
/// whooper ask and whooper rewrite-places show as the run goes (src/ask.rs).
#[derive(Debug, PartialEq)]
pub enum Event {
    /// A new message of the run's own starts, whose text replaces the last one's.
    Message,
    /// More text of the current message.
    Text(String),
    /// A tool call, by Claude Code's name of the tool, such as Read or Bash, with its input as Claude
    /// Code gives it, such as {"command": "gh pr view 1"}.
    Tool { name: String, input: Value },
    /// The CLI lost its connection to the model and sends the request again: the message it was
    /// writing starts over, so its text so far goes (Devin's `_cognition.ai/connection_retry`, which
    /// Devin 3000.11.234 sends 4 minutes into a silent stream and then for each new try).
    Retry,
}

/// The agent name names, or a failure for one Whooper cannot run, which the config's check rules out.
fn agent(name: &str) -> Result<Agent> {
    match Agent::from_name(name) {
        Some(agent) => Ok(agent),
        None => crate::fail!("whooper: no agent {name}"),
    }
}

/// Runs job on agent within limit, in folder, with env added to the environment, and returns how the
/// run ended: its exit code, which fails when the run left no answer, or that it passed its limit or a
/// signal stopped this command, which leave the run's files as they are.
pub fn run(
    whooper: &Whooper,
    agent_name: &str,
    job: &Job,
    limit: Duration,
    folder: Option<&Path>,
    env: &[(String, String)],
) -> Result<Ended> {
    run_watched(whooper, agent_name, job, limit, folder, env, None)
}

/// run, telling watch the agent's process ID as it starts, so the watchdog can find the command it
/// waits on and stop it to start it again (src/watch.rs).
pub fn run_watched(
    whooper: &Whooper,
    agent_name: &str,
    job: &Job,
    limit: Duration,
    folder: Option<&Path>,
    env: &[(String, String)],
    watch: Option<&crate::watch::Watch>,
) -> Result<Ended> {
    let agent = agent(agent_name)?;
    let started = |pid: u32| {
        if let Some(watch) = watch {
            watch.started(pid as i32);
        }
    };
    let mut s = Start {
        whooper,
        env,
        marker: marker(job),
        schemas: config::root().join("schemas"),
        work: None,
        path: None,
        acp: None,
        started: Instant::now(),
    };
    let broker = reader(job);
    let prepare = |s: &Start, command: &mut std::process::Command| {
        if let Some(folder) = folder {
            command.current_dir(folder);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        command.env(eevee_os::agent::AGENT_VAR, &s.marker);
        if let Some(path) = &s.path {
            command.env("PATH", path);
        }
        github::seal(command, whooper, broker.as_ref());
        command.stdin(Stdio::null());
    };
    let spawn_and_wait = |command: &mut std::process::Command| match proc::spawn(command) {
        Ok(mut child) => {
            started(child.id());
            proc::wait(&mut child, Some(limit))
        }
        Err(e) => {
            eprintln!("whooper: could not start {agent_name}: {e}");
            Ended::Exited(127)
        }
    };
    // A review, a judgment, and an ask run through eevee (once.rs), but for a Devin ask whose ACP
    // server starts.
    if matches!(
        job,
        Job::Review { .. } | Job::Judge { .. } | Job::Ask { .. }
    ) {
        let mut once = match agent {
            Agent::Claude => claude::once(&mut s, job, folder)?,
            Agent::Devin => devin::once(&mut s, job, folder)?,
            Agent::Codex => codex::once(&mut s, job, folder)?,
        };
        let place = match *job {
            Job::Review { place, .. } | Job::Ask { place, .. } => place,
            _ => None,
        };
        if let Some(step) = place {
            once = once::on_provider(once, &mut s, step)?;
            step.stage()?;
        }
        if let Some(acp) = s.acp.take() {
            let mut server = acp.command(whooper);
            prepare(&s, &mut server);
            if let Some(ended) = devin::converse(&acp, server, limit, &started) {
                drop(broker);
                let Ended::Exited(status) = ended else {
                    return Ok(ended);
                };
                return devin::finish(&s, job, status);
            }
            eprintln!("whooper: devin acp did not start; running devin -p instead");
            // eevee refuses a run whose answer file is there already, as one a server that
            // started and quit could leave; `devin -p` wrote over it before eevee.
            let _ = fs::remove_file(&acp.transcript);
            let _ = fs::remove_file(&acp.answer);
        }
        // A review at review_level ask or full, or Devin's at auto, runs as a session (session.rs),
        // and so does a fix agent's ask at fixes_level ask or full, on any CLI, whose
        // answer is its last message.
        // A review on a provider runs as one too where it shows as it goes (live_on_provider).
        let fallback = once.clone();
        let approvals = match *job {
            Job::Review { run, approvals, .. }
                if match place {
                    None => session::needed(&once),
                    Some(step) => live_on_provider(step),
                } =>
            {
                once.raw = Some(run.join("transcript.jsonl"));
                if place.is_some() && matches!(agent, Agent::Claude) {
                    claude::as_session(&mut once);
                }
                Some(approvals)
            }
            Job::Ask {
                fix: Some(approvals),
                ..
            } if once.profile.level != eevee::spec::Level::Auto => Some(approvals),
            _ => None,
        };
        if let Some(approvals) = approvals {
            let run = session::run(
                &s,
                agent_name,
                once,
                approvals,
                limit,
                broker.as_ref(),
                watch,
                place,
                match *job {
                    Job::Review { run, .. } => Some((run, folder)),
                    _ => None,
                },
            )?;
            let ran = match run {
                Some(ran) => ran,
                // A session that couldn't start on a provider: the review runs once there, as
                // before, within what is left of its time.
                None => {
                    once = fallback;
                    let left = limit.saturating_sub(s.started.elapsed());
                    let ran = once::run(&s, agent_name, once, left, broker.as_ref(), watch, place)?;
                    drop(broker);
                    let Ended::Exited(status) = ran.ended else {
                        return Ok(ran.ended);
                    };
                    return finish(&s, agent, job, status, &ran.answer);
                }
            };
            drop(broker);
            return match (ran.ended, job) {
                (Ended::Exited(status), Job::Ask { .. }) => {
                    once::answered_with(job, status, &ran.answer)
                }
                (Ended::Exited(_), Job::Review { run, .. }) => {
                    match agent {
                        Agent::Claude => claude::log_cost(run),
                        Agent::Devin => devin::log_cost(&s, run),
                        Agent::Codex => codex::log_cost(&s, run),
                    }
                    Ok(ran.ended)
                }
                (ended, _) => Ok(ended),
            };
        }
        let ran = once::run(&s, agent_name, once, limit, broker.as_ref(), watch, place)?;
        drop(broker);
        let Ended::Exited(status) = ran.ended else {
            return Ok(ran.ended);
        };
        return finish(&s, agent, job, status, &ran.answer);
    }
    let mut command = match agent {
        Agent::Claude => claude::command(&mut s, job)?,
        Agent::Devin => devin::command(&mut s, job)?,
        Agent::Codex => codex::command(&mut s, job)?,
    };
    prepare(&s, &mut command);
    let ended = spawn_and_wait(&mut command);
    drop(broker);
    let Ended::Exited(status) = ended else {
        return Ok(ended);
    };
    match agent {
        Agent::Claude => claude::finish(&s, job, status),
        Agent::Devin => devin::finish(&s, job, status),
        Agent::Codex => codex::finish(&s, job, status),
    }
}

/// Whether a review's agent on a provider runs as a session (session.rs), whose transcript comes
/// back as it goes, so its tool calls show in the review's activity (activity::Follow): in the
/// review's sandbox, on every CLI. Claude's there writes its findings to findings.json rather than
/// as its structured output, which a session has none of (claude::as_session). eevee's sessions run
/// on a provider without session carry only in the product's own environment, so an agent in an
/// environment of its own runs once.
pub fn live_on_provider(step: &crate::review::env_place::Step) -> bool {
    step.sandbox.is_some()
}

/// Saves what a job that eevee ran once and that exited with status returned, its answer among it.
fn finish(s: &Start, agent: Agent, job: &Job, status: i32, answer: &str) -> Result<Ended> {
    match (agent, job) {
        (Agent::Claude, _) => claude::finish(s, job, status),
        (Agent::Codex | Agent::Devin, Job::Judge { .. } | Job::Ask { .. }) => {
            once::answered_with(job, status, answer)
        }
        (Agent::Codex, _) => codex::finish(s, job, status),
        (Agent::Devin, _) => devin::finish(s, job, status),
    }
}

/// An ask conversation's eevee Session on a provider (src/ask_host.rs), with what it needs while it
/// lives: its GitHub reader, which the agent reaches through a bridge in every environment the
/// session starts or resumes in, the empty folder its spec starts in, which each of those
/// environments is given again, and the folder of its transcript.
pub struct ProviderSession {
    pub session: eevee::session::Session,
    _broker: Option<broker::Broker>,
    _workdir: Option<tempfile::TempDir>,
    _transcripts: tempfile::TempDir,
}

/// The ask job, an Ask with a place, as it runs on its provider: its run as eevee takes it
/// (once::on_provider), with the step's staging filled, and the empty folder it starts in.
fn provider_once(
    whooper: &Whooper,
    agent_name: &str,
    job: &Job,
) -> Result<(once::Once, Option<tempfile::TempDir>)> {
    let Job::Ask {
        place: Some(step), ..
    } = *job
    else {
        unreachable!("only an ask with a place runs as a provider session")
    };
    let mut s = Start {
        whooper,
        env: &[],
        marker: marker(job),
        schemas: config::root().join("schemas"),
        work: None,
        path: None,
        acp: None,
        started: Instant::now(),
    };
    let once = match agent(agent_name)? {
        Agent::Claude => claude::once(&mut s, job, None)?,
        Agent::Devin => devin::once(&mut s, job, None)?,
        Agent::Codex => codex::once(&mut s, job, None)?,
    };
    let mut once = once::on_provider(once, &mut s, step)?;
    step.stage()?;
    once.resume = None;
    Ok((once, s.work.take()))
}

/// The text a turn of an ask on a provider sends its conversation's session: its prompt, as the
/// agent's adapter words it for a session.
pub fn provider_ask_text(whooper: &Whooper, agent_name: &str, job: &Job) -> Result<String> {
    Ok(provider_once(whooper, agent_name, job)?.0.prompt)
}

/// Opens the eevee Session of the ask job's conversation on its provider (job is an Ask with a
/// place), each turn within limit, pausing after idle, with a GitHub reader whose log is reads:
/// resuming session resume
/// from the step's carry, or starting a new one. Err is Whooper's failure to prepare it; Ok(Err) is
/// eevee's to open it.
pub fn open_provider_session(
    whooper: &Whooper,
    agent_name: &str,
    job: &Job,
    limit: Duration,
    reads: PathBuf,
    idle: Duration,
    resume: Option<&str>,
) -> Result<std::result::Result<ProviderSession, eevee::error::Error>> {
    let Job::Ask {
        place: Some(step), ..
    } = *job
    else {
        unreachable!("only an ask with a place runs as a provider session")
    };
    let (once, workdir) = provider_once(whooper, agent_name, job)?;
    let broker = match broker::Broker::start_bridged(reads) {
        Ok(broker) => Some(broker),
        Err(e) => {
            eprintln!(
                "whooper: could not start the agent's GitHub reader, so it reads no GitHub: {e}"
            );
            None
        }
    };
    let transcripts = tempfile::tempdir()?;
    let mut spec = once::provider_spec(
        &once,
        limit,
        broker.as_ref(),
        transcripts.path(),
        step,
        &marker(job),
    );
    if let eevee::spec::Placement::Provider(placement) = &mut spec.placement {
        placement.idle = Some(idle);
    }
    let opened = match resume {
        Some(id) => eevee::session::Session::resume(&spec, id),
        None => eevee::session::Session::start(&spec),
    };
    Ok(opened.map(|session| ProviderSession {
        session,
        _broker: broker,
        _workdir: workdir,
        _transcripts: transcripts,
    }))
}

/// The job's GitHub reader (broker.rs), which stops once it is dropped as the agent ends. A poll,
/// whose prompt holds Slack posts, gets none.
fn reader(job: &Job) -> Option<broker::Broker> {
    let log = match job {
        Job::Judge { .. } => None,
        // An agent on a provider reaches its broker through a bridge (src/review/env_place.rs).
        Job::Review { place: Some(_), .. } | Job::Ask { place: Some(_), .. } => {
            let log = match job {
                Job::Ask { prefix, .. } => with_suffix(prefix, ".github-reads.jsonl"),
                Job::Review { run, .. } => run.join("github-reads.jsonl"),
                _ => unreachable!("only a review and an ask run on a provider"),
            };
            return match broker::Broker::start_bridged(log) {
                Ok(broker) => Some(broker),
                Err(e) => {
                    eprintln!(
                        "whooper: could not start the agent's GitHub reader, so it reads no GitHub: {e}"
                    );
                    None
                }
            };
        }
        Job::Review { run, .. } => Some(run.join("github-reads.jsonl")),
        Job::Resolve { prefix, .. } | Job::Ask { prefix, .. } | Job::Read { prefix, .. } => {
            Some(with_suffix(prefix, ".github-reads.jsonl"))
        }
    };
    log.and_then(|log| match broker::Broker::start(log) {
        Ok(broker) => Some(broker),
        Err(e) => {
            eprintln!(
                "whooper: could not start the agent's GitHub reader, so it reads no GitHub: {e}"
            );
            None
        }
    })
}

/// The session an ask's run started or resumed, which the next ask of its conversation resumes. None
/// when the run started none, as when it was asked to resume a session the CLI no longer has.
pub fn ask_session(agent: &str, prefix: &Path) -> Option<String> {
    match Agent::from_name(agent)? {
        Agent::Claude => claude::session(prefix),
        Agent::Devin => devin::session(prefix),
        Agent::Codex => codex::session(prefix),
    }
}

/// Deletes an agent's session no ask resumes any more, so runs don't fill the CLI's session list,
/// where the CLI can delete one.
pub fn forget_session(whooper: &Whooper, agent: &str, id: &str) {
    match Agent::from_name(agent) {
        Some(Agent::Claude) => claude::forget(id),
        Some(Agent::Devin) => devin::forget(whooper, id),
        Some(Agent::Codex) => codex::forget(whooper, id),
        None => {}
    }
}

/// Whether the agent's transcript, <prefix>.transcript.jsonl, says what the run does as it goes, which
/// whooper ask and whooper rewrite-places then show (events): Devin's only for an ask, the one job it
/// runs on its ACP server (devin::converse), and not when the server does not start and the ask falls
/// back to `devin -p`, whose transcript is exported once the run ends.
pub fn streams(agent: &str, ask: bool) -> bool {
    match Agent::from_name(agent) {
        Some(Agent::Claude | Agent::Codex) => true,
        Some(Agent::Devin) => ask,
        None => false,
    }
}

/// The host of the service each agent's CLI reaches its model at, which the watchdog's connection
/// check reaches too (src/watch.rs): Devin's as its CLI 3000.11.234 reaches it.
pub fn host(agent: &str) -> &'static str {
    match Agent::from_name(agent) {
        Some(Agent::Claude) => "api.anthropic.com",
        Some(Agent::Devin) => "server.codeium.com",
        Some(Agent::Codex) => "api.openai.com",
        None => "api.github.com",
    }
}

/// What one line of the agent's transcript says the run did.
pub fn events(agent: &str, line: &Value) -> Vec<Event> {
    match Agent::from_name(agent) {
        Some(Agent::Claude) => claude::events(line),
        Some(Agent::Devin) => devin::events(line),
        Some(Agent::Codex) => codex::events(line),
        None => Vec::new(),
    }
}

/// How the prompts name an agent's tools, limits, and way of returning the findings, by key: shell,
/// output_limit, probe_rule, answer, file_tools, and web_tools.
pub fn wording(agent: &str) -> BTreeMap<&'static str, String> {
    let findings = config::root().join("schemas").join("findings.json");
    match Agent::from_name(agent).unwrap_or(Agent::Claude) {
        Agent::Claude => claude::wording(),
        Agent::Devin => devin::wording(&findings),
        Agent::Codex => codex::wording(&findings),
    }
    .into_iter()
    .collect()
}

/// How a prompt tells an agent that writes its findings itself to do so, findings being the JSON
/// Schema they fit.
fn findings_file(findings: &Path) -> String {
    format!(
        "Then write the findings to `findings.json` in the run directory, as JSON that fits the JSON Schema in `{}`. A file that does not fit fails the run.",
        findings.display()
    )
}

/// Writes a script in folder/bin for each of tools, such as ask-read, that runs whooper <tool>, and
/// returns a PATH with that bin first and then env's PATH, or this process's when env sets none, so an
/// agent's command is the short `ask-read ...` its allow rule matches: an ask's agent that wrote
/// `W=<path>; $W ask-read ...` instead was denied, since a rule matches the command's text, not what a
/// variable expands to. ask-read reads GitHub through the job's broker, as the agents' gh does
/// (github::seal).
fn tools_path(
    folder: &Path,
    env: &[(String, String)],
    tools: &[&str],
) -> Result<std::ffi::OsString> {
    let bin = folder.join("bin");
    fs::create_dir_all(&bin)?;
    let quoted = fsx::me()?.display().to_string().replace('\'', "'\\''");
    for tool in tools {
        fs::write(
            bin.join(tool),
            format!("#!/bin/sh\nexec '{quoted}' {tool} \"$@\"\n"),
        )?;
        fs::set_permissions(
            bin.join(tool),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
    }
    let path = match env.iter().rev().find(|(key, _)| key == "PATH") {
        Some((_, value)) => value.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    };
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&path));
    Ok(std::env::join_paths(paths)?)
}
