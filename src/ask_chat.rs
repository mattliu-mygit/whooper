//! Ask conversations on eevee-chat: each conversation the user starts from a review's Ask panel is a
//! chat in eevee-chat's store, `<state>/chats/<id>/`, which the host in `whooper run` keeps on an
//! eevee session between messages, on this Mac, or on the provider the review ran on.
//!
//! ```text
//! whooper ask <run-id> <question> [--quote …] [--finding …]   new_chat + send; runs/<id>/chats.json lists it
//! whooper ask <run-id> --chat <id> <message>                  send: runs now, or queues behind the turn
//!                     --chat <id> --stop | --steer <text> | --steer-queued <qid>
//!                     --chat <id> --queue-edit <qid> <text> | --queue-remove <qid> | --queue-resume
//! whooper show <run-id> --asks                                 each chat in eevee-chat's format 1 (chats)
//! whooper approval <run-id> <request> <option> --chat <id>     answer_text / answer_apply, confirmed
//! whooper run                                                  Host: eevee_chat::host::run, CONCURRENCY at once
//!   Asks::open, as a chat's session opens, a Plan of, on this Mac (equip):
//!     the conversation's checkout folder (src/ask_workspace.rs, key chat-<id>)
//!     the review's instructions (prompts/ask.md, its record, the quote, the finding, the stack)
//!     the ask's run on its AI (src/agent/chat.rs): Claude's auto mode, Devin's smart mode, or
//!       Codex's workspace-write sandbox, with a GitHub reader of its own
//!     tools: `whooper mcp`, the GitHub reads of src/ask_tools.rs, through that reader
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
//! answers (answer).
//!
//! Not chats, and on today's path (src/ask.rs): a swarm agent's, a capture's, and a fix agent's
//! conversation, each of which Whooper starts with a brief and whose end Whooper acts on (collecting
//! frames or fixes, freeing a review's slot); a swarm agent's on a provider has a host of its own
//! (src/ask_host.rs).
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
//! message runs on this Mac, saying why; a conversation whose provider can't run it as it starts
//! isn't a chat (runs_as_chat). A live session keeps the [ask] timeout_minutes it opened with.
//!
//! A chat has no stall watchdog, as an ask has (src/watch.rs), and none of its Retry: a turn whose
//! agent goes silent, such as Devin's on a dead connection, ends at [ask] timeout_minutes with
//! eevee's "timed out after …", and Devin's ACP server ends one itself after about 10 minutes
//! offline with "Connection error, send a message to continue retrying"; either is the error the
//! chat shows for the turn, and the user's next message resumes the session. Add a watchdog should
//! the time limit prove too long to wait for one.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eevee::events::EndReason;
use eevee_chat::format::{Item, Status};
use eevee_chat::store::{FileStore, Reply, Steer, Store};
use eevee_chat::tools::ToolServer;
use eevee_chat::{ChatId, Closed, Keep, Opening, Plan, Product, actions, host};
use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};

/// The name the agent knows Whooper's tools by: mcp__whooper__github_read.
pub const SERVER: &str = "whooper";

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

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask: {}", message.into()))
}

fn failed(e: eevee_chat::Error) -> Exit {
    die(e.message)
}

/// eevee-chat's store in Whooper's state, `<state>/chats/`.
pub fn store(state: &Path) -> Result<FileStore> {
    FileStore::new(state).map_err(failed)
}

/// A chat's settings, as the host reads them to open its session.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub run_id: String,
    /// The AI the conversation runs on, chosen as it starts (Whooper::agent_on_review).
    pub agent: String,
    pub quote: Option<String>,
    pub from: Option<String>,
    pub finding: Option<String>,
    pub started_at: String,
    /// The provider the conversation runs on, its review's (ask_place::review_provider); None on
    /// this Mac.
    pub provider: Option<String>,
    /// On a provider, the ask number the conversation took (ask::take_number), which its
    /// environments' labels carry, so whooper clean --ask and the end of its use find them.
    pub ask: Option<u64>,
}

impl Settings {
    pub fn to_json(&self) -> Value {
        json!({
            "run_id": self.run_id,
            "agent": self.agent,
            "quote": self.quote,
            "from": self.from,
            "finding": self.finding,
            "started_at": self.started_at,
            "provider": self.provider,
            "ask": self.ask,
        })
    }

    /// The settings of a chat's head; None when they name no run or AI.
    pub fn of(value: &Value) -> Option<Settings> {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        Some(Settings {
            run_id: text("run_id")?,
            agent: text("agent")?,
            quote: text("quote"),
            from: text("from"),
            finding: text("finding"),
            started_at: text("started_at").unwrap_or_default(),
            provider: text("provider"),
            ask: value["ask"].as_u64(),
        })
    }
}

/// The line the confirmation of each answer names the chat by: "Whooper review: owner/repo#123".
pub fn context(run: &Path, run_id: &str) -> String {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    match (ran["repo"].as_str(), ran["pr"].as_i64()) {
        (Some(repo), Some(pr)) => format!("Whooper review: {repo}#{pr}"),
        _ => format!("Whooper review: {run_id}"),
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
    let _held = fsx::folder_lock(run)?;
    let mut all = fsx::read_json(&run.join(LIST))
        .and_then(|list| list.as_array().cloned())
        .unwrap_or_default();
    all.push(json!({"id": chat.as_str(), "started_at": fsx::utc_stamp()}));
    fsx::write_file(&run.join(LIST), &fsx::pretty(&Value::Array(all)), false)?;
    Ok(())
}

/// Starts a conversation about run on agent with question, about quote (from where it sits) or a
/// finding when given, and prints it, or with wait its answer once the turn ends.
#[allow(clippy::too_many_arguments)]
pub fn start(
    state: &Path,
    run: &Path,
    run_id: &str,
    agent: &str,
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
        agent: agent.to_string(),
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
    told(&store, &chat, wait, as_json)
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
        println!("chat {chat}: whooper show <run-id> --asks shows its answer as it comes");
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
/// waits on the user's answer fails saying so. Needs whooper run, whose host runs the turn.
fn waited(store: &FileStore, chat: &ChatId, as_json: bool) -> Result<()> {
    let sent = actions::read(store, chat).map_err(failed)?.items.len();
    loop {
        crate::proc::check()?;
        let now = actions::read(store, chat).map_err(failed)?;
        if now.status == Status::NeedsYou {
            return Err(die(format!(
                "chat {chat}'s turn waits on your answer to what its agent asks: whooper show <run-id> --asks lists it, and whooper approval <run-id> <request> <option> --chat {chat} answers it"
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

/// whooper ask <run-id> --chat <id> …: what the user does to a conversation (the module's list).
pub fn command(state: &Path, run_id: &str, args: &[String]) -> Result<()> {
    let usage = || {
        die(
            "usage: whooper ask <run-id> --chat <id> (<message> [--wait] | --stop | --steer <text> | --steer-queued <queued-id> | --queue-edit <queued-id> <text> | --queue-remove <queued-id> | --queue-resume) [--json]",
        )
    };
    let run = crate::status::run_dir(state, run_id, "whooper-ask")?;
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
    let sent = matches!(&rest[..], [message] if !message.starts_with("--"));
    told(&store, &chat, wait && sent, as_json)
}

/// The review's chats for whooper show --asks: each with its settings, context, and the chat in
/// format 1, oldest first; a chat the store no longer has is left out.
pub fn show(state: &Path, run: &Path) -> Vec<Value> {
    let ids = chats_of(run);
    if ids.is_empty() {
        return Vec::new();
    }
    let Ok(store) = store(state) else {
        return Vec::new();
    };
    ids.iter()
        .filter_map(|id| {
            let stored = store.read(id).ok()?;
            let chat = actions::read(&store, id).ok()?;
            let mut shown = stored.head.settings.clone();
            shown["id"] = json!(id.as_str());
            shown["context"] = json!(stored.head.context);
            shown["chat"] = serde_json::to_value(chat).ok()?;
            Some(shown)
        })
        .collect()
}

/// whooper approval <run-id> <request> <option> --chat <id> [--guide <text>] [--answer <text>]...
/// [--print | --expect <sha256>]: answers the approval or question `request` the chat's turn waits
/// on, as approvals::command answers a review's: --print writes the text the confirmation shows
/// (eevee_chat::actions::answer_text: the chat, its review, what the agent asks, the answer, and the
/// guidance) to Whooper's approvals folder of the review, prints its fingerprint, and answers
/// nothing; --expect answers only with that fingerprint, which the host checks again against the
/// request it holds. A question is answered with `answers` as the option and an --answer for each of
/// its questions.
#[allow(clippy::too_many_arguments)]
pub fn answer(
    state: &Path,
    run_id: &str,
    chat: &str,
    request: &str,
    option: &str,
    guidance: Option<&str>,
    answers: &[String],
    print: bool,
    expect: Option<&str>,
) -> Result<()> {
    let command = "whooper approval";
    let run = crate::status::run_dir(state, run_id, command)?;
    let chat: ChatId = chat
        .parse()
        .map_err(|e: eevee_chat::Error| Exit::new(1, format!("{command}: {}", e.message)))?;
    if !chats_of(&run).contains(&chat) {
        crate::fail!("{command}: nothing answered: review {run_id} has no chat {chat}")
    }
    let reply = match (option, answers) {
        ("answers", [_, ..]) if guidance.is_none() => Reply::Answers(answers.to_vec()),
        (_, []) => Reply::Option {
            option: option.to_string(),
            guidance: guidance.map(str::to_string),
        },
        _ => crate::fail!(
            "{command}: a question is answered with the option `answers` and an --answer for each of its questions, and an approval with one of its options and no --answer"
        ),
    };
    let store = store(state)?;
    let refused = |e: eevee_chat::Error| Exit::new(1, format!("{command}: {}", e.message));
    let text = actions::answer_text(&store, &chat, request, &reply).map_err(refused)?;
    let fingerprint = actions::fingerprint(&text);
    if let Some(expect) = expect.filter(|e| *e != fingerprint) {
        return Err(Exit::new(
            crate::submit::CHANGED_EXIT,
            format!(
                "{command}: nothing answered: the request changed since --print showed it, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            ),
        ));
    }
    if print {
        let file =
            crate::approvals::folder(state, run_id).join(format!("chat-{request}.request.json"));
        crate::approvals::write_private(&file, &text)?;
        println!(
            "printed the request to {}; nothing answered",
            file.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    if expect.is_none() {
        crate::fail!(
            "{command}: nothing answered: an answer needs --expect with the fingerprint --print showed, which Prompting Time's confirmation gives"
        )
    }
    actions::answer_apply(&store, &chat, request, reply, &fingerprint).map_err(refused)?;
    println!("Answered request {request} of chat {chat}");
    Ok(())
}

/// What a chat's open session holds while a turn may run: its checkout folder on this Mac, or its
/// use of its provider (dropping it ends the use: swarm_place::Agent), and its GitHub reader and
/// the folder of its tools, with the place's staging.
struct Equipment {
    workspace: Option<crate::ask_workspace::Workspace>,
    place: Option<crate::swarm_place::Agent>,
    _kept: crate::agent::chat::Kept,
    _staging: Option<tempfile::TempDir>,
}

/// Whooper's Ask conversations, as eevee-chat's host runs them: each session opens with equip's
/// spec and Whooper's tools, and closes once its turn ends, letting its folder and reader go; or,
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
    /// equip_on's plan; else equip's spec, with Whooper's tools, kept only while a turn runs, as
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
        let mut away = None;
        if let Some(name) = &settings.provider {
            let whooper = Whooper::load().map_err(said)?;
            let run = crate::status::run_dir(&self.state, &settings.run_id, "whooper-ask")
                .map_err(said)?;
            let place =
                crate::ask_place::on(&whooper, &run, name, opening.resuming).map_err(said)?;
            match place.provider {
                Some(chosen) => {
                    let (plan, equipment) =
                        self.equip_on(&whooper, &run, &settings, chosen, opening)?;
                    self.hold(opening.chat, equipment);
                    return Ok(plan);
                }
                None => away = place.why_here,
            }
        }
        let (spec, equipment) =
            equip(&self.state, &self.store, opening.chat, opening.settings).map_err(said)?;
        self.hold(opening.chat, equipment);
        let mut plan = Plan::new(spec);
        plan.tools = vec![self.tools.clone()];
        plan.keep = Keep::UntilTurnEnds;
        plan.notes = away.into_iter().collect();
        Ok(plan)
    }

    /// Lets the chat's folder go, which starts its IDLE time, after its teardown script when the
    /// user stopped the turn, as a stopped ask's did; and stops its reader. A turn past [ask]
    /// timeout_minutes ends failed, not stopped, so its folder's services stay, as a timed-out
    /// ask's did. On a provider the session, as the host dropped it, saved one last time and
    /// deleted its environment; the end of the chat's use deletes what of it the provider still
    /// lists and takes it out of the snapshot's users (swarm_place::Agent).
    fn closed(&self, chat: &ChatId, why: Closed) {
        let Some(mut held) = self
            .equipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(chat)
        else {
            return;
        };
        drop(held.place.take());
        let Some(workspace) = held.workspace.take() else {
            return;
        };
        if why == Closed::Stopped
            && let Ok(whooper) = Whooper::load()
        {
            workspace.tear_down(&whooper);
        }
        workspace.done();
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
        whooper: &Whooper,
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
        (opening.progress)(&format!("Starting an environment on provider {name}"));
        let staging = tempfile::tempdir().map_err(io)?;
        let limit = Duration::from_secs_f64(whooper.limits.ask * 60.0);
        let placed = crate::swarm_place::start_ask(
            whooper,
            chosen,
            &settings.agent,
            run,
            n,
            &staging.path().join("place"),
            std::time::Instant::now() + limit,
            carry,
            opening.progress,
        )
        .map_err(said)?;
        // A stop of whooper run starts whooper clean --ask once the use ends, after the
        // session's last save, rather than as the stop comes, which would cut the save short.
        placed.reap_at_end();
        let section = crate::swarm_place::prompt_section(
            &placed.provider,
            placed.start,
            placed.setup_log,
            whooper.limits.provider_idle,
        );
        let instructions = instructions(whooper, settings, run, &section, false).map_err(said)?;
        let transcripts = folder.join("transcript");
        fs::create_dir_all(&transcripts).map_err(io)?;
        let (spec, reader) = crate::agent::chat::provider_spec(
            whooper,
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
            let _ = fsx::write_file(&told_stale, &mark, false);
            told.push(STALE.map(str::to_string));
        }
        let mut plan = Plan::new(spec);
        plan.keep = Keep::UntilIdle(Duration::from_secs_f64(whooper.limits.provider_idle * 60.0));
        plan.close_on_stop = true;
        plan.notes = std::iter::once(format!(
            "Working in an environment on provider {name}, which stays while the conversation goes on."
        ))
        .chain(told.iter().map(|[user, _]| user.clone()))
        .collect();
        plan.agent_note = (!told.is_empty()).then(|| {
            told.iter()
                .map(|[_, agent]| agent.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        });
        let equipment = Equipment {
            workspace: None,
            place: Some(placed),
            _kept: reader,
            _staging: Some(staging),
        };
        Ok((plan, equipment))
    }
}

/// What failed, as a chat's turn shows it: e's message without the command's name.
fn said(e: Exit) -> String {
    e.message
        .trim_start_matches("whooper-ask: ")
        .trim_start_matches("whooper-review: ")
        .to_string()
}

/// The host of the Ask conversations, on a thread of whooper run's own, until stop.
pub struct Host {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Host {
    /// Converts the old asks once (src/ask_convert.rs), then runs the store's chats.
    pub fn start(state: &Path) -> Host {
        let stop = Arc::new(AtomicBool::new(false));
        let state = state.to_path_buf();
        let flag = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            crate::ask_convert::convert_all(&state);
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

/// whooper run's host, which a restart in place and the end of whooper run stop (stop_host), a
/// signal's stop among them.
static HOST: Mutex<Option<Host>> = Mutex::new(None);

/// Starts whooper run's host of the Ask conversations.
pub fn start_host(state: &Path) {
    let mut host = HOST.lock().unwrap_or_else(|p| p.into_inner());
    if host.is_none() {
        *host = Some(Host::start(state));
    }
}

/// Stops whooper run's host, if it runs: each running turn ends with a note, its queue held, and
/// each chat's folder and reader go (Asks::closed).
pub fn stop_host() {
    let host = HOST.lock().unwrap_or_else(|p| p.into_inner()).take();
    drop(host);
}

/// The thread's body: runs the chats, CONCURRENCY at once, with Whooper's tools, until stop.
fn serve(state: &Path, stop: &AtomicBool) {
    let store = match store(state) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("whooper-run: Ask conversations can't run: {}", e.message);
            return;
        }
    };
    let asks = Asks {
        state: state.to_path_buf(),
        store: store.clone(),
        tools: ToolServer {
            name: SERVER.into(),
            command: vec![
                fsx::me().map_or_else(|_| "whooper".into(), |me| me.display().to_string()),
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
    if let Err(e) = host::run(&store, &asks, &config, stop) {
        eprintln!("whooper-run: Ask conversations stopped: {}", e.message);
    }
}

/// The spec of chat's session, with settings, and what it holds while it lives: takes the
/// conversation's checkout folder, writes the review's instructions, and starts its run's tools and
/// GitHub reader.
fn equip(
    state: &Path,
    store: &FileStore,
    chat: &ChatId,
    settings: &Value,
) -> Result<(eevee::spec::RunSpec, Equipment)> {
    let settings =
        Settings::of(settings).ok_or_else(|| die("the chat's settings name no review or AI"))?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(state, &settings.run_id, "whooper-ask")?;
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let taken = match (text("repo"), text("head_sha"), text("merge_base")) {
        (Some(repo), Some(head), Some(base)) => crate::ask_workspace::take(
            &whooper,
            repo,
            &run,
            &settings.run_id,
            &format!("chat-{chat}"),
            head,
            base,
            crate::ask_workspace::Pool::Ask,
            None,
        )
        .map_err(|e| {
            let message = e.message.trim_start_matches("whooper: ").trim();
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
        .and_then(|repo| whooper.repo(repo).ok())
        .is_some_and(|r| r.setup.is_some());
    let section = crate::ask_workspace::prompt_section(&taken, has_setup);
    let instructions = instructions(&whooper, &settings, &run, &section, true)?;
    let workspace = taken.ok();
    let folder = store.folder(chat);
    let scratch = folder.join("tmp");
    fs::create_dir_all(&scratch)?;
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ("WHOOPER_RUN".into(), run.display().to_string()),
        ("TMPDIR".into(), scratch.display().to_string()),
        ("GOCACHE".into(), whooper.go_cache().display().to_string()),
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
        &whooper,
        &settings.agent,
        &crate::agent::chat::ChatAsk {
            run: &run,
            workspace: workspace.as_ref().map(|w| w.folder.as_path()),
            instructions: &instructions,
            files: &folder.join("files"),
            env: &env,
            limit: Duration::from_secs_f64(whooper.limits.ask * 60.0),
            transcripts: &transcripts,
            reads: folder.join("github-reads.jsonl"),
        },
    )?;
    keep_out_of_state(&mut spec, &state.join("chats"));
    crate::approvals::write_private(&folder.join(READER), &kept.reader())?;
    Ok((
        spec,
        Equipment {
            workspace,
            place: None,
            _kept: kept,
            _staging: None,
        },
    ))
}

/// Denies the agent's file tools Whooper's chats folder, where its approvals and their answers
/// wait, as deny.rs denies a review's agent Whooper's state: an agent that could write an answer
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
/// tools, what Whooper's own tools read (src/ask_tools.rs), which a session on a provider has none
/// of, reading GitHub with ask-read alone.
fn instructions(
    whooper: &Whooper,
    settings: &Settings,
    run: &Path,
    section: &str,
    tools: bool,
) -> Result<String> {
    let context = crate::prompt::AskContext {
        finding: settings.finding.as_deref(),
        quote: settings.quote.as_deref(),
        from: settings.from.as_deref(),
        conversation: &[],
    };
    let asked = crate::prompt::ask(whooper, &settings.agent, run, "", &context)?;
    let asked = asked
        .strip_suffix("\n## The question\n\n\n")
        .unwrap_or(&asked);
    let tools = match tools {
        true => {
            " Whooper's own tools read GitHub for you too, without asking: `github_read` runs what `ask-read github` runs, `pr_checkout` what `ask-read pr` does, and `git_read` what `ask-read git` runs."
        }
        false => "",
    };
    Ok(format!(
        "{asked}{section}{}\n## This conversation\n\nThe user's questions about this review come as their messages, one at a time, each a follow-up of the ones before; answer each as the steps above say, in Markdown. Your workspace keeps your changes between them. The user may edit draft comments between messages: read drafts.json again before you rely on a draft's text.{tools}\n",
        crate::prompt::ask_stack(run),
    ))
}

/// Whether a new conversation about the review in run runs as a chat: unless its review's agent
/// ran on a provider that can no longer run it (ask_place::on), when it runs on this Mac on
/// Whooper's own path (src/ask.rs), saying why, as it did before conversations on a provider were
/// chats. A chat whose provider can no longer run it later runs its messages on this Mac instead.
pub fn runs_as_chat(whooper: &Whooper, run: &Path) -> Result<bool> {
    match crate::ask_place::review_provider(run) {
        None => Ok(true),
        Some(name) => Ok(crate::ask_place::on(whooper, run, &name, false)?
            .provider
            .is_some()),
    }
}
