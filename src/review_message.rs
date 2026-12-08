//! whooper review-message: reads, and replaces, the message of the review whooper submit posted, on
//! GitHub, as the user. show reads it from GitHub now; edit replaces it, after the same --print and
//! --expect confirmation submit has, and records each edit in submit.json's message_edits.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fail;
use crate::fsx::{self, Exit, Object, Result, read_object, str_of};
use crate::gh;
use crate::status::run_dir;
use crate::submit::CHANGED_EXIT;

/// The file edit --print writes the request to, in the run folder, whose SHA-256 is the fingerprint
/// Prompting Time's confirmation shows it by.
const REQUEST_FILE: &str = "message-edit-request.json";

/// The review whooper submit posted from a run, as submit.json records it.
struct Posted {
    run: PathBuf,
    repo: String,
    pr: String,
    review_id: i64,
    url: String,
    submit: Object,
}

/// The posted review's message as Whooper last set it: the newest edit's, else the one submit posted.
pub fn message_now(submit: &Object) -> Option<&str> {
    submit
        .get("message_edits")
        .and_then(Value::as_array)
        .and_then(|edits| edits.last())
        .and_then(|edit| edit["new"].as_str())
        .or(submit["request"]["body"].as_str())
}

/// Whether two messages say the same, as GitHub may store one with \r\n line ends and without the
/// blanks it ends with.
fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.replace("\r\n", "\n").trim_end().to_string();
    plain(a) == plain(b)
}

/// The SHA-256 of a message as GitHub has it, which show prints as `was` and edit --was compares.
fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The review run_id's submit posted, or why there is none to edit: no submit.json, a submit still
/// posting, or one that posted only thread replies.
fn posted(state: &Path, run_id: &str, command: &str) -> Result<Posted> {
    let given = run_dir(state, run_id, command)?;
    let run = fs::canonicalize(&given).unwrap_or(given);
    let Some(item) = read_object(&run.join("run.json"))
        .filter(|i| i.contains_key("repo") && i.contains_key("pr"))
    else {
        fail!("{command}: cannot read {}", run.join("run.json").display())
    };
    let Some(submit) = read_object(&run.join("submit.json")) else {
        fail!(
            "{command}: nothing was posted from {run_id}: it has no submit.json; submit the review first"
        )
    };
    if str_of(&submit, "status") != Some("posted") {
        fail!(
            "{command}: the submit of {run_id} is posting or did not finish, so Whooper doesn't know the review GitHub has; check the PR"
        );
    }
    let Some(review_id) = submit["response"]["id"].as_i64() else {
        fail!(
            "{command}: the submit of {run_id} posted only thread replies, no review, so there is no review message to edit"
        )
    };
    Ok(Posted {
        repo: str_of(&item, "repo").unwrap_or_default().to_string(),
        pr: item["pr"].to_string(),
        review_id,
        url: submit["response"]["html_url"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        submit,
        run,
    })
}

/// The posted review as GitHub has it now, or why it can't be edited: GitHub has no such review any
/// more, or it was dismissed. A merged or closed PR's review can still be edited.
fn on_github(p: &Posted, command: &str) -> Result<Value> {
    let review = match gh::review(&p.repo, &p.pr, p.review_id) {
        Ok(review) => review,
        Err(said) if said.contains("(HTTP 404)") => fail!(
            "{command}: GitHub has no review {} on {}#{} any more, so there is no message to edit",
            p.review_id,
            p.repo,
            p.pr
        ),
        Err(said) => fail!(
            "{command}: couldn't read the review from GitHub: {}",
            said.trim()
        ),
    };
    if review["state"] == "DISMISSED" {
        fail!(
            "{command}: the review was dismissed on GitHub, so Whooper leaves its message as it is"
        );
    }
    Ok(review)
}

/// whooper review-message show: the posted review as GitHub has it now, with its message (body), the
/// message as Whooper last set it (posted), whether someone changed it on GitHub since
/// (changed_on_github), the SHA-256 of GitHub's message for edit --was (was), and the edits Whooper
/// made.
pub fn show(state: &Path, run_id: &str) -> Result<Value> {
    let command = "whooper review-message";
    let p = posted(state, run_id, command)?;
    let review = on_github(&p, command)?;
    let body = review["body"].as_str().unwrap_or_default();
    let posted = message_now(&p.submit).unwrap_or_default();
    Ok(json!({
        "run_id": run_id,
        "review_id": p.review_id,
        "url": p.url,
        "event": p.submit["request"]["event"],
        "state": review["state"],
        "body": body,
        "posted": posted,
        "changed_on_github": !same(body, posted),
        "was": digest(body),
        "edits": p.submit.get("message_edits").cloned().unwrap_or(json!([])),
    }))
}

/// The flags whooper review-message edit takes.
pub struct EditFlags {
    pub text: Option<String>,
    pub file: Option<PathBuf>,
    pub was: Option<String>,
    pub print: bool,
    pub expect: Option<String>,
}

/// whooper review-message edit: replaces the posted review's message on GitHub with the text, as
/// written but for the blanks it ends with: no "AI comment (vetted)" is added, and one the text keeps
/// stays. It refuses what show refuses; with CHANGED_EXIT, a message that changed on GitHub since show
/// printed --was, and a request whose fingerprint isn't --expect's; and a text GitHub's message already
/// says. It writes the request, the review and the message it replaces with the new one, to
/// REQUEST_FILE, and with --print stops there; else it PUTs the message and appends the edit (at, old,
/// new) to submit.json's message_edits.
pub fn edit(state: &Path, run_id: &str, flags: &EditFlags) -> Result<()> {
    let command = "whooper review-message";
    let text = match (&flags.text, &flags.file) {
        (Some(text), None) => text.clone(),
        (None, Some(file)) => fs::read_to_string(file)
            .map_err(|e| Exit::new(1, format!("{command}: cannot read {}: {e}", file.display())))?,
        _ => fail!("{command}: give the new message as text or with --file, not both"),
    };
    let text = text.trim_end().to_string();
    let p = posted(state, run_id, command)?;
    let review = on_github(&p, command)?;
    let current = review["body"].as_str().unwrap_or_default().to_string();
    if let Some(was) = &flags.was
        && *was != digest(&current)
    {
        return Err(Exit::new(
            CHANGED_EXIT,
            format!(
                "{command}: nothing posted: the review's message changed on GitHub since you opened it, so saving would overwrite that change. It now says:\n{current}"
            ),
        ));
    }
    if same(&current, &text) {
        fail!("{command}: nothing posted: the review's message on GitHub already says that");
    }
    let request = json!({
        "review_id": p.review_id,
        "url": p.url,
        "body": text,
        "replaces": current,
    });
    // As for submit: the fingerprint names these exact bytes, so the edit Prompting Time runs after its
    // confirmation, with --expect, posts nothing the user did not see.
    let printed = fsx::pretty(&request);
    let fingerprint = digest(&printed);
    if let Some(expect) = &flags.expect
        && *expect != fingerprint
    {
        return Err(Exit::new(
            CHANGED_EXIT,
            format!(
                "{command}: nothing posted: the message or GitHub's copy of it changed since --print showed the edit, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            ),
        ));
    }
    let request_file = p.run.join(REQUEST_FILE);
    fsx::write_file(&request_file, &printed, false)?;
    if flags.print {
        println!(
            "printed the request to {}; nothing posted",
            request_file.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    if let Err(said) = gh::update_review_body(&p.repo, &p.pr, p.review_id, &text) {
        fail!(
            "{command}: saving the message on GitHub failed; unless GitHub answered with an error, check the review before saving again:\n{said}"
        );
    }
    // Two edits of one review at once both reach GitHub, the later winning there; the folder lock keeps
    // both in message_edits.
    let _lock = fsx::folder_lock(&p.run)?;
    let mut submit = read_object(&p.run.join("submit.json")).unwrap_or(p.submit);
    let edit = json!({"at": fsx::iso(&fsx::now_utc()), "old": current, "new": text});
    match submit
        .get_mut("message_edits")
        .and_then(Value::as_array_mut)
    {
        Some(edits) => edits.push(edit),
        None => {
            submit.insert("message_edits".into(), json!([edit]));
        }
    }
    fsx::write_file(
        &p.run.join("submit.json"),
        &fsx::pretty(&Value::Object(submit)),
        false,
    )?;
    println!("saved the review's message on GitHub: {}", p.url);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_now_is_the_newest_edits_else_the_one_submit_posted() {
        let posted = json!({"request": {"body": "Posted."}});
        assert_eq!(message_now(posted.as_object().unwrap()), Some("Posted."));
        let edited = json!({"request": {"body": "Posted."},
            "message_edits": [{"old": "Posted.", "new": "First."}, {"old": "First.", "new": ""}]});
        assert_eq!(message_now(edited.as_object().unwrap()), Some(""));
    }
}
