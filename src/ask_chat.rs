//! Ask conversations on eevee-chat: each conversation the user starts from a review's Ask panel, about
//! a review that ran on this Mac, is a chat in eevee-chat's store, `<state>/chats/<id>/`, which the
//! host in `whooper run` keeps on an eevee session between messages.
//!
//! ```text
//! whooper ask <run-id> <question> [--quote …] [--finding …]   new_chat + send; runs/<id>/chats.json lists it
//! whooper ask <run-id> --chat <id> <message>                  send: runs now, or queues behind the turn
//!                     --chat <id> --stop | --steer <text> | --steer-queued <qid>
//!                     --chat <id> --queue-edit <qid> <text> | --queue-remove <qid> | --queue-resume
//! whooper show <run-id> --asks                                 each chat in eevee-chat's format 1 (chats)
//! whooper approval <run-id> <request> <option> --chat <id>     answer_text / answer_apply, confirmed
//! whooper run                                                  Host: eevee_chat::host::run, CONCURRENCY at once
//!   config.spec, as a chat's session opens (equip):
//!     the conversation's checkout folder (src/ask_workspace.rs, key chat-<id>)
//!     the review's instructions (prompts/ask.md, its record, the quote, the finding, the stack)
//!     the ask's run on its AI (src/agent/chat.rs): Claude's auto mode, Devin's smart mode, or
//!       Codex's workspace-write sandbox, with a GitHub reader of its own
//!   config.tools: `whooper mcp`, the GitHub reads of src/ask_tools.rs, through that reader
//!   config.release_idle: a turn that ends with nothing waiting stops its session and drops its claim
//!   beside it, every LOOK: an equipped chat so let go lets its folder and reader go (release)
//! ```
//!
//! An Ask conversation runs at the level a plain ask always ran at on this Mac (AGENTS.md, "Why `ask`
//! has no confirmation"): a page that sends `ask` is not confirmed, and the mode keeps a request the
//! user didn't make from running anything. What the mode asks about waits in the chat as an approval,
//! which only the confirmed `answer-approval` answers (answer).
//!
//! Not chats, and on today's path (src/ask.rs): a swarm agent's, a capture's, and a fix agent's
//! conversation, each of which Whooper starts with a brief and whose end Whooper acts on (collecting
//! frames or fixes, freeing a review's slot), and any conversation about a review whose agent ran on a
//! provider (src/ask_place.rs, src/ask_host.rs).
//!
//! A chat holds its checkout folder only while a turn runs, as an ask held it while it ran: once a
//! turn ends with no message waiting, the chat's thread gives up its session and claim
//! (release_idle), then the folder's IDLE time starts and its reader stops (release), so its next
//! message opens the session again, from the folder its conversation still owns, or one made ready
//! for it. A turn the user stopped runs the folder's teardown script too, as a stopped
//! ask's did.
//!
//! A chat has no stall watchdog, as an ask has (src/watch.rs), and none of its Retry: a turn whose
//! agent goes silent, such as Devin's on a dead connection, ends at [ask] timeout_minutes with
//! eevee's "timed out after …", and Devin's ACP server ends one itself after about 10 minutes
//! offline with "Connection error, send a message to continue retrying"; either is the error the
//! chat shows for the turn, and the user's next message resumes the session. Add a watchdog should
//! the time limit prove too long to wait for one.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eevee::events::EndReason;
use eevee_chat::format::{Item, Status};
use eevee_chat::store::{FileStore, Reply, Steer, Store};
use eevee_chat::tools::ToolServer;
use eevee_chat::{ChatConfig, ChatId, actions, host};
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

/// How often the thread beside the host looks for idle chats to release, and for a stop.
const LOOK: Duration = Duration::from_millis(250);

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
    let settings = Settings {
        run_id: run_id.to_string(),
        agent: agent.to_string(),
        quote: quote.map(str::to_string),
        from: from.map(str::to_string),
        finding: finding.map(str::to_string),
        started_at: fsx::utc_stamp(),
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

/// What a chat's open session holds while a turn may run: its checkout folder, its tools and
/// GitHub reader, and whether the user's stop of the last turn should stop the folder's services.
struct Equipment {
    workspace: Option<crate::ask_workspace::Workspace>,
    _kept: crate::agent::chat::Kept,
}

type Equipped = Arc<Mutex<HashMap<ChatId, Equipment>>>;

/// The host of the Ask conversations, on a thread of whooper run's own, until stop or a signal.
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

/// whooper run's host, which a restart in place and the end of whooper run stop (stop_host).
static HOST: Mutex<Option<Host>> = Mutex::new(None);

/// Starts whooper run's host of the Ask conversations.
pub fn start_host(state: &Path) {
    let mut host = HOST.lock().unwrap_or_else(|p| p.into_inner());
    if host.is_none() {
        *host = Some(Host::start(state));
    }
}

/// Stops whooper run's host, if it runs: each running turn ends with a note, its queue held.
pub fn stop_host() {
    let host = HOST.lock().unwrap_or_else(|p| p.into_inner()).take();
    drop(host);
}

/// The thread's body: runs the chats until stop or a signal, releasing each idle chat's folder.
fn serve(state: &Path, stop: &AtomicBool) {
    let store = match store(state) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("whooper-run: Ask conversations can't run: {}", e.message);
            return;
        }
    };
    let equipped: Equipped = Arc::default();
    let config = config(state, &store, &equipped);
    let halt = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let host = scope.spawn(|| host::run(&store, &config, &halt));
        while !host.is_finished() {
            if stop.load(Ordering::SeqCst) || crate::proc::stopping() {
                halt.store(true, Ordering::SeqCst);
            }
            release(&store, &equipped, false);
            std::thread::sleep(LOOK);
        }
        match host.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("whooper-run: Ask conversations stopped: {}", e.message),
            Err(_) => eprintln!("whooper-run: the host of Ask conversations failed"),
        }
    });
    release(&store, &equipped, true);
}

/// Lets go each equipped chat whose thread gave up its session (release_idle), or every one with
/// all: its folder starts its IDLE time (after its teardown script, when the user stopped the last
/// turn) and its reader stops; its next message opens a session again (equip).
///
/// A chat counts as given up once it is idle and unclaimed. A message sent since has the host claim
/// the chat before it opens the session, and equip waits on the lock held here, so the folder and
/// reader of a turn that runs are never let go.
fn release(store: &FileStore, equipped: &Equipped, all: bool) {
    let mut held = equipped.lock().unwrap_or_else(|p| p.into_inner());
    let idle: Vec<ChatId> = held
        .keys()
        .filter(|chat| {
            all || store.read(chat).is_ok_and(|stored| {
                stored.head.status == Status::Idle && stored.head.claim.is_none()
            })
        })
        .cloned()
        .collect();
    if idle.is_empty() {
        return;
    }
    let whooper = Whooper::load().ok();
    for chat in idle {
        let Some(equipment) = held.remove(&chat) else {
            continue;
        };
        if let Some(workspace) = equipment.workspace {
            let stopped = store.read(&chat).is_ok_and(|stored| {
                stored.items.iter().rev().find_map(|item| match item {
                    Item::Ended { reason, .. } => Some(*reason == EndReason::Interrupted),
                    _ => None,
                }) == Some(true)
            });
            if stopped && let Some(whooper) = &whooper {
                workspace.tear_down(whooper);
            }
            workspace.done();
        }
    }
}

/// The host's config: CONCURRENCY chats at once, each on equip's session, with Whooper's tools.
fn config(state: &Path, store: &FileStore, equipped: &Equipped) -> ChatConfig {
    let (state_folder, store, equipped) =
        (state.to_path_buf(), store.clone(), Arc::clone(equipped));
    let mut config = ChatConfig::new(move |chat: &ChatId, settings: &Value| {
        equip(&state_folder, &store, &equipped, chat, settings)
            .map_err(|e| e.message.trim_start_matches("whooper-ask: ").to_string())
    });
    config.concurrency = CONCURRENCY;
    // The chat's folder and reader go once it is idle (release), so its session mustn't run on.
    config.release_idle = true;
    config.tools = Some(ToolServer {
        name: SERVER.into(),
        command: vec![
            fsx::me().map_or_else(|_| "whooper".into(), |me| me.display().to_string()),
            "mcp".into(),
            "--state".into(),
            state.display().to_string(),
        ],
    });
    config
}

/// The spec of chat's session, with settings: takes the conversation's checkout folder, writes the
/// review's instructions, and starts its run's tools and GitHub reader, which it keeps in equipped
/// until the chat is idle (release).
fn equip(
    state: &Path,
    store: &FileStore,
    equipped: &Equipped,
    chat: &ChatId,
    settings: &Value,
) -> Result<eevee::spec::RunSpec> {
    let settings =
        Settings::of(settings).ok_or_else(|| die("the chat's settings name no review or AI"))?;
    // A session that opens again drops what it held before.
    equipped
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(chat);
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
    let instructions = instructions(&whooper, &settings, &run, &taken, has_setup)?;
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
    equipped.lock().unwrap_or_else(|p| p.into_inner()).insert(
        chat.clone(),
        Equipment {
            workspace,
            _kept: kept,
        },
    );
    Ok(spec)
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
/// and the PR's stack, without the question, which comes as the user's message.
fn instructions(
    whooper: &Whooper,
    settings: &Settings,
    run: &Path,
    taken: &std::result::Result<crate::ask_workspace::Workspace, String>,
    has_setup: bool,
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
    Ok(format!(
        "{asked}{}{}\n## This conversation\n\nThe user's questions about this review come as their messages, one at a time, each a follow-up of the ones before; answer each as the steps above say, in Markdown. Your workspace keeps your changes between them. The user may edit draft comments between messages: read drafts.json again before you rely on a draft's text. Whooper's own tools read GitHub for you too, without asking: `github_read` runs what `ask-read github` runs, `pr_checkout` what `ask-read pr` does, and `git_read` what `ask-read git` runs.\n",
        crate::ask_workspace::prompt_section(taken, has_setup),
        crate::prompt::ask_stack(run),
    ))
}

/// Whether a new conversation about the review in run, on agent, runs as a chat: unless its review's
/// agent ran on a provider, where it runs as before (src/ask_place.rs).
pub fn runs_here(whooper: &Whooper, run: &Path, agent: &str) -> Result<bool> {
    let place = crate::ask_place::place(whooper, run, agent, &json!({}), &json!({}), 1, 1)?;
    Ok(place.provider.is_none() && place.why_here.is_none())
}
