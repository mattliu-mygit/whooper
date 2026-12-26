//! Ask conversations on eevee-chat: each conversation the user starts from a review's Ask panel is a
//! chat in eevee-chat's store, `<state>/chats/<id>/`, which a host keeps on an eevee session between
//! messages, on this Mac, or on the provider the review ran on: `wooper run`'s while it runs, else
//! the one the command that wrote the message starts (host_now).
//!
//! ```text
//! wooper ask <run-id> <question> [--quote …] [--finding …]   new_chat + send; runs/<id>/chats.json lists it
//! wooper ask <run-id> --chat <id> <message>                  send: runs now, or queues behind the turn
//!                     --chat <id> --stop | --steer <text> | --steer-queued <qid>
//!                     --chat <id> --queue-edit <qid> <text> | --queue-remove <qid> | --queue-resume
//! wooper show <run-id> --asks                                 each chat in eevee-chat's format 1 (chats),
//!                                                             with its choice, level, and place (show)
//! wooper ask-choices [--refresh] <ai>                         eevee-chat's model list (choices)
//! wooper ask-choose <run-id> [--chat <id>] <choice>           a chat's next model, and a new one's (choose)
//! wooper approval <run-id> <request> <option> --chat <id>     answer_text / answer_apply, confirmed (src/answer.rs)
//! wooper run                                                  Host: eevee_chat::host::run, CONCURRENCY at once
//! wooper chat-host                                            the same until no chat has work (host_now)
//!   Asks::open, as a chat's session opens, a Plan of, on this Mac (equip):
//!     the conversation's checkout folder (src/ask_workspace.rs, key chat-<id>)
//!     the review's instructions (prompts/ask.md, its record, the quote, the finding, the stack)
//!     the ask's run on its AI (src/agent/chat.rs): Claude's auto mode, Devin's smart mode, or
//!       Codex's workspace-write sandbox, with a GitHub reader of its own
//!     tools: `wooper mcp`, the GitHub reads of src/ask_tools.rs, through that reader
//!     keep: UntilTurnEnds, so a turn that ends with nothing waiting closes its session
//!   or, about a review that ran on a provider, while it still can run there (equip_on):
//!     an environment from the review's snapshot (src/swarm_place.rs), set up again when it is gone
//!     the same instructions, the environment's workspace section, its paths for this Mac's
//!     the ask's run there at full, with only the config's rules, the environment the boundary,
//!       and its GitHub reader through a bridge; no tools
//!     keep: UntilIdle([ask] provider_idle_minutes), closed on a stop too
//!   Asks::closed, as it closes: its folder and reader go, after the teardown on a stop; or its
//!     use of the provider ends
//! ```
//!
//! An Ask conversation runs at the level a plain ask always ran at (AGENTS.md, "Why `ask` has no
//! confirmation"): on this Mac, a page that sends `ask` is not confirmed, and the mode keeps a
//! request the user didn't make from running anything; on a provider, at full, in an environment
//! that holds only the CLI's login and reaches only the environment file's work_network. What the
//! mode asks about waits in the chat as an approval, which only the confirmed `answer-approval`
//! answers (src/answer.rs).
//!
//! A swarm agent's, a capture's, and the fix agent's conversation are chats too, each of which
//! Wooper starts with its brief (start_job) and whose session's close Wooper acts on, collecting
//! frames or fixes and freeing a review's slot (Asks::closed).
//!
//! A chat on this Mac holds its checkout folder only while a turn runs, as an ask held it while it
//! ran: once a turn ends with no message waiting, the host closes its session (Keep::UntilTurnEnds)
//! and tells Asks::closed, which lets the folder go, starting its IDLE time, and stops its reader,
//! so its next message opens the session again, from the folder its conversation still owns, or one
//! made ready for it. A turn the user stopped runs the folder's teardown script first, as a stopped
//! ask's did; a turn past the time limit ends failed and doesn't, as a timed-out ask's didn't.
//!
//! A chat on a provider keeps its environment while messages come: after [ask]
//! provider_idle_minutes without one, or a stop, the host closes its session, which saves the
//! session as `provider/state.tar.gz` in the chat's folder, and the checkouts' patches in
//! `provider/workspace/`, then deletes the environment (env_place::Carry). The next message
//! resumes it in a new environment, which gets the patches back; the chat, and the agent, are told
//! when the edits didn't carry, or no longer applied. Builds and services don't carry: the repo's
//! start command runs again. A stale patch is found as an environment starts, so it is told as
//! the session next opens, once that environment has closed: eevee-chat tells a product nothing
//! between a session's turns. When the provider can no longer run the chat (ask_place::on), its
//! message runs on this Mac, saying why, from its first message on when the provider can't run it
//! as it starts. A live session keeps the [ask] timeout_minutes it opened with.
//!
//! A chat has no stall watchdog, as an ask has (src/watch.rs), and none of its Retry: a turn whose
//! agent goes silent, such as Devin's on a dead connection, ends at [ask] timeout_minutes with
//! eevee's "timed out after …", and Devin's ACP server ends one itself after about 10 minutes
//! offline with "Connection error, send a message to continue retrying"; either is the error the
//! chat shows for the turn, and the user's next message resumes the session. Add a watchdog should
//! the time limit prove too long to wait for one.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use eevee::events::EndReason;
use eevee_chat::choice::Choice;
use eevee_chat::choices::{Ai, Choices};
use eevee_chat::format::{Item, Status};
use eevee_chat::store::{FileStore, Steer, Store, Window};
use eevee_chat::tools::ToolServer;
use eevee_chat::{ChatId, Closed, Keep, Opening, Plan, Product, actions, host};
use serde_json::{Value, json};

use crate::config::{self, Wooper};
use crate::fsx::{self, Exit, Object, Result};
use crate::proc;

/// The name the agent knows Wooper's tools by: mcp__wooper__github_read.
pub const SERVER: &str = "wooper";

/// The run folder's list of its chats, oldest first: [{"id": …, "started_at": …}].
const LIST: &str = "chats.json";

/// The file in a chat's folder holding its GitHub reader (broker::VAR's value) while its session has
/// one, for its tool server (src/ask_tools.rs), which the agent's CLI starts with an environment of
/// its own choosing.
pub const READER: &str = "github-reader";

/// How many chats run at once, each holding its session and, while a turn runs, its checkout
/// folder; a fifth waits for one to end its turn. Raise it should several conversations at once
/// ever wait on each other.
const CONCURRENCY: usize = 4;

/// The file in Wooper's state that the host a command starts appends what it prints to
/// (host_now): the chats' own errors are in each chat.
const HOST_LOG: &str = "chat-host.log";

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("wooper-ask: {}", message.into()))
}

fn failed(e: eevee_chat::Error) -> Exit {
    die(e.message)
}

/// eevee-chat's store in Wooper's state, `<state>/chats/`.
pub fn store(state: &Path) -> Result<FileStore> {
    FileStore::new(state).map_err(failed)
}

/// What a chat is for: a question the user asked, or a job Wooper starts with a brief of its own and
/// acts on as each of its sessions closes (Asks::closed).
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Ask,
    /// A swarm agent, which tries to break the PR from the angle (src/swarm.rs): on the provider
    /// eevee's config names for `[wooper] swarm`, at its AI's review_level, else on this Mac as an
    /// ask runs.
    Swarm {
        angle: String,
    },
    /// Capture n of the change (src/capture.rs), whose frames each closed session collects.
    Capture {
        n: u64,
    },
    /// The review's fix agent (src/fixes.rs), at fixes_level, whose sessions collect into the
    /// newest fix generation; each later generation is a message in the same chat.
    Fixes,
}

impl Kind {
    /// The kind's name in a chat's settings, `kind`, as the cut-over writes it too.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Ask => "ask",
            Kind::Swarm { .. } => "swarm",
            Kind::Capture { .. } => "capture",
            Kind::Fixes => "fixes",
        }
    }
}

/// A chat's settings, as the host reads them to open its session.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub run_id: String,
    /// The AI the conversation runs on, chosen as it starts (Wooper::agent).
    pub agent: String,
    pub kind: Kind,
    /// The model, [agents.<agent>] ask_model for None: a job's chosen as it starts (start_job), a
    /// question's as the user chooses it (choose), from its next message.
    pub model: Option<String>,
    /// The effort and context budget the user chose for a question (choose), from its next message:
    /// the AI's [agents.<agent>] effort and its own budget for None. A job sets neither.
    pub effort: Option<String>,
    pub context_budget: Option<u32>,
    /// A job's time limit in minutes, [ask] timeout_minutes for None, chosen as it starts
    /// (start_job); a question's is the ask's.
    pub minutes: Option<f64>,
    pub quote: Option<String>,
    pub from: Option<String>,
    pub finding: Option<String>,
    pub started_at: String,
    /// The provider the conversation runs on, its review's (ask_place::review_provider); None on
    /// this Mac.
    pub provider: Option<String>,
    /// On a provider, the ask number the conversation took (ask::take_number), which its
    /// environments' labels carry, so wooper clean --ask and the end of its use find them.
    pub ask: Option<u64>,
}

impl Settings {
    /// The settings as the chat's head holds them: with `ai` the same as `agent`, and `model`,
    /// `effort`, and `context_budget`, the keys of eevee-chat's choice (eevee_chat::choice), which
    /// only choose changes.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "run_id": self.run_id,
            "agent": self.agent,
            "ai": self.agent,
            "kind": self.kind.name(),
            "model": self.model,
            "effort": self.effort,
            "context_budget": self.context_budget,
            "timeout_minutes": self.minutes,
            "quote": self.quote,
            "from": self.from,
            "finding": self.finding,
            "started_at": self.started_at,
            "provider": self.provider,
            "ask": self.ask,
        });
        match &self.kind {
            Kind::Swarm { angle } => value["angle"] = json!(angle),
            Kind::Capture { n } => value["capture"] = json!(n),
            Kind::Ask | Kind::Fixes => {}
        }
        value
    }

    /// The settings of a chat's head; None when they name no run or AI.
    pub fn of(value: &Value) -> Option<Settings> {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        let kind = match value["kind"].as_str().unwrap_or("ask") {
            "ask" => Kind::Ask,
            "swarm" => Kind::Swarm {
                angle: text("angle")?,
            },
            "capture" => Kind::Capture {
                n: value["capture"].as_u64()?,
            },
            "fixes" => Kind::Fixes,
            _ => return None,
        };
        Some(Settings {
            run_id: text("run_id")?,
            agent: text("agent")?,
            kind,
            model: text("model"),
            effort: text("effort"),
            context_budget: value["context_budget"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            minutes: value["timeout_minutes"].as_f64(),
            quote: text("quote"),
            from: text("from"),
            finding: text("finding"),
            started_at: text("started_at").unwrap_or_default(),
            provider: text("provider"),
            ask: value["ask"].as_u64(),
        })
    }
}

/// The line the confirmation of each answer names the chat by: "Wooper review: owner/repo#123".
pub fn context(run: &Path, run_id: &str) -> String {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    match (ran["repo"].as_str(), ran["pr"].as_i64()) {
        (Some(repo), Some(pr)) => format!("Wooper review: {repo}#{pr}"),
        _ => format!("Wooper review: {run_id}"),
    }
}

/// The chats of the review in run, oldest first.
pub fn chats_of(run: &Path) -> Vec<ChatId> {
    fsx::read_json(&run.join(LIST))
        .and_then(|list| list.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["id"].as_str()?.parse().ok())
        .collect()
}

/// Adds chat to run's list.
pub fn list(run: &Path, chat: &ChatId) -> Result<()> {
    let _held = crate::lock::folder(run)?;
    let mut all = fsx::read_json(&run.join(LIST))
        .and_then(|list| list.as_array().cloned())
        .unwrap_or_default();
    all.push(json!({"id": chat.as_str(), "started_at": fsx::utc_stamp()}));
    eevee_os::fs::write_atomic(
        &run.join(LIST),
        fsx::pretty(&Value::Array(all)).as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// Starts a conversation about run with question, on choice's AI, model, effort, and context
/// budget (next_choice), about quote (from where it sits) or a finding when given, and prints it,
/// or with wait its answer once the turn ends.
#[allow(clippy::too_many_arguments)]
pub fn start(
    state: &Path,
    run: &Path,
    run_id: &str,
    choice: &Choice,
    question: &str,
    quote: Option<&str>,
    from: Option<&str>,
    finding: Option<&str>,
    wait: bool,
    as_json: bool,
) -> Result<()> {
    let store = store(state)?;
    let provider = crate::ask_place::review_provider(run);
    let ask = match &provider {
        Some(name) => Some(crate::ask::take_number(
            &run.join("asks"),
            &format!(
                "This number names the environments on provider {name} of an Ask chat (chats.json).\n"
            ),
        )?),
        None => None,
    };
    let settings = Settings {
        run_id: run_id.to_string(),
        agent: choice.ai.name().to_string(),
        kind: Kind::Ask,
        model: choice.model.clone(),
        effort: choice.effort.clone(),
        context_budget: choice.context_budget,
        minutes: None,
        quote: quote.map(str::to_string),
        from: from.map(str::to_string),
        finding: finding.map(str::to_string),
        started_at: fsx::utc_stamp(),
        provider,
        ask,
    };
    let settings = settings.to_json();
    let chat = actions::new_chat(&store, settings, Some(&context(run, run_id))).map_err(failed)?;
    list(run, &chat)?;
    actions::send(&store, &chat, question).map_err(failed)?;
    host_now(state)?;
    told(&store, &chat, wait, as_json)
}

/// A job Wooper starts as a chat (start_job): its kind, and the AI, model, and time limit it runs
/// on, which its chat keeps for every later turn.
pub struct Job {
    pub kind: Kind,
    pub agent: String,
    pub model: Option<String>,
    pub minutes: Option<f64>,
}

/// Starts job about run as a chat whose first message is brief, and has it served (host_now):
/// refuses a review that still runs, as a question is. The fix agent has one chat per review, whose
/// first generation starts it and whose later ones are messages in it, so it keeps its checkout and
/// commits. A swarm agent takes an ask number (ask::take_number), which its environments' labels
/// carry when it runs on a provider. Returns the chat's id.
pub fn start_job(state: &Path, run: &Path, run_id: &str, job: Job, brief: &str) -> Result<ChatId> {
    if fsx::read_object(&run.join("run.json")).is_some()
        && let Some(pid) = crate::status::running_runs(state).get(run_id)
    {
        return Err(die(format!(
            "the review is still running, in process {pid}; ask again once it ends"
        )));
    }
    if crate::agent::Agent::from_name(&job.agent).is_none() {
        return Err(die(format!("Wooper cannot run {}", job.agent)));
    }
    let store = store(state)?;
    let fixer = (job.kind == Kind::Fixes)
        .then(|| {
            jobs(state, run)
                .into_iter()
                .find(|j| j.settings.kind == Kind::Fixes)
        })
        .flatten();
    let chat = match fixer {
        Some(fixer) => fixer.id,
        None => {
            let ask = match &job.kind {
                Kind::Swarm { angle } => Some(crate::ask::take_number(
                    &run.join("asks"),
                    &format!(
                        "This number names the environments on a provider of swarm agent {angle}'s chat (chats.json).\n"
                    ),
                )?),
                _ => None,
            };
            let settings = Settings {
                run_id: run_id.to_string(),
                agent: job.agent,
                kind: job.kind,
                model: job.model,
                effort: None,
                context_budget: None,
                minutes: job.minutes,
                quote: None,
                from: None,
                finding: None,
                started_at: fsx::utc_stamp(),
                provider: None,
                ask,
            };
            let chat = actions::new_chat(&store, settings.to_json(), Some(&context(run, run_id)))
                .map_err(failed)?;
            list(run, &chat)?;
            chat
        }
    };
    actions::send(&store, &chat, brief).map_err(failed)?;
    host_now(state)?;
    Ok(chat)
}

/// A chat of a job a run started (start_job), as the readers of the job's results see it: busy while
/// a turn runs, waits on the user, or a message waits, and while the session that ran a turn hasn't
/// yet collected what it made (Asks::closed); once not busy, how its last turn ended and its last
/// answer.
pub struct JobChat {
    pub id: ChatId,
    pub settings: Settings,
    pub status: Status,
    pub busy: bool,
    pub ended: Option<(EndReason, Option<String>)>,
    pub answer: Option<String>,
}

/// The file in a job chat's folder that names the host process whose session will collect what the
/// turn made (Asks::closed), from the moment its session opens until it closed; a process that is
/// gone, as one that crashed, collects nothing, so the job reads as ended.
const COLLECTING: &str = "wooper-collecting";

/// The run's chats of jobs, oldest first.
pub fn jobs(state: &Path, run: &Path) -> Vec<JobChat> {
    let ids = chats_of(run);
    if ids.is_empty() {
        return Vec::new();
    }
    let Ok(store) = store(state) else {
        return Vec::new();
    };
    ids.into_iter()
        .filter_map(|id| {
            let stored = store.read(&id).ok()?;
            let settings = Settings::of(&stored.head.settings)?;
            if settings.kind == Kind::Ask {
                return None;
            }
            let chat = actions::read(&store, &id).ok()?;
            let collecting = fsx::read_text(&store.folder(&id).join(COLLECTING))
                .and_then(|pid| pid.trim().parse::<i64>().ok())
                .is_some_and(crate::fixing::alive);
            let busy = chat.status != Status::Idle || collecting;
            let ended = (!busy)
                .then(|| {
                    chat.items.iter().rev().find_map(|item| match item {
                        Item::Ended { reason, error, .. } => Some((*reason, error.clone())),
                        _ => None,
                    })
                })
                .flatten();
            let answer = chat.items.iter().rev().find_map(|item| match item {
                Item::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            });
            Some(JobChat {
                id,
                settings,
                status: chat.status,
                busy,
                ended,
                answer,
            })
        })
        .collect()
}

/// Prints what an action did to chat: with wait, the answer once the turn the action started ends,
/// failing when it failed or stopped; else the chat's id, or with as_json the chat.
fn told(store: &FileStore, chat: &ChatId, wait: bool, as_json: bool) -> Result<()> {
    if wait {
        return waited(store, chat, as_json);
    }
    if as_json {
        println!(
            "{}",
            fsx::pretty(&json!({"chat": chat.as_str(), "state": read(store, chat)?}))
        );
    } else {
        println!("chat {chat}: wooper show <run-id> --asks shows its answer as it comes");
    }
    Ok(())
}

/// The chat in format 1, as JSON.
fn read(store: &FileStore, chat: &ChatId) -> Result<Value> {
    let chat = actions::read(store, chat).map_err(failed)?;
    Ok(serde_json::to_value(chat).expect("a chat encodes"))
}

/// Waits until the turn of the chat's last message ends, and prints its answer, the agent's last
/// message, or the chat with as_json. A turn that failed or was stopped fails with why, and one that
/// waits on the user's answer fails saying so. wooper run's host, or the one host_now started,
/// runs the turn.
fn waited(store: &FileStore, chat: &ChatId, as_json: bool) -> Result<()> {
    let sent = actions::read(store, chat).map_err(failed)?.items.len();
    loop {
        crate::proc::check()?;
        let now = actions::read(store, chat).map_err(failed)?;
        if now.status == Status::NeedsYou {
            return Err(die(format!(
                "chat {chat}'s turn waits on your answer to what its agent asks: wooper show <run-id> --asks lists it, and wooper approval <run-id> <request> <option> --chat {chat} answers it"
            )));
        }
        let ended = (now.status == Status::Idle)
            .then(|| {
                now.items[sent.min(now.items.len())..]
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        Item::Ended { reason, error, .. } => Some((*reason, error.clone())),
                        _ => None,
                    })
            })
            .flatten()
            // A message stopped before its turn started ends with no ended item.
            .or_else(|| {
                (now.status == Status::Idle && now.items.len() > sent)
                    .then_some((EndReason::Interrupted, None))
            });
        if let Some((reason, error)) = ended {
            let answer = now.items.iter().rev().find_map(|item| match item {
                Item::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            });
            if as_json {
                println!(
                    "{}",
                    fsx::pretty(&json!({"chat": chat.as_str(), "state": now}))
                );
            }
            return match reason {
                EndReason::Completed => {
                    if !as_json {
                        println!("{}", answer.unwrap_or_default());
                    }
                    Ok(())
                }
                EndReason::Interrupted => Err(die(format!("chat {chat}'s turn was stopped"))),
                _ => Err(die(format!(
                    "chat {chat}'s turn failed: {}",
                    error.unwrap_or_else(|| "the agent gave no reason".into())
                ))),
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// wooper ask <run-id> --chat <id> …: what the user does to a conversation (the module's list).
pub fn command(state: &Path, run_id: &str, args: &[String]) -> Result<()> {
    let usage = || {
        die(
            "usage: wooper ask <run-id> --chat <id> (<message> [--wait] | --stop | --steer <text> | --steer-queued <queued-id> | --queue-edit <queued-id> <text> | --queue-remove <queued-id> | --queue-resume) [--json]",
        )
    };
    let run = crate::status::run_dir(state, run_id, "wooper-ask")?;
    let (mut chat, mut rest, mut wait, mut as_json) = (None, Vec::new(), false, false);
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        match arg.as_str() {
            "--chat" => chat = Some(words.next().ok_or_else(usage)?.clone()),
            "--wait" => wait = true,
            "--json" => as_json = true,
            _ => rest.push(arg.clone()),
        }
    }
    let chat: ChatId = chat
        .ok_or_else(usage)?
        .parse()
        .map_err(|e: eevee_chat::Error| die(e.message))?;
    if !chats_of(&run).contains(&chat) {
        return Err(die(format!("review {run_id} has no chat {chat}")));
    }
    let store = store(state)?;
    let done = match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--stop"] => actions::stop(&store, &chat),
        ["--steer", text] => actions::steer(&store, &chat, Steer::Text(text.to_string())),
        ["--steer-queued", id] => actions::steer(&store, &chat, Steer::Queued(id.to_string())),
        ["--queue-edit", id, text] => actions::queue_edit(&store, &chat, id, text),
        ["--queue-remove", id] => actions::queue_remove(&store, &chat, id),
        ["--queue-resume"] => actions::queue_resume(&store, &chat),
        [message] if !message.starts_with("--") => actions::send(&store, &chat, message),
        _ => return Err(usage()),
    };
    done.map_err(failed)?;
    host_now(state)?;
    let sent = matches!(&rest[..], [message] if !message.starts_with("--"));
    told(&store, &chat, wait && sent, as_json)
}

/// The review's chats for wooper show --asks: each with its settings, context, and a window of the
/// chat in format 1 (eevee-chat's ChatWindow: `items` holds only `window`'s, with `first_seq`,
/// `has_older`, `has_newer`, and `total`), oldest first; with `only`, that chat alone. A chat the
/// store no longer has is left out. An Ask conversation whose window leaves out its first item also
/// gets `first_message`, the question it started with, which names it in Other conversations.
/// `values` are the config's, which give a chat from before choices its effort (choice_of) and a
/// job whose session hasn't yet opened its level (ran_as).
pub fn show(
    state: &Path,
    run: &Path,
    window: &Window,
    only: Option<&str>,
    values: &Object,
) -> Vec<Value> {
    let ids = chats_of(run);
    if ids.is_empty() {
        return Vec::new();
    }
    let Ok(store) = store(state) else {
        return Vec::new();
    };
    ids.iter()
        .filter(|id| only.is_none_or(|only| id.as_str() == only))
        .filter_map(|id| {
            let stored = store.read(id).ok()?;
            let chat = actions::read_window(&store, id, *window).ok()?;
            let mut shown = stored.head.settings.clone();
            shown["id"] = json!(id.as_str());
            shown["context"] = json!(stored.head.context);
            let settings = Settings::of(&stored.head.settings);
            if let Some(choice) = choice_of(&stored.head.settings, values) {
                shown["choice"] = json!(choice);
            }
            if let Some(settings) = &settings {
                let (level, place) = ran_as(&store, id, settings, values);
                shown["level"] = json!(level);
                shown["place"] = json!(place);
            }
            let asks = settings.is_some_and(|s| s.kind == Kind::Ask);
            if asks && chat.has_older {
                let first = actions::read_window(
                    &store,
                    id,
                    Window {
                        before: Some(1),
                        after: None,
                        limit: 1,
                    },
                )
                .ok()?;
                if let Some(Item::User { text, .. }) = first.chat.items.first() {
                    shown["first_message"] = json!(text);
                }
            }
            shown["chat"] = serde_json::to_value(chat).ok()?;
            Some(shown)
        })
        .collect()
}

/// The folder of the AIs' model lists (eevee_chat::choices), `$XDG_CACHE_HOME/wooper/model-choices`
/// (default ~/.cache), which ask-choices fills and choose checks a choice against.
fn lists() -> PathBuf {
    crate::config::xdg_dir("XDG_CACHE_HOME", ".cache").join("model-choices")
}

/// wooper ask-choices [--refresh] <ai>: the models and efforts ai (claude, codex, or devin) offers,
/// as eevee-chat lists them from its CLI and keeps them in lists(); with refresh, read from the CLI
/// now, as the page asks once a list it got is stale.
pub fn choices(ai: &str, refresh: bool) -> Result<Choices> {
    let ai: Ai = ai.parse().map_err(failed)?;
    actions::choices(&lists(), ai, refresh).map_err(failed)
}

/// The file in a review's asks folder holding the choice its new Ask conversations start with
/// (next_choice), which ask-choose writes, with --chat or without, as Trubbish's chat-choose does.
const NEXT_CHOICE: &str = "asks/choice.json";

/// The effort Wooper runs ai's asks at in the config's values, [agents.<ai>] effort else medium, as
/// a choice names it; None for Devin, whose model's id carries its effort.
fn wooper_effort(values: &Object, ai: Ai) -> Option<String> {
    (ai != Ai::Devin).then(|| config::effort(values, ai.name()))
}

/// The choice a new Ask conversation about the review in run starts with: the one the user chose
/// for it last (choose), else [jobs] ask's AI in the config's values on its ask_model at Wooper's
/// effort (wooper_effort), named so the page's picker checks the model and effort it runs; None
/// when neither names an AI eevee-chat knows.
pub fn next_choice(run: &Path, values: &Object) -> Option<Choice> {
    fsx::read_json(&run.join(NEXT_CHOICE))
        .and_then(|value| serde_json::from_value(value).ok())
        .or_else(|| {
            let agent = config::job_agent(values, "ask");
            let ai = agent.parse().ok()?;
            Some(Choice {
                ai,
                model: config::ask_model(values, &agent),
                effort: wooper_effort(values, ai),
                context_budget: None,
            })
        })
}

/// Each AI's ask model in the config's values (config::ask_model), which a conversation that
/// chooses no model runs on and the page's picker names as its Default; an AI whose settings name
/// none is left out.
pub fn ask_models(values: &Object) -> BTreeMap<&'static str, String> {
    [Ai::Claude, Ai::Codex, Ai::Devin]
        .into_iter()
        .filter_map(|ai| Some((ai.name(), config::ask_model(values, ai.name())?)))
        .collect()
}

/// Why no chat can run choice, before eevee-chat's own refusal at its next turn: an effort on
/// Devin, whose model names it, a budget the AI doesn't take, or, once lists() keeps the AI's list,
/// a model or effort it doesn't offer.
fn unrunnable(choice: &Choice) -> Option<String> {
    if choice.ai == Ai::Devin && choice.effort.is_some() {
        return Some("devin takes no effort of its own; its model's id carries it".into());
    }
    choice
        .context_budget
        .and_then(|tokens| eevee_chat::choice::check_budget(choice.ai, tokens))
        .or_else(|| {
            eevee_chat::choices::cached(choice.ai, &lists())
                .and_then(|list| choice.unoffered(&list))
        })
}

/// wooper ask-choose <run-id> [--chat <id>] <choice>, the choice as JSON such as
/// `{"ai": "devin", "model": "claude-opus-5-5-medium-fast", "context_budget": 500000}`: with chat,
/// the Ask conversation's model, effort, and context budget (the size at which its agent compacts
/// the conversation), which its next message runs with (eevee_chat::actions::choose), returned as
/// show prints the chat; either way the choice the review's new conversations start with
/// (next_choice), as Trubbish's chat-choose does, which without a chat returns
/// `{"run_id", "next_choice"}`. Refused for a chat of a job, a swarm
/// agent's, a capture's, or the fix agent's, which keeps the model its job started with; for
/// another AI than the chat's, which takes a new conversation; for a model or effort the AI's kept
/// list doesn't offer; and for a budget the AI doesn't take. The level the conversation runs at
/// doesn't change: it is the ask's (AGENTS.md, "Why `ask` has no confirmation"). A chat from before
/// Wooper recorded its `ai` runs on its `agent`, which takes the choice and is recorded as its `ai`.
pub fn choose(
    state: &Path,
    run_id: &str,
    chat: Option<&str>,
    choice: &str,
    values: &Object,
) -> Result<Value> {
    let choice: Choice = serde_json::from_str(choice).map_err(|e| {
        die(format!(
            "{choice} isn't a choice of AI, model, effort, and context budget: {e}"
        ))
    })?;
    let run = crate::status::run_dir(state, run_id, "wooper-ask")?;
    let Some(chat) = chat else {
        if let Some(why) = unrunnable(&choice) {
            return Err(die(format!("nothing chosen: {why}")));
        }
        remember(&run, &choice)?;
        return Ok(json!({"run_id": run_id, "next_choice": choice}));
    };
    let chat: ChatId = chat.parse().map_err(failed)?;
    if !chats_of(&run).contains(&chat) {
        return Err(die(format!("review {run_id} has no chat {chat}")));
    }
    let store = store(state)?;
    let head = store.read(&chat).map_err(failed)?.head.settings;
    let settings = Settings::of(&head)
        .ok_or_else(|| die(format!("chat {chat}'s settings name no review or AI")))?;
    let job = match &settings.kind {
        Kind::Ask => None,
        Kind::Swarm { angle } => Some(format!("swarm agent {angle}'s")),
        Kind::Capture { n } => Some(format!("capture {n}'s")),
        Kind::Fixes => Some("the fix agent's".to_string()),
    };
    if let Some(job) = job {
        return Err(die(format!(
            "nothing chosen: chat {chat} is {job}, which keeps the model its job started with"
        )));
    }
    // A chat from before Wooper recorded its AI as `ai` runs on the agent Wooper started it on, so
    // eevee-chat records that AI with the choice; a choice of another is refused here, since
    // eevee-chat takes any AI for settings that name none.
    if head.get("ai").is_none() {
        let runs: Ai = settings.agent.parse().map_err(|_| {
            die(format!(
                "nothing chosen: chat {chat} runs on {}, which Wooper can't choose a model of",
                settings.agent
            ))
        })?;
        if runs != choice.ai {
            return Err(die(format!(
                "nothing chosen: chat {chat} runs on {}; start a new chat to run {}",
                settings.agent,
                choice.ai.name()
            )));
        }
    }
    actions::choose(&store, &chat, choice.clone(), &lists()).map_err(failed)?;
    remember(&run, &choice)?;
    show(
        state,
        &run,
        &Window::newest(eevee_chat::store::WINDOW_DEFAULT),
        Some(chat.as_str()),
        values,
    )
    .pop()
    .ok_or_else(|| die(format!("review {run_id} has no chat {chat}")))
}

/// Records `choice` as the one the review's next new Ask conversation starts with (next_choice).
fn remember(run: &Path, choice: &Choice) -> Result<()> {
    let _held = crate::lock::folder(run)?;
    let path = run.join(NEXT_CHOICE);
    fs::create_dir_all(path.parent().expect("a folder"))?;
    eevee_os::fs::write_atomic(&path, fsx::pretty(&json!(choice)).as_bytes(), 0o600)?;
    Ok(())
}

/// The AI, model, effort, and context budget a chat's settings choose (eevee_chat::choice); a chat
/// from before Wooper kept them names its AI as `agent` alone, and its job's model, and runs at the
/// effort the config's values give its AI (wooper_effort). A chat whose settings name `ai` runs at
/// its own effort, so when its choice doesn't read, its AI and model come without one.
fn choice_of(settings: &Value, values: &Object) -> Option<Choice> {
    if let Ok(Some(choice)) = Choice::of(settings) {
        return Some(choice);
    }
    let chosen = settings.get("ai").is_some();
    let settings = Settings::of(settings)?;
    let ai = settings.agent.parse().ok()?;
    Some(Choice {
        ai,
        model: settings.model,
        effort: if chosen {
            None
        } else {
            wooper_effort(values, ai)
        },
        context_budget: None,
    })
}

/// The file in a chat's folder saying how its last session ran, `{"level", "place"}`, which
/// Asks::open writes as each session opens (ran_as).
const RAN: &str = "wooper-ran.json";

/// How a chat runs, as show reports it: the level its agent runs at, as eevee names it (auto,
/// ask, or full), and where, mac or provider. As its last session opened (RAN), or, before one
/// has, as it will: a question on its review's provider at full, else on this Mac at auto
/// (agent::once::ask_level); a capture on this Mac at auto; the fix agent there at fixes_level;
/// and a swarm agent on the provider of `[wooper] swarm` at its AI's review_level, else on this
/// Mac at auto.
fn ran_as(
    store: &FileStore,
    chat: &ChatId,
    settings: &Settings,
    values: &Object,
) -> (String, &'static str) {
    let ran = fsx::read_json(&store.folder(chat).join(RAN)).unwrap_or_default();
    if let Some(level) = ran["level"].as_str() {
        let place = match ran["place"].as_str() {
            Some("provider") => "provider",
            _ => "mac",
        };
        return (level.to_string(), place);
    }
    let (level, place) = match &settings.kind {
        Kind::Ask if settings.provider.is_some() => ("full", "provider"),
        Kind::Ask | Kind::Capture { .. } => ("auto", "mac"),
        Kind::Fixes => (config::fixes_level(values, &settings.agent).name(), "mac"),
        Kind::Swarm { .. } => match crate::config::provider_for("swarm") {
            Ok(Some(_)) => (
                config::review_level(values, &settings.agent).name(),
                "provider",
            ),
            _ => ("auto", "mac"),
        },
    };
    (level.to_string(), place)
}

/// Records how chat's session that opened with spec runs (RAN), on provider or this Mac.
fn record_ran(store: &FileStore, chat: &ChatId, spec: &eevee::spec::RunSpec, provider: bool) {
    let ran = json!({
        "level": spec.profile.level.name(),
        "place": if provider { "provider" } else { "mac" },
    });
    let _ = eevee_os::fs::write_atomic(
        &store.folder(chat).join(RAN),
        fsx::pretty(&ran).as_bytes(),
        0o600,
    );
}

/// What a chat's open session holds while a turn may run: its checkout folder on this Mac, or its
/// use of its provider (dropping it ends the use: swarm_place::Agent), and its GitHub reader and
/// the folder of its tools, with the place's staging.
struct Equipment {
    workspace: Option<crate::ask_workspace::Workspace>,
    place: Option<crate::swarm_place::Agent>,
    /// What a capture's or the fix agent's session collects as it closes.
    collects: Option<Collects>,
    _kept: crate::agent::chat::Kept,
    _staging: Option<tempfile::TempDir>,
}

/// A job's session that collects what its agent made as it closes (Asks::closed): the review's run
/// folder and ID, the job, and the chat's COLLECTING file, which the session wrote as it opened.
struct Collects {
    run: PathBuf,
    run_id: String,
    kind: Kind,
    marker: PathBuf,
}

/// Wooper's Ask conversations, as eevee-chat's host runs them: each session opens with equip's
/// spec and Wooper's tools, and closes once its turn ends, letting its folder and reader go; or,
/// about a review that ran on a provider, with equip_on's, kept until it sits idle.
struct Asks {
    state: PathBuf,
    store: FileStore,
    tools: ToolServer,
    /// Each chat's equipment while its session is open.
    equipped: Mutex<HashMap<ChatId, Equipment>>,
}

impl Product for Asks {
    /// On the provider the chat's settings name, while it can still run there (ask_place::on),
    /// equip_on's plan; else equip's spec, with Wooper's tools, kept only while a turn runs, as
    /// an ask held its folder only while it ran, saying why it no longer runs on the provider.
    fn open(&self, opening: &Opening) -> std::result::Result<Plan, String> {
        // A session that opens again, after its resume failed, drops what it held before, its
        // folder's lock or its use of the provider among it, so it can take them again.
        let held = self
            .equipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(opening.chat);
        drop(held);
        let settings = Settings::of(opening.settings)
            .ok_or_else(|| "the chat's settings name no review or AI".to_string())?;
        let mut wooper = Wooper::load().map_err(said)?;
        // A job runs on the model and time limit it started with, which its chat keeps; a question
        // on the model the user chose for it (choose), whose effort and context budget the spec
        // takes too (choice::apply).
        if let Some(model) = &settings.model {
            wooper.set_agent_setting(&settings.agent, "ask_model", model);
        }
        if let Some(minutes) = settings.minutes {
            wooper.limits.ask = minutes;
        }
        let run =
            crate::status::run_dir(&self.state, &settings.run_id, "wooper-ask").map_err(said)?;
        let mut away = None;
        let chosen = match (&settings.kind, &settings.provider) {
            (Kind::Ask, Some(name)) => {
                let place =
                    crate::ask_place::on(&wooper, &run, name, opening.resuming).map_err(said)?;
                away = place.why_here;
                place.provider
            }
            (Kind::Swarm { .. }, _) => {
                crate::swarm_place::place(&wooper, &run, &settings.agent).map_err(said)?
            }
            _ => None,
        };
        let on_provider = chosen.is_some();
        let mut plan = match chosen {
            Some(chosen) => {
                let (plan, equipment) = self.equip_on(&wooper, &run, &settings, chosen, opening)?;
                self.hold(opening.chat, equipment);
                plan
            }
            None => {
                let (spec, equipment) =
                    equip(&self.store, opening.chat, &wooper, &run, &settings).map_err(said)?;
                self.hold(opening.chat, equipment);
                let mut plan = Plan::new(spec);
                plan.tools = vec![self.tools.clone()];
                plan.keep = Keep::UntilTurnEnds;
                plan.notes = away.into_iter().collect();
                plan
            }
        };
        // The choice changes the AI's model, effort, and budget only, never the level the ask's
        // place gives it (AGENTS.md, "Why `ask` has no confirmation").
        eevee_chat::choice::apply(opening.settings, &mut plan.spec)?;
        if settings.kind == Kind::Ask {
            plan.choices = Some(lists());
        }
        record_ran(&self.store, opening.chat, &plan.spec, on_provider);
        Ok(plan)
    }

    /// Lets the chat's folder go, which starts its IDLE time, after its teardown script when the
    /// user stopped the turn, as a stopped ask's did; and stops its reader. A turn past [ask]
    /// timeout_minutes ends failed, not stopped, so its folder's services stay, as a timed-out
    /// ask's did. On a provider the session, as the host dropped it, saved one last time and
    /// deleted its environment; the end of the chat's use deletes what of it the provider still
    /// lists and takes it out of the snapshot's users (swarm_place::Agent).
    ///
    /// A capture's session first moves the frames its agent saved into the capture's folder
    /// (capture::collect), and the fix agent's its fixes into the newest generation's
    /// (fixes::collect), however the session ended, and the fix agent lets the review slot it took go
    /// (fixing::ended); then the chat no longer reads as busy (jobs). What --print saved for the
    /// confirmations of the chat's requests goes too, as nothing waits on them any more
    /// (answer::forget_chat_shown).
    fn closed(&self, chat: &ChatId, why: Closed) {
        crate::answer::forget_chat_shown(&self.state, chat);
        let Some(mut held) = self
            .equipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(chat)
        else {
            return;
        };
        drop(held.place.take());
        if let (Some(collects), Some(workspace)) = (&held.collects, &held.workspace) {
            match collects.kind {
                Kind::Capture { n } => {
                    let into = crate::capture::folder(&collects.run, n);
                    if let Err(why) = crate::capture::collect(&workspace.head(), &into) {
                        eprintln!("wooper-ask: kept none of capture {n}'s frames: {why}");
                    }
                }
                Kind::Fixes => {
                    if let Some(n) = crate::fixes::newest(&collects.run) {
                        crate::fixes::collect(&workspace.head(), &collects.run, n);
                    }
                }
                Kind::Ask | Kind::Swarm { .. } => {}
            }
        }
        if let Some(workspace) = held.workspace.take() {
            if why == Closed::Stopped
                && let Ok(wooper) = Wooper::load()
            {
                workspace.tear_down(&wooper);
            }
            workspace.done();
        }
        if let Some(collects) = held.collects.take() {
            if collects.kind == Kind::Fixes {
                crate::fixing::ended(&self.state, &collects.run_id, chat);
            }
            let _ = fs::remove_file(collects.marker);
        }
    }
}

/// What a chat on a provider was told, as its session opened again, about the edits it carries.
/// The user's note, then the agent's line, when the last save of its environment said why the
/// conversation's edits to the checkouts couldn't carry (env_place's `lost`).
const LOST: [&str; 2] = [
    "The conversation's edits to the checkouts from before its environment paused didn't carry, so this answer starts from the PR's head",
    "Your edits to the checkouts from before this conversation's environment paused didn't carry over, so the checkouts are at the PR's head again",
];
/// The same, once a save brings back a new mark that the edits no longer applied when an
/// environment of the conversation's started (env_place's `stale`).
const STALE: [&str; 2] = [
    "The conversation's earlier edits no longer applied to the review's checkouts when its environment last started again, so it went on from the PR's head.",
    "Your earlier edits to the checkouts no longer applied when this conversation's environment last started again, so you went on from the PR's head.",
];

/// When this Mac's Whooper data moved to Wooper's names (scripts/rename-from-whooper), 2026-12-25
/// 05:30:30 UTC. A conversation's session saved on a provider before then started with Whooper's
/// instructions, which a resumed Devin or Codex session keeps: they name the review's run directory
/// /whooper/run and the read command whooper-ask-read, which an environment now has at
/// env_place::RUN_AT and as ask-read. Its next message tells the agent so (RENAMED). Remove both
/// once no chat holds a session saved before then: 3 did on 2026-12-25, saved on 2026-12-18 and
/// 2026-12-21. As a time since the Unix epoch.
const RENAMED_AT: Duration = Duration::from_secs(1_798_176_630);

/// What the agent of a session saved before RENAMED_AT reads before its next message.
fn renamed_note() -> String {
    format!(
        "Whooper was renamed Wooper since this conversation started: the review's run directory is now {}, and the GitHub read command is ask-read; paths under /whooper no longer exist.",
        crate::review::env_place::RUN_AT
    )
}

/// Whether the session archive at state was saved before RENAMED_AT.
fn saved_before_rename(state: &Path) -> bool {
    fs::metadata(state)
        .and_then(|m| m.modified())
        .is_ok_and(|saved| {
            saved
                .duration_since(SystemTime::UNIX_EPOCH)
                .is_ok_and(|d| d < RENAMED_AT)
        })
}

impl Asks {
    fn hold(&self, chat: &ChatId, equipment: Equipment) {
        self.equipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(chat.clone(), equipment);
    }

    /// The plan of the chat's session on chosen, the provider its review ran on, as an ask there
    /// ran (src/ask_place.rs): from the review's snapshot, or one set up again, saying so as it goes
    /// (Opening::progress), with what it carries kept in the chat's folder, `provider/`: the session
    /// archive, which a resume restores, and the checkouts' patches (env_place::Carry). Kept open
    /// for [ask] provider_idle_minutes after its last turn, and closed by a stop, either of which
    /// saves it and deletes its environment. A resume the provider failed or ran out of time for
    /// fails only this message, the session kept for the next; any other starts a new session,
    /// without the conversation's saved session.
    fn equip_on(
        &self,
        wooper: &Wooper,
        run: &Path,
        settings: &Settings,
        chosen: crate::config::ReviewPlace,
        opening: &Opening,
    ) -> std::result::Result<(Plan, Equipment), String> {
        let name = chosen.provider.name.clone();
        if let Some(e) = opening.resume_failed
            && matches!(
                e.kind,
                eevee::error::Kind::Sandbox(_) | eevee::error::Kind::Timeout
            )
        {
            return Err(format!(
                "provider {name} couldn't start the conversation's environment again, which your next message tries again: {}",
                e.message.trim()
            ));
        }
        let io = |e: std::io::Error| e.to_string();
        let n = settings
            .ask
            .ok_or("the chat's settings name no ask number for its environments")?;
        let folder = self.store.folder(opening.chat);
        let kept = folder.join("provider");
        let saved = kept.join("workspace");
        fs::create_dir_all(&saved).map_err(io)?;
        let state = kept.join("state.tar.gz");
        let carry = crate::review::env_place::Carry {
            restore: opening.resuming && opening.resume_failed.is_none() && state.is_file(),
            state,
            saved: saved.clone(),
        };
        let restore = carry.restore;
        let renamed = restore && saved_before_rename(&carry.state);
        (opening.progress)(&format!("Starting an environment on provider {name}"));
        let staging = tempfile::tempdir().map_err(io)?;
        let limit = Duration::from_secs_f64(wooper.limits.ask * 60.0);
        let work = staging.path().join("place");
        let deadline = std::time::Instant::now() + limit;
        let placed = match &settings.kind {
            // A swarm agent runs from the swarm's snapshot, which the first of them makes when
            // there is none, at its AI's review_level (agent::once::ask_level).
            Kind::Swarm { angle } => crate::swarm_place::start(
                wooper,
                chosen,
                &settings.agent,
                run,
                n,
                angle,
                &work,
                deadline,
                carry,
                opening.progress,
            ),
            _ => crate::swarm_place::start_ask(
                wooper,
                chosen,
                &settings.agent,
                run,
                n,
                &work,
                deadline,
                carry,
                opening.progress,
            ),
        }
        .map_err(said)?;
        // A stop of wooper run starts wooper clean --ask once the use ends, after the
        // session's last save, rather than as the stop comes, which would cut the save short.
        placed.reap_at_end();
        let section = crate::swarm_place::prompt_section(
            &placed.provider,
            placed.start,
            placed.setup_log,
            wooper.limits.provider_idle,
        );
        let instructions = instructions(wooper, settings, run, &section, false).map_err(said)?;
        let transcripts = folder.join("transcript");
        fs::create_dir_all(&transcripts).map_err(io)?;
        let (spec, reader) = crate::agent::chat::provider_spec(
            wooper,
            &settings.agent,
            &crate::agent::chat::ProviderAsk {
                run,
                instructions: &crate::swarm_place::shown(&instructions, run),
                files: &folder.join("files"),
                limit,
                transcripts: &transcripts,
                reads: folder.join("github-reads.jsonl"),
                step: &placed.step,
                workdir: &kept.join("start"),
            },
        )
        .map_err(said)?;
        let mut told: Vec<[String; 2]> = Vec::new();
        let read = |name: &str| fsx::read_text(&saved.join(name));
        if let Some(why) = read("lost").filter(|_| restore) {
            let why = why.trim().trim_end_matches('.').to_string();
            told.push(LOST.map(|line| format!("{line}: {why}.")));
        }
        // Each save of the environment whose start found the edits stale brings its mark back;
        // only a new one is told.
        let told_stale = kept.join("stale-told");
        if let Some(mark) = read("stale")
            && fsx::read_text(&told_stale).as_deref() != Some(mark.as_str())
        {
            let _ = eevee_os::fs::write_atomic(&told_stale, mark.as_bytes(), 0o600);
            told.push(STALE.map(str::to_string));
        }
        let mut plan = Plan::new(spec);
        plan.keep = Keep::UntilIdle(Duration::from_secs_f64(wooper.limits.provider_idle * 60.0));
        plan.close_on_stop = true;
        plan.notes = std::iter::once(format!(
            "Working in an environment on provider {name}, which stays while the conversation goes on."
        ))
        .chain(told.iter().map(|[user, _]| user.clone()))
        .collect();
        let agent_lines: Vec<String> = renamed
            .then(renamed_note)
            .into_iter()
            .chain(told.iter().map(|[_, agent]| agent.clone()))
            .collect();
        plan.agent_note = (!agent_lines.is_empty()).then(|| agent_lines.join(" "));
        let equipment = Equipment {
            workspace: None,
            place: Some(placed),
            collects: None,
            _kept: reader,
            _staging: Some(staging),
        };
        Ok((plan, equipment))
    }
}

/// What failed, as a chat's turn shows it: e's message without the command's name.
fn said(e: Exit) -> String {
    e.message
        .trim_start_matches("wooper-ask: ")
        .trim_start_matches("wooper-review: ")
        .to_string()
}

/// The host of the Ask conversations, on a thread of wooper run's own, until stop.
pub struct Host {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Host {
    /// Runs the store's chats.
    pub fn start(state: &Path) -> Host {
        let stop = Arc::new(AtomicBool::new(false));
        let state = state.to_path_buf();
        let flag = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            serve(&state, &flag);
        });
        Host {
            stop,
            thread: Some(thread),
        }
    }

    /// Interrupts every running turn, each of which ends with a note, and waits for the host.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

/// wooper run's host, which a restart in place and the end of wooper run stop (stop_host), a
/// signal's stop among them.
static HOST: Mutex<Option<Host>> = Mutex::new(None);

/// Starts wooper run's host of the Ask conversations.
pub fn start_host(state: &Path) {
    let mut host = HOST.lock().unwrap_or_else(|p| p.into_inner());
    if host.is_none() {
        *host = Some(Host::start(state));
    }
}

/// Stops wooper run's host, if it runs: each running turn ends with a note, its queue held, and
/// each chat's folder and reader go (Asks::closed).
pub fn stop_host() {
    let host = HOST.lock().unwrap_or_else(|p| p.into_inner()).take();
    drop(host);
}

/// The thread's body: runs the chats, CONCURRENCY at once, with Wooper's tools, once no command's
/// host serves them (host_now), until stop.
fn serve(state: &Path, stop: &AtomicBool) {
    if let Err(e) = serve_until(state, host::Until::Stopped, stop) {
        eprintln!("wooper-run: Ask conversations stopped: {}", e.message);
    }
}

/// Has the store's chats served now, as a command that just wrote to a chat must, since wooper run
/// may not run: starts `wooper chat-host` apart from this command (proc::spawn_apart), which serves
/// them until none has work, unless a host, wooper run's or another command's, serves them already
/// (eevee_chat::host::run with Until::Idle). It runs apart so that the command returns at once and a
/// stop of the command doesn't stop the turns; a command that waits for the answer reads the store
/// meanwhile (waited).
pub fn host_now(state: &Path) -> Result<()> {
    proc::spawn_apart(&["chat-host"], &state.join(HOST_LOG))?;
    Ok(())
}

/// The folder in Wooper's state that holds an empty file named by the process ID of each
/// `wooper chat-host` while it runs, so the Processes tab lists it as this state's
/// (src/processes.rs).
pub const HOSTS: &str = "chat-hosts";

/// wooper chat-host: serves the store's chats until none has work, or a signal stops it, unless
/// another process hosts them (host_now), which ends it at once.
pub fn chat_host() -> Result<()> {
    let state = Wooper::load()?.state;
    let stop = eevee_os::signals::catch();
    let mine = state.join(HOSTS).join(std::process::id().to_string());
    fs::create_dir_all(state.join(HOSTS))?;
    // Those a SIGKILL left.
    for left in fsx::entries(&state.join(HOSTS)) {
        if fsx::name_of(&left)
            .parse::<i64>()
            .is_ok_and(|pid| !crate::fixing::alive(pid))
        {
            let _ = fs::remove_file(left);
        }
    }
    fs::write(&mine, "")?;
    let served = serve_until(&state, host::Until::Idle, stop);
    let _ = fs::remove_file(&mine);
    served.map(|_| ())
}

/// Serves the store's chats, CONCURRENCY at once, with Wooper's tools, for as long as until says,
/// once this process holds the store's host lock (eevee_chat::host::run).
fn serve_until(state: &Path, until: host::Until, stop: &AtomicBool) -> Result<host::Hosted> {
    let store = store(state)?;
    let asks = Asks {
        state: state.to_path_buf(),
        store: store.clone(),
        tools: ToolServer {
            name: SERVER.into(),
            command: vec![
                fsx::me().map_or_else(|_| "wooper".into(), |me| me.display().to_string()),
                "mcp".into(),
                "--state".into(),
                state.display().to_string(),
            ],
        },
        equipped: Mutex::default(),
    };
    let config = eevee_chat::Host {
        concurrency: CONCURRENCY,
        ..eevee_chat::Host::default()
    };
    host::run(&store, &asks, &config, until, stop).map_err(failed)
}

/// The spec of chat's session on this Mac, with settings, and what it holds while it lives: takes
/// the conversation's checkout folder, a question's from the asks' folders and a job's from the
/// swarm's, the fix agent's with its fixes committed again when the folder is fresh, writes the
/// review's instructions, and starts its run's tools and GitHub reader. A capture's or the fix
/// agent's also writes COLLECTING, so the job reads as busy until its session collected.
fn equip(
    store: &FileStore,
    chat: &ChatId,
    wooper: &Wooper,
    run: &Path,
    settings: &Settings,
) -> Result<(eevee::spec::RunSpec, Equipment)> {
    let state = &wooper.state;
    let fix = settings.kind == Kind::Fixes;
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let pool = match settings.kind {
        Kind::Ask => crate::ask_workspace::Pool::Ask,
        _ => crate::ask_workspace::Pool::Swarm,
    };
    let taken = match (text("repo"), text("head_sha"), text("merge_base")) {
        (Some(repo), Some(head), Some(base)) => crate::ask_workspace::take(
            wooper,
            repo,
            run,
            &settings.run_id,
            &format!("chat-{chat}"),
            head,
            base,
            pool,
            // A review may have handed its checkout to the fix generation it started.
            fix.then(|| crate::fixes::newest(run)).flatten(),
        )
        .map(|mut workspace| {
            // The fix agent finds its fix commits in a folder checked out afresh too.
            if fix {
                workspace.restore_fixes(run);
            }
            workspace
        })
        .map_err(|e| {
            let message = e.message.trim_start_matches("wooper: ").trim();
            if message.is_empty() {
                format!("git could not check out {head} and {base}")
            } else {
                message.to_string()
            }
        }),
        _ => Err("the review's run.json names no repo, head, or merge base".into()),
    };
    crate::proc::check()?;
    let has_setup = text("repo")
        .and_then(|repo| wooper.repo(repo).ok())
        .is_some_and(|r| r.setup.is_some());
    let section = crate::ask_workspace::prompt_section(&taken, has_setup);
    let instructions = instructions(wooper, settings, run, &section, true)?;
    let workspace = taken.ok();
    let folder = store.folder(chat);
    let scratch = folder.join("tmp");
    fs::create_dir_all(&scratch)?;
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ("WOOPER_RUN".into(), run.display().to_string()),
        ("TMPDIR".into(), scratch.display().to_string()),
        ("GOCACHE".into(), wooper.go_cache().display().to_string()),
    ];
    if let Some(w) = &workspace {
        env.push((
            crate::ask_workspace::ENV.into(),
            w.folder.display().to_string(),
        ));
    }
    let transcripts = folder.join("transcript");
    fs::create_dir_all(&transcripts)?;
    let (mut spec, kept) = crate::agent::chat::spec(
        wooper,
        &settings.agent,
        &crate::agent::chat::ChatAsk {
            run,
            workspace: workspace.as_ref().map(|w| w.folder.as_path()),
            instructions: &instructions,
            files: &folder.join("files"),
            env: &env,
            limit: Duration::from_secs_f64(wooper.limits.ask * 60.0),
            transcripts: &transcripts,
            reads: folder.join("github-reads.jsonl"),
            fix,
        },
    )?;
    keep_out_of_state(&mut spec, &state.join("chats"));
    crate::fsx::write_private(&folder.join(READER), &kept.reader())?;
    let collects = match settings.kind {
        Kind::Capture { .. } | Kind::Fixes => {
            let marker = folder.join(COLLECTING);
            eevee_os::fs::write_atomic(&marker, std::process::id().to_string().as_bytes(), 0o600)?;
            Some(Collects {
                run: run.to_path_buf(),
                run_id: settings.run_id.clone(),
                kind: settings.kind.clone(),
                marker,
            })
        }
        Kind::Ask | Kind::Swarm { .. } => None,
    };
    Ok((
        spec,
        Equipment {
            workspace,
            place: None,
            collects,
            _kept: kept,
            _staging: None,
        },
    ))
}

/// Denies the agent's file tools Wooper's chats folder, where its approvals and their answers
/// wait, as deny.rs denies a review's agent Wooper's state: an agent that could write an answer
/// could approve its own call. Codex has no rules by path; its sandbox keeps its writes out.
fn keep_out_of_state(spec: &mut eevee::spec::RunSpec, chats: &Path) {
    let chats = chats.display();
    match &mut spec.agent {
        eevee::spec::Agent::Claude { options, .. } => {
            for tool in ["Edit", "Write"] {
                options
                    .disallowed_tools
                    .push(format!("{tool}(/{chats}/**)"));
            }
        }
        eevee::spec::Agent::Devin { options, .. } => {
            options.reject.push(format!("Write({chats}/**)"));
        }
        _ => {}
    }
}

/// The instructions a chat's session starts with: an ask's prompt (prompts/ask.md and the review's
/// record, the finding and the quote the conversation is about, and the drafts), then its workspace
/// section, and the PR's stack, without the question, which comes as the user's message; with
/// tools, what Wooper's own tools read (src/ask_tools.rs), which a session on a provider has none
/// of, reading GitHub with ask-read alone.
fn instructions(
    wooper: &Wooper,
    settings: &Settings,
    run: &Path,
    section: &str,
    tools: bool,
) -> Result<String> {
    let context = crate::prompt::AskContext {
        finding: settings.finding.as_deref(),
        quote: settings.quote.as_deref(),
        from: settings.from.as_deref(),
    };
    let asked = crate::prompt::ask(wooper, &settings.agent, run, "", &context)?;
    let asked = asked
        .strip_suffix("\n## The question\n\n\n")
        .unwrap_or(&asked);
    let tools = match tools {
        true => {
            " Wooper's own tools read GitHub for you too, without asking: `github_read` runs what `ask-read github` runs, `pr_checkout` what `ask-read pr` does, and `git_read` what `ask-read git` runs."
        }
        false => "",
    };
    Ok(format!(
        "{asked}{section}{}\n## This conversation\n\nThe user's questions about this review come as their messages, one at a time, each a follow-up of the ones before; answer each as the steps above say, in Markdown. Your workspace keeps your changes between them. The user may edit draft comments between messages: read drafts.json again before you rely on a draft's text.{tools}\n",
        crate::prompt::ask_stack(run),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session saved before the rename gets the note; one saved since, or none saved, doesn't.
    #[test]
    fn only_a_session_saved_before_the_rename_is_told_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state.tar.gz");
        assert!(!saved_before_rename(&state), "no archive");
        fs::write(&state, b"x").unwrap();
        let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        let file = fs::File::options().write(true).open(&state).unwrap();
        // 2026-12-21 05:30:30 UTC, as the newest real one was saved that day.
        file.set_modified(at(1_798_176_630 - 4 * 86_400)).unwrap();
        assert!(saved_before_rename(&state));
        file.set_modified(at(1_798_176_629)).unwrap();
        assert!(saved_before_rename(&state), "a second before");
        file.set_modified(at(1_798_176_630)).unwrap();
        assert!(!saved_before_rename(&state), "at the rename");
        assert!(renamed_note().contains("/wooper/run"));
    }

    const RUN_ID: &str = "20310727T010246Z-12";

    /// A state folder with the review RUN_ID and a chat of kind in it, and the chat's id.
    fn chat_of(state: &Path, kind: Kind) -> ChatId {
        let run = state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        let settings = Settings {
            run_id: RUN_ID.into(),
            agent: "claude".into(),
            kind,
            model: None,
            effort: None,
            context_budget: None,
            minutes: None,
            quote: None,
            from: None,
            finding: None,
            started_at: String::new(),
            provider: None,
            ask: None,
        };
        let chat = actions::new_chat(&store(state).unwrap(), settings.to_json(), None).unwrap();
        list(&run, &chat).unwrap();
        chat
    }

    #[test]
    fn ask_choose_refuses_a_swarm_capture_or_fix_chat() {
        let state = tempfile::tempdir().unwrap();
        let sonnet = r#"{"ai": "claude", "model": "sonnet"}"#;
        for (kind, said) in [
            (
                Kind::Swarm {
                    angle: "races".into(),
                },
                "swarm agent races's",
            ),
            (Kind::Capture { n: 2 }, "capture 2's"),
            (Kind::Fixes, "the fix agent's"),
        ] {
            let chat = chat_of(state.path(), kind);
            let refused = choose(
                state.path(),
                RUN_ID,
                Some(chat.as_str()),
                sonnet,
                &Object::new(),
            )
            .unwrap_err();
            assert!(refused.message.contains(said), "{}", refused.message);
            assert!(
                refused
                    .message
                    .contains("keeps the model its job started with"),
                "{}",
                refused.message
            );
            // The job's chat keeps its settings.
            let head = store(state.path()).unwrap().read(&chat).unwrap().head;
            assert_eq!(head.settings["model"], Value::Null);
        }
        // A question's chat takes it.
        let ask = chat_of(state.path(), Kind::Ask);
        let shown = choose(
            state.path(),
            RUN_ID,
            Some(ask.as_str()),
            sonnet,
            &Object::new(),
        )
        .unwrap();
        assert_eq!(shown["choice"], json!({"ai": "claude", "model": "sonnet"}));
    }

    #[test]
    fn a_chats_settings_hold_its_choice_beside_its_agent() {
        let mut settings = Settings::of(&json!({"run_id": RUN_ID, "agent": "codex"})).unwrap();
        assert_eq!(
            choice_of(&settings.to_json(), &Object::new()),
            Some(Choice {
                ai: Ai::Codex,
                model: None,
                effort: None,
                context_budget: None,
            })
        );
        settings.model = Some("gpt-5.5".into());
        settings.effort = Some("high".into());
        settings.context_budget = Some(300_000);
        let value = settings.to_json();
        assert_eq!(value["ai"], "codex");
        assert_eq!(Settings::of(&value), Some(settings));
        assert_eq!(
            json!(choice_of(&value, &Object::new())),
            json!({"ai": "codex", "model": "gpt-5.5", "effort": "high", "context_budget": 300_000})
        );
        // A chat from before Wooper kept a choice names its AI as agent alone, and runs at Wooper's
        // effort, but on Devin, whose model names its effort.
        let values = json!({"agents": {"claude": {"effort": "high"}}});
        let values = values.as_object().unwrap();
        let old = json!({"run_id": RUN_ID, "agent": "devin", "model": "m"});
        assert_eq!(
            json!(choice_of(&old, values)),
            json!({"ai": "devin", "model": "m"})
        );
        let old = json!({"run_id": RUN_ID, "agent": "claude"});
        assert_eq!(
            json!(choice_of(&old, values)),
            json!({"ai": "claude", "effort": "high"})
        );
        let old = json!({"run_id": RUN_ID, "agent": "codex"});
        assert_eq!(
            json!(choice_of(&old, values)),
            json!({"ai": "codex", "effort": "medium"})
        );
        // A chat that keeps a choice runs at its own effort, so one whose choice doesn't read
        // names none rather than Wooper's.
        let unread =
            json!({"run_id": RUN_ID, "agent": "claude", "ai": "claude", "model": "m", "effort": 5});
        assert_eq!(
            json!(choice_of(&unread, values)),
            json!({"ai": "claude", "model": "m"})
        );
    }

    #[test]
    fn show_reads_an_old_chats_effort_and_a_jobs_level_from_the_values_it_is_given() {
        let state = tempfile::tempdir().unwrap();
        let fixes = chat_of(state.path(), Kind::Fixes);
        let run = state.path().join("runs").join(RUN_ID);
        // A question from before Wooper kept a choice: its settings name no ai.
        let old = json!({"run_id": RUN_ID, "agent": "claude", "kind": "ask", "started_at": ""});
        let old = actions::new_chat(&store(state.path()).unwrap(), old, None).unwrap();
        list(&run, &old).unwrap();
        let values = json!({"agents": {"claude": {"effort": "high", "fixes_level": "ask"}}});
        let shown = show(
            state.path(),
            &run,
            &Window::newest(eevee_chat::store::WINDOW_DEFAULT),
            None,
            values.as_object().unwrap(),
        );
        let of = |id: &ChatId| {
            shown
                .iter()
                .find(|c| c["id"] == id.as_str())
                .unwrap()
                .clone()
        };
        assert_eq!(
            of(&old)["choice"],
            json!({"ai": "claude", "effort": "high"})
        );
        assert_eq!(of(&fixes)["level"], "ask");
    }

    #[test]
    fn a_new_conversation_starts_on_the_ask_model_at_the_effort_wooper_runs() {
        let run = tempfile::tempdir().unwrap();
        let values = json!({"jobs": {"ask": "claude"},
                            "agents": {"claude": {"review_model": "r", "ask_model": "a", "effort": "high"},
                                       "devin": {"review_model": "d"}}});
        assert_eq!(
            json!(next_choice(run.path(), values.as_object().unwrap())),
            json!({"ai": "claude", "model": "a", "effort": "high"})
        );
        let values = json!({"jobs": {"ask": "devin"}, "agents": {"devin": {"review_model": "d"}}});
        assert_eq!(
            json!(next_choice(run.path(), values.as_object().unwrap())),
            json!({"ai": "devin", "model": "d"})
        );
    }
}
