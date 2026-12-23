//! The session spec of an Ask conversation on eevee-chat (src/ask_chat.rs): the same run as an ask's
//! on this Mac, as each CLI's adapter says it (claude.rs, devin.rs, codex.rs), in Claude's auto mode,
//! Devin's smart mode, or Codex's workspace-write sandbox, with the user's own settings and MCP
//! servers, no GitHub login, and a GitHub reader of its own (broker.rs); but as an eevee session that
//! eevee-chat's host keeps between messages, which gets the review's instructions once, as its system
//! prompt, and each of the user's messages as a turn.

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
}

/// The spec of ask's session on agent_name, and what it needs while it lives. The instructions go
/// in as Claude's appended system prompt, given again each turn, which keeps Claude Code's own; and
/// as Devin's and Codex's system prompt, which eevee sends with a new session's first message.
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
        fix: None,
        place: None,
    };
    let mut s = Start {
        whooper,
        env: ask.env,
        // eevee-chat sets the chat's id in its place (ChatConfig::session_spec).
        marker: super::marker(&job),
        schemas: config::root().join("schemas"),
        work: None,
        path: None,
        acp: None,
        started: Instant::now(),
    };
    let once = match cli {
        Agent::Claude => claude::once(&mut s, &job, None)?,
        Agent::Devin => devin::once(&mut s, &job, None)?,
        Agent::Codex => codex::once(&mut s, &job, None)?,
    };
    // Whooper's own ACP client is for an ask that runs once; a chat's Devin runs as eevee's session.
    s.acp = None;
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
    spec.resume = None;
    match &mut spec.agent {
        eevee::spec::Agent::Claude { options, .. } => {
            options.extra_args_unchecked.extend([
                "--append-system-prompt".to_string(),
                ask.instructions.to_string(),
            ]);
        }
        eevee::spec::Agent::Devin { options, .. } => {
            // A session answers with its last message, not a file.
            options.answer_file = None;
            spec.system_prompt = Some(ask.instructions.to_string());
        }
        _ => spec.system_prompt = Some(ask.instructions.to_string()),
    }
    Ok((
        spec,
        Kept {
            _work: s.work.take(),
            broker,
        },
    ))
}
