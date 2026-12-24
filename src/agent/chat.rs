//! The session spec of an Ask conversation on eevee-chat (src/ask_chat.rs): the same run as an ask's
//! on this Mac, as each CLI's adapter says it (claude.rs, devin.rs, codex.rs), in Claude's auto mode,
//! Devin's smart mode, or Codex's workspace-write sandbox, with the user's own settings and MCP
//! servers, no GitHub login, and a GitHub reader of its own (broker.rs); but as an eevee session that
//! eevee-chat's host keeps between messages, which gets the review's instructions once, as its system
//! prompt, and each of the user's messages as a turn.
//!
//! A conversation about a review that ran on a provider runs there instead (provider_spec), as an ask
//! there ran: at full, denied only the config's ask rules for a review there, in an environment that
//! holds only the CLI's login and reaches only the environment file's work_network, with its GitHub
//! reader reached through a bridge.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eevee::spec::RunSpec;

use super::broker::Broker;
use super::{Agent, Job, Start, agent, claude, codex, devin, once};
use crate::config::{self, Whooper};
use crate::fsx::Result;

/// What a chat's session needs while it lives: the folder of its tools and config files, and its
/// GitHub reader, which stop once this drops.
pub struct Kept {
    _work: Option<tempfile::TempDir>,
    broker: Option<Broker>,
}

impl Kept {
    /// The value of broker::VAR for the session's programs, and its tool server; empty when the
    /// reader didn't start.
    pub fn reader(&self) -> String {
        self.broker.as_ref().map_or(String::new(), Broker::value)
    }
}

/// An Ask conversation's session as eevee-chat runs it: the review's run directory, the
/// conversation's checkout folder, the instructions its first message comes with, the folder its
/// files go in, what the caller adds to its environment, each turn's time limit, where eevee keeps
/// its transcript, and the GitHub reader's log.
pub struct ChatAsk<'a> {
    pub run: &'a Path,
    pub workspace: Option<&'a Path>,
    pub instructions: &'a str,
    pub files: &'a Path,
    pub env: &'a [(String, String)],
    pub limit: Duration,
    pub transcripts: &'a Path,
    pub reads: PathBuf,
    /// Whether it is the fix agent's (src/fixes.rs), which runs at [agents.<agent>] fixes_level,
    /// denied Whooper's deny list, as every CLI's adapter says.
    pub fix: bool,
}

/// The spec of ask's session on agent_name, and what it needs while it lives, with its instructions
/// (instruct).
pub fn spec(whooper: &Whooper, agent_name: &str, ask: &ChatAsk) -> Result<(RunSpec, Kept)> {
    let cli = agent(agent_name)?;
    fs::create_dir_all(ask.files)?;
    let prompt = ask.files.join("instructions.md");
    fs::write(&prompt, ask.instructions)?;
    let (answer, prefix) = (ask.files.join("answer.md"), ask.files.join("turn"));
    let job = Job::Ask {
        prompt: &prompt,
        answer: &answer,
        prefix: &prefix,
        run: ask.run,
        workspace: ask.workspace,
        resume: None,
        fix: ask.fix,
        place: None,
    };
    let mut s = Start {
        whooper,
        env: ask.env,
        // eevee-chat sets the chat's id in its place (Plan::session_spec).
        marker: super::marker(&job),
        schemas: config::root().join("schemas"),
        work: None,
        path: None,
        started: Instant::now(),
    };
    let once = match cli {
        Agent::Claude => claude::once(&mut s, &job, None)?,
        Agent::Devin => devin::once(&mut s, &job, None)?,
        Agent::Codex => codex::once(&mut s, &job, None)?,
    };
    let broker = match Broker::start(ask.reads.clone()) {
        Ok(broker) => Some(broker),
        Err(e) => {
            eprintln!(
                "whooper: could not start the agent's GitHub reader, so it reads no GitHub: {e}"
            );
            None
        }
    };
    let mut spec = once::spec(&s, &once, ask.limit, broker.as_ref(), ask.transcripts);
    instruct(&mut spec, ask.instructions);
    Ok((
        spec,
        Kept {
            _work: s.work.take(),
            broker,
        },
    ))
}

/// An Ask conversation's session on a provider: the review's run directory, the instructions its
/// first message comes with, with the environment's paths in place of this Mac's (swarm_place::shown),
/// the folder its files go in, each turn's time limit, where eevee keeps its transcript, the GitHub
/// reader's log, and the step its agent runs as (swarm_place::start_ask).
pub struct ProviderAsk<'a> {
    pub run: &'a Path,
    pub instructions: &'a str,
    pub files: &'a Path,
    pub limit: Duration,
    pub transcripts: &'a Path,
    pub reads: PathBuf,
    pub step: &'a crate::review::env_place::Step,
    /// The empty folder on this Mac the spec starts in, the same each time the session opens, so
    /// eevee-chat doesn't tell the agent its working folder moved: in the environment it starts in
    /// the head's checkout, wherever this is.
    pub workdir: &'a Path,
}

/// The spec of ask's session on agent_name on its provider, as an ask there ran (Job::Ask with its
/// place), and what it needs while it lives. The instructions go in as spec does, with what the
/// CLI's adapter adds to an ask's prompt there, such as the rules it is refused. eevee-chat keeps
/// the session open between messages, so eevee pauses none (`idle`).
pub fn provider_spec(
    whooper: &Whooper,
    agent_name: &str,
    ask: &ProviderAsk,
) -> Result<(RunSpec, Kept)> {
    fs::create_dir_all(ask.files)?;
    let prompt = ask.files.join("instructions.md");
    fs::write(&prompt, ask.instructions)?;
    let (answer, prefix) = (ask.files.join("answer.md"), ask.files.join("turn"));
    let job = Job::Ask {
        prompt: &prompt,
        answer: &answer,
        prefix: &prefix,
        run: ask.run,
        workspace: None,
        resume: None,
        fix: false,
        place: Some(ask.step),
    };
    let (once, work) = super::provider_once(whooper, agent_name, &job)?;
    let broker = match Broker::start_bridged(ask.reads.clone()) {
        Ok(broker) => Some(broker),
        Err(e) => {
            eprintln!(
                "whooper: could not start the agent's GitHub reader, so it reads no GitHub: {e}"
            );
            None
        }
    };
    let mut spec = once::provider_spec(
        &once,
        ask.limit,
        broker.as_ref(),
        ask.transcripts,
        ask.step,
        &super::marker(&job),
    );
    instruct(&mut spec, &once.prompt);
    fs::create_dir_all(ask.workdir)?;
    spec.workdir = ask.workdir.to_path_buf();
    Ok((
        spec,
        Kept {
            _work: work,
            broker,
        },
    ))
}

/// Gives spec's session instructions: as Claude's appended system prompt, given again each turn,
/// which keeps Claude Code's own; and as Devin's and Codex's system prompt, which eevee sends with a
/// new session's first message. The host resumes the session the chat keeps, not spec's.
fn instruct(spec: &mut RunSpec, instructions: &str) {
    spec.resume = None;
    match &mut spec.agent {
        eevee::spec::Agent::Claude { options, .. } => {
            options.extra_args_unchecked.extend([
                "--append-system-prompt".to_string(),
                instructions.to_string(),
            ]);
        }
        eevee::spec::Agent::Devin { options, .. } => {
            // A session answers with its last message, not a file.
            options.answer_file = None;
            spec.system_prompt = Some(instructions.to_string());
        }
        _ => spec.system_prompt = Some(instructions.to_string()),
    }
}
