//! whooper review-message: reads, and replaces, the message of the review whooper submit posted, on
//! GitHub, as the user. show reads it from GitHub now; edit replaces it, after the same --print and
//! --expect confirmation submit has, and records each edit in submit.json's message_edits. GitHub
//! won't add a message to a review submitted without one, so comment posts the text as a comment on
//! the PR instead, recorded in submit.json's added_comments.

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

/// The file comment --print writes its request to, in the run folder, as REQUEST_FILE is for edit.
const COMMENT_REQUEST_FILE: &str = "pr-comment-request.json";

/// The review whooper submit posted from a run, as submit.json records it.
pub(crate) struct Posted {
    pub(crate) run: PathBuf,
    pub(crate) repo: String,
    pub(crate) pr: String,
    pub(crate) review_id: i64,
    pub(crate) url: String,
    pub(crate) submit: Object,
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
pub(crate) fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The review run_id's submit posted, or why there is none to edit: no submit.json, a submit still
/// posting, or one that posted only thread replies.
pub(crate) fn posted(state: &Path, run_id: &str, command: &str) -> Result<Posted> {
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

/// The text whooper review-message edit or comment posts, as an argument or in a file, and the
/// --print and --expect of Prompting Time's confirmation.
pub struct Message {
    pub text: Option<String>,
    pub file: Option<PathBuf>,
    pub print: bool,
    pub expect: Option<String>,
}

/// What GitHub answers a PUT of a message for a review submitted without one, in its 422.
const NO_BODY_TO_EDIT: &str = "Could not edit a review with a missing body";

/// The refusal for a review GitHub has without a message, which GitHub won't add one to.
fn no_message_to_edit(command: &str, run_id: &str) -> Exit {
    Exit::new(
        1,
        format!(
            "{command}: nothing posted: GitHub can't add a message to a review that was submitted without one. Post the text as a comment on the PR instead: whooper review-message comment {run_id} <text>"
        ),
    )
}

/// The message's text, as written but for the blanks it ends with; refuses an empty one, saying
/// `empty` for why.
pub(crate) fn text_of(message: &Message, command: &str, empty: &str) -> Result<String> {
    // Arguments that end with --message, or with no text, take the --print or --expect Prompting
    // Time adds after them as the text, as the text takes values that start with "-": refused, so
    // nothing posts without the user's confirmation.
    if let Some(flag) = message.text.as_deref().filter(|t| {
        ["--print", "--expect"].iter().any(|f| {
            t.strip_prefix(f)
                .is_some_and(|r| r.is_empty() || r.starts_with('='))
        })
    }) {
        fail!(
            "{command}: nothing posted: the text or --message is missing, so {flag}, the confirmation's own flag, came in its place"
        );
    }
    let text = match (&message.text, &message.file) {
        (Some(text), None) => text.clone(),
        (None, Some(file)) => fs::read_to_string(file)
            .map_err(|e| Exit::new(1, format!("{command}: cannot read {}: {e}", file.display())))?,
        _ => fail!("{command}: give the text as an argument or with --file, not both"),
    };
    let text = text.trim_end().to_string();
    if text.trim().is_empty() {
        fail!("{command}: nothing posted: {empty}");
    }
    Ok(text)
}

/// Writes request to file in the run folder, as submit does: with --print, prints its fingerprint
/// (the SHA-256 of these exact bytes) and returns false, so nothing posts; with an --expect that
/// isn't the fingerprint, refuses with CHANGED_EXIT; else returns true, as the request Prompting
/// Time's confirmation showed is the one about to post.
pub(crate) fn confirmed(
    run: &Path,
    file: &str,
    request: &Value,
    message: &Message,
    command: &str,
) -> Result<bool> {
    let printed = fsx::pretty(request);
    let fingerprint = digest(&printed);
    if let Some(expect) = &message.expect
        && *expect != fingerprint
    {
        return Err(Exit::new(
            CHANGED_EXIT,
            format!(
                "{command}: nothing posted: the request changed since --print showed it, as the text or what Whooper read from GitHub changed, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            ),
        ));
    }
    let request_file = run.join(file);
    eevee_os::fs::write_atomic(&request_file, printed.as_bytes(), 0o600)?;
    if message.print {
        println!(
            "printed the request to {}; nothing posted",
            request_file.display()
        );
        println!("fingerprint: {fingerprint}");
        return Ok(false);
    }
    Ok(true)
}

/// Appends entry to the list under key in the run's submit.json. Two posts from one run at once both
/// reach GitHub; the folder lock keeps both in the list.
pub(crate) fn record(p: Posted, key: &str, entry: Value) -> Result<()> {
    let _lock = crate::lock::folder(&p.run)?;
    let mut submit = read_object(&p.run.join("submit.json")).unwrap_or(p.submit);
    match submit.get_mut(key).and_then(Value::as_array_mut) {
        Some(list) => list.push(entry),
        None => {
            submit.insert(key.into(), json!([entry]));
        }
    }
    eevee_os::fs::write_atomic(
        &p.run.join("submit.json"),
        fsx::pretty(&Value::Object(submit)).as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// whooper review-message edit: replaces the posted review's message on GitHub with the text, as
/// written but for the blanks it ends with: no "AI comment (vetted)" is added, and one the text keeps
/// stays. It refuses what show refuses; an empty text, and a review GitHub has without a message,
/// since GitHub can't add a message to a review that has none (comment posts the text instead); with
/// CHANGED_EXIT, a message that changed on GitHub since show printed `was`, and a request whose
/// fingerprint isn't --expect's; and a text GitHub's message already says. It writes the request, the
/// review and the message it replaces with the new one, to REQUEST_FILE, and with --print stops there;
/// else it PUTs the message and appends the edit (at, old, new) to submit.json's message_edits.
pub fn edit(state: &Path, run_id: &str, message: &Message, was: Option<&str>) -> Result<()> {
    let command = "whooper review-message";
    let text = text_of(
        message,
        command,
        "the new message is empty, and GitHub can't add a message back to a review left without one",
    )?;
    let p = posted(state, run_id, command)?;
    let review = on_github(&p, command)?;
    let current = review["body"].as_str().unwrap_or_default().to_string();
    if let Some(was) = was
        && was != digest(&current)
    {
        return Err(Exit::new(
            CHANGED_EXIT,
            format!(
                "{command}: nothing posted: the review's message changed on GitHub since you opened it, so saving would overwrite that change. It now says:\n{current}"
            ),
        ));
    }
    if current.trim().is_empty() {
        return Err(no_message_to_edit(command, run_id));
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
    if !confirmed(&p.run, REQUEST_FILE, &request, message, command)? {
        return Ok(());
    }
    match gh::update_review_body(&p.repo, &p.pr, p.review_id, &text) {
        Ok(_) => {}
        // GitHub's copy lost its message after the read above.
        Err(said) if said.contains(NO_BODY_TO_EDIT) => {
            return Err(no_message_to_edit(command, run_id));
        }
        Err(said) => fail!(
            "{command}: saving the message on GitHub failed; unless GitHub answered with an error, check the review before saving again:\n{said}"
        ),
    }
    let url = p.url.clone();
    let edit = json!({"at": fsx::iso(&fsx::now_utc()), "old": current, "new": text});
    record(p, "message_edits", edit)?;
    println!("saved the review's message on GitHub: {url}");
    Ok(())
}

/// whooper review-message comment: posts the text, as written but for the blanks it ends with, as a
/// comment in the conversation of the PR whose review the run posted, for a review submitted without
/// a message, which GitHub won't add one to. It refuses an empty text and what posted refuses, and
/// confirms as edit does, with COMMENT_REQUEST_FILE; then it appends the comment (at, body, url) to
/// submit.json's added_comments.
pub fn comment(state: &Path, run_id: &str, message: &Message) -> Result<()> {
    let command = "whooper review-message comment";
    let text = text_of(message, command, "the comment is empty")?;
    let p = posted(state, run_id, command)?;
    let request = json!({"repo": p.repo, "pr": p.pr, "body": text});
    if !confirmed(&p.run, COMMENT_REQUEST_FILE, &request, message, command)? {
        return Ok(());
    }
    let response = match gh::post_issue_comment(&p.repo, &p.pr, &text) {
        Ok(response) => response,
        Err(said) => fail!(
            "{command}: posting the comment failed; unless GitHub answered with an error, check the PR before posting again:\n{said}"
        ),
    };
    let url = response["html_url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let entry = json!({"at": fsx::iso(&fsx::now_utc()), "body": text, "url": url});
    record(p, "added_comments", entry)?;
    println!("posted the comment on the PR: {url}");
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
