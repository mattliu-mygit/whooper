//! The approvals a review's agent waits on at [agents.<agent>] review_level ask (src/agent/session.rs),
//! one file each in the review's run folder, approvals/<id>.json, which whooper status lists in the
//! running review's progress for the queue and the review's page. whooper approval <run-id> <id>
//! <option-id>, the page's answer once Prompting Time confirmed it (command), writes approvals/<id>.answer, which the review reads, sends to the
//! agent, and then deletes both files. The id is a number the review's process counts up, so the
//! sessions of a review with several never share one.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{self, Exit, Result};

/// The folder in a review's run folder that holds its waiting approvals.
pub const DIR: &str = "approvals";

fn request(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.json"))
}

fn answer_file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.answer"))
}

/// Saves the approval id that the agent asks for in folder, with its title, detail, and options, as
/// eevee reports them, and when it asked.
pub fn ask(
    folder: &Path,
    id: &str,
    title: &str,
    detail: Option<&str>,
    options: &[eevee::events::ApprovalOption],
) -> Result<()> {
    fs::create_dir_all(folder)?;
    let record = json!({
        "id": id,
        "title": title,
        "detail": detail,
        "options": options,
        "asked_at": jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    });
    fsx::write_file(&request(folder, id), &fsx::pretty(&record), false)?;
    Ok(())
}

/// The option the user chose for approval id, once whooper approval saved it.
pub fn answer(folder: &Path, id: &str) -> Option<String> {
    fsx::read_text(&answer_file(folder, id)).map(|t| t.trim().to_string())
}

/// Forgets approval id, answered or cancelled as its turn ended.
pub fn done(folder: &Path, id: &str) {
    let _ = fs::remove_file(request(folder, id));
    let _ = fs::remove_file(answer_file(folder, id));
}

/// The approvals the review in run waits on, oldest first.
pub fn waiting(run: &Path) -> Vec<Value> {
    let mut found: Vec<(u64, Value)> = fsx::entries(&run.join(DIR))
        .into_iter()
        .filter_map(|path| {
            let name = fsx::name_of(&path);
            let n = name.strip_suffix(".json")?.parse::<u64>().ok()?;
            Some((n, fsx::read_json(&path).filter(Value::is_object)?))
        })
        .collect();
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, v)| v).collect()
}

/// The file whooper approval --print writes its request to, in the run folder, whose SHA-256 is the
/// fingerprint Prompting Time's confirmation shows it by.
const REQUEST_FILE: &str = "approval-request.json";

/// whooper approval <run-id> <id> <option-id> [--print | --expect <sha256>]: answers approval id that
/// review run-id's agent waits on with one of its options. Refuses an approval the review does not
/// wait on, and an option the approval does not offer. Prompting Time confirms it as it confirms a
/// submit, since an approval is what lets the agent run the call: --print writes the request (the
/// review, what the agent asks to do, and the answer) to REQUEST_FILE, prints its fingerprint, and
/// answers nothing; with --expect, a request rebuilt now whose fingerprint differs answers nothing
/// and exits CHANGED_EXIT.
pub fn command(
    state: &Path,
    run_id: &str,
    id: &str,
    option: &str,
    print: bool,
    expect: Option<&str>,
) -> Result<()> {
    let command = "whooper approval";
    let run = crate::status::run_dir(state, run_id, command)?;
    let folder = run.join(DIR);
    let record = id
        .parse::<u64>()
        .ok()
        .and_then(|_| fsx::read_json(&request(&folder, id)));
    let Some(record) = record else {
        fail!("{command}: nothing answered: review {run_id} waits on no approval {id}")
    };
    let options = record["options"].as_array().cloned().unwrap_or_default();
    let Some(chosen) = options.iter().find(|o| o["option_id"] == option) else {
        let ids: Vec<&str> = options
            .iter()
            .filter_map(|o| o["option_id"].as_str())
            .collect();
        fail!(
            "{command}: nothing answered: approval {id} has no option {option}; it has {}",
            ids.join(", ")
        )
    };
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let review = match (ran["repo"].as_str(), ran["pr"].as_i64()) {
        (Some(repo), Some(pr)) => format!("{repo}#{pr}"),
        _ => run_id.to_string(),
    };
    let label = chosen["label"].as_str().unwrap_or(option);
    let asked = json!({
        "review": review,
        "run_id": run_id,
        "agent_asks": record["title"],
        "detail": record["detail"],
        "answer": label,
        "option_id": option,
        "kind": chosen["kind"],
    });
    let printed = fsx::pretty(&asked);
    let fingerprint = crate::review_message::digest(&printed);
    if let Some(expect) = expect.filter(|e| *e != fingerprint) {
        return Err(Exit::new(
            crate::submit::CHANGED_EXIT,
            format!(
                "{command}: nothing answered: the request changed since --print showed it, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            ),
        ));
    }
    let request_file = run.join(REQUEST_FILE);
    fsx::write_file(&request_file, &printed, false)?;
    if print {
        println!(
            "printed the request to {}; nothing answered",
            request_file.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    fsx::write_file(&answer_file(&folder, id), option, false)?;
    println!(
        "Answered {}: {label}",
        record["title"].as_str().unwrap_or("the approval")
    );
    Ok(())
}
