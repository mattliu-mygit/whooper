//! The approvals an agent Whooper starts waits on, and `whooper approval`, which answers them.
//!
//! An Ask conversation's agent, a fix agent's among them, is a chat's: what its mode asks about
//! waits in the chat, in eevee-chat's store, `<state>/chats/<id>/` (src/ask_chat.rs). A review's
//! agent at [agents.<agent>] review_level ask, or at auto on Devin, whose smart mode asks about the
//! calls it won't run on its own, is a job that isn't a chat: its approvals wait in
//! `<state>/approvals/<run-id>/` as eevee_chat::approvals keeps a job's (src/agent/session.rs holds
//! them). Both are eevee-chat's code, so both keep its guarantees: each request's id is 128
//! random bits; an approval offers no option that would allow such calls from then on; the user
//! confirms the answer as a text naming the chat or the review's run, its context, what the agent
//! asks, and the answer, guidance included; and the process running the agent sends an answer only
//! when its fingerprint is that of the text it makes again from the request it holds in memory.
//! Both folders are in Whooper's state, which deny.rs refuses every agent writes to.
//!
//! whooper status lists a job's approvals (waiting) in the running review's progress, for the queue
//! and the review's page; whooper show --asks lists a chat's in the chat.

use std::path::{Path, PathBuf};

use eevee_chat::approvals::{Folder, Job};
use eevee_chat::format::Item;
use eevee_chat::store::Reply;
use eevee_chat::{ChatId, actions};
use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{Exit, Result};

const COMMAND: &str = "whooper approval";

/// Where the approvals of a review's agent wait, and how they are named: the review's run, the line
/// the confirmation names the job by, and the command the session's log lines name.
pub struct Place {
    pub state: PathBuf,
    pub run_id: String,
    /// "Whooper review: owner/repo#12".
    pub context: String,
    /// whooper-review, or whooper-ask for a fix agent.
    pub command: &'static str,
}

impl Place {
    pub fn new(state: &Path, run_id: &str, context: String, command: &'static str) -> Place {
        Place {
            state: state.to_path_buf(),
            run_id: run_id.to_string(),
            context,
            command,
        }
    }

    /// The approvals of one session of the job, which writes each request the agent asks to the
    /// job's folder and holds it in memory, so only an answer to it as asked goes to the agent.
    pub fn job(&self) -> Result<Job> {
        Job::new(&self.state, &self.run_id, Some(&self.context))
            .map_err(|e| Exit::new(1, format!("{}: {}", self.command, e.message)))
    }

    /// Removes the job's folder with everything in it, once every agent of the job has ended, so
    /// what waits there is no request of theirs, and the text --print saved for their requests'
    /// confirmations. A chat's saved text stays, since the chat outlives the job's agents.
    pub fn remove(&self) {
        if let Ok(folder) = Folder::new(&self.state, &self.run_id) {
            let _ = folder.remove();
        }
        let shown = shown_folder(&self.state, &self.run_id);
        for entry in std::fs::read_dir(&shown).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with("chat-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(&shown);
    }

    /// Removes the text --print saved for the confirmation of each request one session asked, once
    /// that session ended, so a session stopped with a dialog open leaves none behind; the other
    /// sessions of the job keep theirs.
    pub fn forget_shown(&self, requests: &[String]) {
        for request in requests {
            let _ = std::fs::remove_file(shown_file(&self.state, &self.run_id, None, request));
        }
        let _ = std::fs::remove_dir(shown_folder(&self.state, &self.run_id));
    }

    /// Removes the job's folder when nothing waits in it any more, such as once its last session
    /// ended without being asked anything.
    pub fn tidy(&self) {
        if let Ok(folder) = Folder::new(&self.state, &self.run_id) {
            let _ = std::fs::remove_dir(folder.path());
        }
    }
}

/// Removes the text --print saved for the confirmations of chat's requests, once its session
/// closed: what its agent asked waits no more, a stop having cancelled it, so a chat stopped with a
/// dialog open, the fix agent's among them, leaves none behind.
pub fn forget_chat_shown(state: &Path, chat: &ChatId) {
    let shown = state.join("approvals").join(".shown");
    let mine = format!("chat-{}-", chat.as_str());
    for run in std::fs::read_dir(&shown).into_iter().flatten().flatten() {
        for entry in std::fs::read_dir(run.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.file_name().to_string_lossy().starts_with(&mine) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(run.path());
    }
    let _ = std::fs::remove_dir(&shown);
}

/// The approvals review run_id's agent waits on, oldest first, as the page shows
/// them: {id, title, detail, options, asked_at} with asked_at in UTC. A folder that can't be read
/// lists none.
pub fn waiting(state: &Path, run_id: &str) -> Vec<Value> {
    let Ok(folder) = Folder::new(state, run_id) else {
        return Vec::new();
    };
    let pending = folder.waiting().unwrap_or_else(|e| {
        eprintln!(
            "whooper: can't read the approvals of {run_id}: {}",
            e.message
        );
        Vec::new()
    });
    pending
        .into_iter()
        .filter_map(|pending| {
            let Item::Approval {
                id,
                title,
                detail,
                options,
                ..
            } = pending.item
            else {
                return None;
            };
            let asked_at = jiff::Timestamp::from_millisecond(pending.asked_at as i64)
                .unwrap_or_default()
                .strftime("%Y-%m-%dT%H:%M:%SZ")
                .to_string();
            Some(json!({
                "id": id,
                "title": title,
                "detail": detail,
                "options": options,
                "asked_at": asked_at,
            }))
        })
        .collect()
}

/// What the user answers: which agent waits, and the reply.
enum Asker {
    Chat(ChatId),
    Job(Folder),
}

/// whooper approval <run-id> <request> <option> [--chat <id>] [--guide <text>] [--answer <text>]...
/// [--print | --expect <sha256>]: answers the approval or question `request` that review run-id's
/// agent or fix agent waits on, or with --chat, the one an Ask conversation of the review waits on.
/// --guide answers with the option that rejects the call once and gives the agent the text as its
/// next message; a chat's question is answered with the option `answers` and an --answer for each
/// of its questions. Prompting Time confirms it as it confirms a submit, since an approval is what
/// lets the agent run the call: --print writes the text the confirmation shows (eevee-chat's: the
/// chat or the review's run, its context, what the agent asks, the answer, and the guidance) to
/// `<state>/approvals/.shown/`, prints its fingerprint, and answers nothing; --expect answers only
/// when Prompting Time runs it, and only with that fingerprint, exiting CHANGED_EXIT when the text
/// made now has another (submit::expected), and the process running the agent checks it again
/// against the request it holds. An answer without --expect answers nothing. Refuses a request
/// nothing waits on, an option it doesn't offer, empty guidance, and guidance with an option that
/// doesn't reject the call once.
#[allow(clippy::too_many_arguments)]
pub fn command(
    state: &Path,
    run_id: &str,
    chat: Option<&str>,
    request: &str,
    option: &str,
    guidance: Option<&str>,
    answers: &[String],
    print: bool,
    expect: Option<&str>,
) -> Result<()> {
    let run = crate::status::run_dir(state, run_id, COMMAND)?;
    let refused = |e: eevee_chat::Error| Exit::new(1, format!("{COMMAND}: {}", e.message));
    let asker = match chat {
        Some(chat) => {
            let chat: ChatId = chat.parse().map_err(refused)?;
            if !crate::ask_chat::chats_of(&run).contains(&chat) {
                fail!("{COMMAND}: nothing answered: review {run_id} has no chat {chat}")
            }
            Asker::Chat(chat)
        }
        None => Asker::Job(Folder::new(state, run_id).map_err(refused)?),
    };
    let reply = match (option, answers, &asker) {
        ("answers", [_, ..], Asker::Chat(_)) if guidance.is_none() => {
            Reply::Answers(answers.to_vec())
        }
        (_, [], _) => Reply::Option {
            option: option.to_string(),
            guidance: guidance.map(str::to_string),
        },
        (_, _, Asker::Chat(_)) => fail!(
            "{COMMAND}: a question is answered with the option `answers` and an --answer for each of its questions, and an approval with one of its options and no --answer"
        ),
        (_, _, Asker::Job(_)) => fail!(
            "{COMMAND}: a review's agent asks no questions; answer its approval with one of its options and no --answer"
        ),
    };
    let store = crate::ask_chat::store(state)?;
    let text = match &asker {
        Asker::Chat(chat) => actions::answer_text(&store, chat, request, &reply),
        Asker::Job(folder) => folder.answer_text(request, &reply),
    }
    .map_err(refused)?;
    let fingerprint = actions::fingerprint(&text);
    let shown = shown_file(state, run_id, chat, request);
    if let Some(expect) = expect {
        let name = shown_name(chat, request);
        crate::submit::expected(
            &shown_folder(state, run_id),
            &name,
            &text,
            expect,
            COMMAND,
            || {
                format!(
                    "{COMMAND}: nothing answered: the request changed since --print showed it, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
                )
            },
        )?;
    }
    if print {
        crate::fsx::write_private(&shown, &text)?;
        println!(
            "printed the request to {}; nothing answered",
            shown.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    if expect.is_none() {
        fail!(
            "{COMMAND}: nothing answered: an answer needs --expect with the fingerprint --print showed, which Prompting Time's confirmation gives"
        )
    }
    match &asker {
        Asker::Chat(chat) => actions::answer_apply(&store, chat, request, reply, &fingerprint),
        Asker::Job(folder) => folder.answer_apply(request, reply, &fingerprint),
    }
    .map_err(refused)?;
    let _ = std::fs::remove_file(&shown);
    // Its folders too, once nothing else waits to be shown there.
    for folder in shown.ancestors().skip(1).take(2) {
        let _ = std::fs::remove_dir(folder);
    }
    let answered = serde_json::from_str::<Value>(&text).unwrap_or_default();
    let what = answered["agent_asks"].as_str().unwrap_or("the request");
    match answered["answer"].as_str() {
        Some(label) if guidance.is_some() => {
            println!("Answered {what}: {label}, with your guidance")
        }
        Some(label) => println!("Answered {what}: {label}"),
        None => println!("Answered request {request}"),
    }
    Ok(())
}

/// Where --print writes the text the confirmation shows: in Whooper's approvals folder, which
/// every agent is refused, beside the jobs' folders, under a name no job's id takes (eevee-chat
/// refuses one starting with `.`), one folder per review.
fn shown_file(state: &Path, run_id: &str, chat: Option<&str>, request: &str) -> PathBuf {
    shown_folder(state, run_id).join(shown_name(chat, request))
}

/// The name of that file in its review's folder of saved confirmations.
fn shown_name(chat: Option<&str>, request: &str) -> String {
    match chat {
        Some(chat) => format!("chat-{chat}-{request}.json"),
        None => format!("{request}.json"),
    }
}

/// The folder of one review's saved confirmations.
fn shown_folder(state: &Path, run_id: &str) -> PathBuf {
    state.join("approvals").join(".shown").join(run_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_job_removes_its_saved_confirmations_but_a_chats() {
        let state = tempfile::tempdir().unwrap();
        let place = Place::new(
            state.path(),
            "run-1",
            "Whooper review: o/r#1".into(),
            "whooper-review",
        );
        let own = shown_file(state.path(), "run-1", None, "abc");
        let chat = shown_file(state.path(), "run-1", Some("c1"), "def");
        let other = shown_file(state.path(), "run-2", None, "ghi");
        for file in [&own, &chat, &other] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        place.remove();
        assert!(!own.exists());
        assert!(chat.exists());
        assert!(other.exists());
    }

    #[test]
    fn a_sessions_end_forgets_only_the_confirmations_it_asked_for() {
        let state = tempfile::tempdir().unwrap();
        let place = Place::new(
            state.path(),
            "run-1",
            "Whooper review: o/r#1".into(),
            "whooper-review",
        );
        let mine = shown_file(state.path(), "run-1", None, "abc");
        let another = shown_file(state.path(), "run-1", None, "def");
        for file in [&mine, &another] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        place.forget_shown(&["abc".to_string()]);
        assert!(!mine.exists());
        assert!(another.exists());
    }

    #[test]
    fn a_chats_close_forgets_its_saved_confirmations_alone() {
        let state = tempfile::tempdir().unwrap();
        let chat: ChatId = "0123456789abcdef0123456789abcdef".parse().unwrap();
        let mine = shown_file(state.path(), "run-1", Some(chat.as_str()), "abc");
        let another = shown_file(
            state.path(),
            "run-1",
            Some("fedcba9876543210fedcba9876543210"),
            "def",
        );
        let a_jobs = shown_file(state.path(), "run-2", None, "ghi");
        for file in [&mine, &another, &a_jobs] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        forget_chat_shown(state.path(), &chat);
        assert!(!mine.exists());
        assert!(another.exists());
        assert!(a_jobs.exists());
    }
}
