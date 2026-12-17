//! The approvals a review's agent waits on at [agents.<agent>] review_level ask (src/agent/session.rs),
//! one file each in the review's run folder, approvals/<id>.json, which whooper status lists in the
//! running review's progress for the queue and the review's page. whooper approval <run-id> <id>
//! <option-id>, the page's answer, writes approvals/<id>.answer, which the review reads, sends to the
//! agent, and then deletes both files. The id is a number the review's process counts up, so the
//! sessions of a review with several never share one.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{self, Result};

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

/// whooper approval <run-id> <id> <option-id>: answers approval id that review run-id's agent waits
/// on with one of its options. Refuses an approval the review does not wait on, and an option the
/// approval does not offer.
pub fn command(state: &Path, run_id: &str, id: &str, option: &str) -> Result<()> {
    let run = crate::status::run_dir(state, run_id, "whooper approval")?;
    let folder = run.join(DIR);
    let record = id
        .parse::<u64>()
        .ok()
        .and_then(|_| fsx::read_json(&request(&folder, id)));
    let Some(record) = record else {
        fail!("whooper approval: review {run_id} waits on no approval {id}")
    };
    let options: Vec<&str> = record["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["option_id"].as_str())
        .collect();
    if !options.contains(&option) {
        fail!(
            "whooper approval: approval {id} has no option {option}; it has {}",
            options.join(", ")
        )
    }
    fsx::write_file(&answer_file(&folder, id), option, false)?;
    let label = record["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o["option_id"] == option)
        .and_then(|o| o["label"].as_str())
        .unwrap_or(option);
    println!(
        "Answered {}: {label}",
        record["title"].as_str().unwrap_or("the approval")
    );
    Ok(())
}
