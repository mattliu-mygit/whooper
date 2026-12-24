//! The approvals a review's agent waits on (src/agent/session.rs): at [agents.<agent>] review_level ask,
//! and at auto on Devin, whose smart mode asks about the calls it won't run on its own; and a fix
//! agent's at fixes_level ask.
//!
//! Each waits as files in Whooper's state, <state>/approvals/<run-id>/, outside every folder a
//! review's agent may write (its run folder and checkouts, which Codex's sandbox lets it write), with
//! 0700 folders and 0600 files; whooper status lists them in the running review's progress for the
//! queue and the review's page, and whooper show a fix agent's in its fix job (src/fixes.rs), which
//! runs once the review ended, in the same folder:
//!
//! - <id>.json, the request as the session shows it, which only the session writes, from the copy it
//!   keeps in memory: the review, what the agent asks to run, and the options. The id is 128 random
//!   bits in hex, so no agent guesses the next one.
//! - <id>.request.json, what whooper approval --print showed Prompting Time's confirmation (shown).
//! - <id>.answer, the answer whooper approval writes once confirmed: the option, the user's guidance
//!   when they guide the agent, and the fingerprint of the request the user confirmed.
//!
//! An answer approves the call once, rejects it, or guides the agent: rejects it once and gives the
//! agent the user's text as its next message (--guide), which the confirmation shows, so the text is
//! part of the request whose fingerprint the user confirms. The session sends an answer only when its
//! option is one of the request's and its fingerprint is that of the request the session holds with
//! that option and guidance, so a request rewritten after the dialog showed it, or guidance changed
//! since, answers nothing; the session then writes its own request back. It deletes any answer before
//! it writes a request, and the request's files once it is answered or its turn ended.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{self, Exit, Result};

/// Where a review's approvals wait, and what the session shows of the review.
pub struct Place {
    /// <state>/approvals/<run-id>.
    pub folder: PathBuf,
    pub run_id: String,
    /// The review as the confirmation names it: owner/repo#12, or owner/repo#12 fix agent.
    pub review: String,
    /// The command the session's messages name: whooper-review, or whooper-ask for a fix agent.
    pub command: &'static str,
}

impl Place {
    pub fn of(state: &Path, run_id: &str, review: String) -> Place {
        Place {
            folder: folder(state, run_id),
            run_id: run_id.to_string(),
            review,
            command: "whooper-review",
        }
    }
}

/// The folder review run_id's approvals wait in.
pub fn folder(state: &Path, run_id: &str) -> PathBuf {
    state.join("approvals").join(run_id)
}

/// A new approval's id: 128 random bits, in hex.
pub fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether id is one new_id makes, so no id names a file outside its folder.
fn is_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn request_file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.json"))
}

fn shown_file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.request.json"))
}

fn answer_file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.answer"))
}

/// Writes text to file, readable and writable by the user alone, in a folder only the user may open.
pub(crate) fn write_private(file: &Path, text: &str) -> Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    eevee_os::fs::write_atomic(file, text.as_bytes(), 0o600)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// The request the session shows for an approval the agent asks for at place: what whooper approval
/// reads, and what the session checks an answer against.
pub fn request(
    place: &Place,
    id: &str,
    title: &str,
    detail: Option<&str>,
    options: &[eevee::events::ApprovalOption],
) -> Value {
    json!({
        "id": id,
        "review": place.review,
        "run_id": place.run_id,
        "title": title,
        "detail": detail,
        "options": options,
        "asked_at": jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    })
}

/// Saves request in folder, after deleting any answer already there for its id.
pub fn ask(folder: &Path, request: &Value) -> Result<()> {
    let id = request["id"].as_str().unwrap_or_default();
    let _ = fs::remove_file(answer_file(folder, id));
    write_private(&request_file(folder, id), &fsx::pretty(request))
}

/// The option kind guidance answers with: the call is rejected this once, and the agent goes on.
pub const GUIDE_KIND: &str = "reject_once";

/// What Prompting Time's confirmation shows for answering request with option, and with guidance
/// when the user guides the agent, and the fingerprint of that text (its SHA-256); None for an option
/// the request doesn't offer, or guidance with an option that doesn't reject the call once.
pub fn shown(request: &Value, option: &str, guidance: Option<&str>) -> Option<(String, String)> {
    let chosen = request["options"]
        .as_array()?
        .iter()
        .find(|o| o["option_id"] == option)?;
    let mut shown = json!({
        "review": request["review"],
        "run_id": request["run_id"],
        "agent_asks": request["title"],
        "detail": request["detail"],
        "answer": chosen["label"],
        "option_id": option,
        "kind": chosen["kind"],
    });
    if let Some(guidance) = guidance {
        if chosen["kind"] != GUIDE_KIND {
            return None;
        }
        shown["guidance"] = json!(guidance);
    }
    let text = fsx::pretty(&shown);
    let fingerprint = prompting_time_plugin::confirm::fingerprint(&text);
    Some((text, fingerprint))
}

/// An answer whooper approval saved: the option, the fingerprint the user confirmed, and the user's
/// guidance, if they guided the agent.
pub struct Answer {
    pub option: String,
    pub fingerprint: String,
    pub guidance: Option<String>,
}

/// The answer whooper approval saved for request id, which the answer file then leaves.
pub fn take_answer(folder: &Path, id: &str) -> Option<Answer> {
    let file = answer_file(folder, id);
    let text = fsx::read_text(&file)?;
    let _ = fs::remove_file(&file);
    let answer: Value = serde_json::from_str(&text).ok()?;
    Some(Answer {
        option: answer["option_id"].as_str()?.to_string(),
        fingerprint: answer["fingerprint"].as_str()?.to_string(),
        guidance: answer["guidance"].as_str().map(str::to_string),
    })
}

/// Whether answer answers request: one of its options, with the fingerprint of request answered so,
/// guidance included.
pub fn answers(request: &Value, answer: &Answer) -> bool {
    shown(request, &answer.option, answer.guidance.as_deref())
        .is_some_and(|(_, fingerprint)| fingerprint == answer.fingerprint)
}

/// Forgets approval id, answered or ended with its turn.
pub fn done(folder: &Path, id: &str) {
    for file in [
        request_file(folder, id),
        shown_file(folder, id),
        answer_file(folder, id),
    ] {
        let _ = fs::remove_file(file);
    }
    // Once the review's last approval goes, its folder goes too.
    let _ = fs::remove_dir(folder);
}

/// The approvals review run_id waits on, oldest first.
pub fn waiting(state: &Path, run_id: &str) -> Vec<Value> {
    let mut found: Vec<Value> = fsx::entries(&folder(state, run_id))
        .into_iter()
        .filter_map(|path| {
            let name = fsx::name_of(&path);
            let id = name.strip_suffix(".json")?;
            is_id(id).then(|| fsx::read_json(&path).filter(Value::is_object))?
        })
        .collect();
    found.sort_by(|a, b| {
        a["asked_at"]
            .as_str()
            .cmp(&b["asked_at"].as_str())
            .then(a["id"].as_str().cmp(&b["id"].as_str()))
    });
    found
}

/// whooper approval <run-id> <id> <option-id> [--guide <text>] [--print | --expect <sha256>]: answers
/// approval id that review run-id's agent waits on with one of its options; with --guide, rejects the
/// call once and gives the agent text as its next message. Refuses an approval the review does not
/// wait on, an option the approval does not offer, empty guidance, and guidance with an option that
/// doesn't reject the call once. Prompting Time confirms it as it confirms a submit, since an
/// approval is what lets the agent run the call: --print writes what the confirmation shows (shown:
/// the review, what the agent asks to run, the answer, and the guidance) to <id>.request.json, prints
/// its fingerprint, and answers nothing; with --expect, a request rebuilt now whose fingerprint
/// differs answers nothing and exits CHANGED_EXIT. The answer names the option, the guidance, and the
/// fingerprint, which the session checks against its own request.
pub fn command(
    state: &Path,
    run_id: &str,
    id: &str,
    option: &str,
    guidance: Option<&str>,
    print: bool,
    expect: Option<&str>,
) -> Result<()> {
    let command = "whooper approval";
    crate::status::run_dir(state, run_id, command)?;
    if guidance.is_some_and(|g| g.trim().is_empty()) {
        fail!("{command}: nothing answered: --guide needs the text the agent gets")
    }
    let folder = folder(state, run_id);
    let record = is_id(id)
        .then(|| fsx::read_json(&request_file(&folder, id)))
        .flatten();
    let Some(record) = record else {
        fail!("{command}: nothing answered: review {run_id} waits on no approval {id}")
    };
    let Some((text, fingerprint)) = shown(&record, option, guidance) else {
        let options = record["options"].as_array().cloned().unwrap_or_default();
        if guidance.is_some() && options.iter().any(|o| o["option_id"] == option) {
            fail!(
                "{command}: nothing answered: --guide answers with the option of kind {GUIDE_KIND}, which rejects the call once, and {option} is not it"
            )
        }
        let ids: Vec<&str> = options
            .iter()
            .filter_map(|o| o["option_id"].as_str())
            .collect();
        fail!(
            "{command}: nothing answered: approval {id} has no option {option}; it has {}",
            ids.join(", ")
        )
    };
    if let Some(expect) = expect.filter(|e| *e != fingerprint) {
        return Err(Exit::new(
            crate::submit::CHANGED_EXIT,
            format!(
                "{command}: nothing answered: the request changed since --print showed it, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            ),
        ));
    }
    if print {
        let file = shown_file(&folder, id);
        write_private(&file, &text)?;
        println!(
            "printed the request to {}; nothing answered",
            file.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    let mut answer = json!({"option_id": option, "fingerprint": fingerprint});
    if let Some(guidance) = guidance {
        answer["guidance"] = json!(guidance);
    }
    write_private(&answer_file(&folder, id), &answer.to_string())?;
    let label = serde_json::from_str::<Value>(&text).unwrap_or_default()["answer"]
        .as_str()
        .unwrap_or(option)
        .to_string();
    let label = if guidance.is_some() {
        format!("{label}, with your guidance")
    } else {
        label
    };
    println!(
        "Answered {}: {label}",
        record["title"].as_str().unwrap_or("the approval")
    );
    Ok(())
}
