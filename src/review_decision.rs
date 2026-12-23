//! whooper review-decision: changes the decision of the review whooper submit posted, as the user,
//! on GitHub, which can't change a submitted review's state. Approve, on a review that does not
//! approve, posts a new review that approves the PR at its head now. Withdraw, on one that approves,
//! dismisses the approval; GitHub lets only admins and the people a protected branch's rules name
//! dismiss a review, so when it refuses (HTTP 403 or 422), withdraw requests changes instead, a new
//! review that replaces the approval. Both confirm with --print and --expect, as submit does, and
//! record each change in submit.json's decision_changes; show reads what they need and posts nothing.
//!
//! The review's decision is the newest change's, else the event submit posted (decision). Follow-ups
//! and the lists read it: a withdrawn approval is no approval, so its PR gets follow-ups again, and an
//! approval made here ends them as one submit posted does.

use std::path::Path;

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{self, Exit, Object, Result};
use crate::gh;
use crate::review_message::{Message, Posted, confirmed, posted, record, text_of};
use crate::submit::CHANGED_EXIT;

/// The list in submit.json that holds each change of the review's decision, oldest first: at, from,
/// to, method (approve, dismiss, or request_changes), the review_id and url of the review it posted or
/// dismissed, the commit_id that review is on, the message, and for request_changes, dismiss_refused,
/// what GitHub said when it refused to dismiss the approval.
pub const CHANGES: &str = "decision_changes";

/// The file approve --print writes its request to, in the run folder.
const APPROVE_REQUEST: &str = "approve-request.json";
/// The file withdraw --print writes its request to, in the run folder.
const WITHDRAW_REQUEST: &str = "withdraw-request.json";

fn newest_change(submit: &Object) -> Option<&Value> {
    submit
        .get(CHANGES)
        .and_then(Value::as_array)
        .and_then(|c| c.last())
}

/// The decision the user's posted review stands at now: the newest change's `to`, else the event
/// submit posted. COMMENT, APPROVE, REQUEST_CHANGES (an approval withdrawn by requesting changes), or
/// DISMISSED (an approval withdrawn by dismissing it).
pub fn decision(submit: &Object) -> &str {
    newest_change(submit)
        .and_then(|c| c["to"].as_str())
        .or(submit.get("request").and_then(|r| r["event"].as_str()))
        .unwrap_or("COMMENT")
}

/// The commit the decision is on: the newest change's commit_id, else the one submit posted at.
pub fn decision_head(submit: &Object) -> Option<&str> {
    newest_change(submit)
        .and_then(|c| c["commit_id"].as_str())
        .or(posted_commit(submit))
}

/// The commit submit posted the review on: the head its push of the fixes made, else the request's,
/// the head the review read, which the request keeps, as its fingerprint names it.
fn posted_commit(submit: &Object) -> Option<&str> {
    let fixes = submit.get("fixes").and_then(|f| f["head"].as_str());
    fixes.or(submit.get("request").and_then(|r| r["commit_id"].as_str()))
}

/// When the user last decided: the newest change's time, else when GitHub says submit posted the
/// review; None when neither is known.
pub fn decided_at(submit: &Object) -> Option<Timestamp> {
    newest_change(submit)
        .and_then(|c| c["at"].as_str())
        .or(submit
            .get("response")
            .and_then(|r| r["submitted_at"].as_str()))
        .and_then(fsx::parse_time)
}

/// The commit the review submit posted was on.
fn reviewed_commit(submit: &Object) -> &str {
    posted_commit(submit).unwrap_or_default()
}

/// The review that holds the approval, as (review ID, URL), for a decision of APPROVE: the newest
/// review approve posted, else the one submit posted.
fn approval(p: &Posted) -> (i64, String) {
    match newest_change(&p.submit).filter(|c| c["method"] == "approve") {
        Some(c) => (
            c["review_id"].as_i64().unwrap_or(p.review_id),
            c["url"].as_str().unwrap_or_default().to_string(),
        ),
        None => (p.review_id, p.url.clone()),
    }
}

/// The PR's head commit on GitHub now.
fn head_now(p: &Posted, command: &str) -> Result<String> {
    gh::head(&p.repo, &p.pr).map_err(|e| {
        Exit::new(
            1,
            format!(
                "{command}: couldn't read the PR's head from GitHub: {}",
                e.message.trim()
            ),
        )
    })
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

/// whooper review-decision show: the posted review's decision now (decision), the button the page
/// offers for it (offers: withdraw for an approval, else approve), the commit the posted review was
/// on (reviewed_commit), the PR's head on GitHub now (pr_head), which an approval would approve,
/// whether they differ (head_moved), and the changes made. Reads GitHub; posts nothing.
pub fn show(state: &Path, run_id: &str) -> Result<Value> {
    let command = "whooper review-decision";
    let p = posted(state, run_id, command)?;
    let head = head_now(&p, command)?;
    let reviewed = reviewed_commit(&p.submit);
    let now = decision(&p.submit);
    Ok(json!({
        "run_id": run_id,
        "review_id": p.review_id,
        "url": p.url,
        "decision": now,
        "offers": if now == "APPROVE" { "withdraw" } else { "approve" },
        "reviewed_commit": reviewed,
        "pr_head": head,
        "head_moved": reviewed != head,
        "changes": p.submit.get(CHANGES).cloned().unwrap_or(json!([])),
    }))
}

/// whooper review-decision approve: posts a new review that approves the PR at its head on GitHub
/// now, with the message when there is one, for a posted review whose decision is not APPROVE. It
/// refuses an approval, and with CHANGED_EXIT, a head other than `head`, the one the user saw, and a
/// request whose fingerprint isn't --expect's. The request, in APPROVE_REQUEST, says the commit it
/// approves and, when that is not the commit the posted review was on, a note saying so; --print
/// stops there. Then it records the change (method approve) in submit.json's decision_changes. login,
/// [user] github_login, is the login it posts as: GitHub refuses an approval of one's own PR, so it
/// refuses one of a PR login wrote (submit::own_pr) before it reads GitHub.
pub fn approve(
    state: &Path,
    run_id: &str,
    login: &str,
    message: &Message,
    head: Option<&str>,
) -> Result<()> {
    let command = "whooper review-decision approve";
    let body = match (&message.text, &message.file) {
        (None, None) => String::new(),
        (Some(text), None) if text.trim().is_empty() => String::new(),
        _ => text_of(message, command, "")?,
    };
    let p = posted(state, run_id, command)?;
    let from = decision(&p.submit).to_string();
    if from == "APPROVE" {
        fail!(
            "{command}: nothing posted: your review already approves the PR; withdraw takes the approval back"
        );
    }
    if crate::submit::own_pr(&p.run, login) {
        fail!(
            "{command}: nothing posted: GitHub doesn't let you approve your own pull request, and {login} wrote this one. Your review stays as posted."
        );
    }
    let commit = head_now(&p, command)?;
    if let Some(seen) = head
        && seen != commit
    {
        return Err(Exit::new(
            CHANGED_EXIT,
            format!(
                "{command}: nothing posted: the PR's head moved since you opened it: it is now {commit}, not {seen}. Look again at what you approve."
            ),
        ));
    }
    let reviewed = reviewed_commit(&p.submit);
    let mut github = json!({"commit_id": commit, "event": "APPROVE"});
    if !body.is_empty() {
        github["body"] = json!(body);
    }
    let mut request = json!({"repo": p.repo, "pr": p.pr, "replaces": from,
                             "reviewed_commit": reviewed, "review": github});
    if reviewed != commit {
        request["note"] = json!(format!(
            "This approves {}, the PR's head now, which is not {}, the commit your review was on.",
            short(&commit),
            short(reviewed)
        ));
    }
    if !confirmed(&p.run, APPROVE_REQUEST, &request, message, command)? {
        return Ok(());
    }
    let response = match gh::post_review(&p.repo, &p.pr, &request["review"]) {
        Ok(response) => response,
        Err(said) => fail!(
            "{command}: approving failed; unless GitHub answered with an error, check the PR before approving again:\n{said}"
        ),
    };
    let url = response["html_url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let change = json!({"at": fsx::iso(&fsx::now_utc()), "from": from, "to": "APPROVE",
                        "method": "approve", "review_id": response["id"], "url": url,
                        "commit_id": commit, "message": body});
    record(p, CHANGES, change)?;
    println!("Approved the PR on GitHub at {}: {url}", short(&commit));
    Ok(())
}

/// Whether gh's words say GitHub refused a dismissal, as it does for someone a protected branch does
/// not let dismiss reviews: HTTP 403 or 422.
fn refused(said: &str) -> bool {
    said.contains("(HTTP 403)") || said.contains("(HTTP 422)")
}

/// What GitHub said in gh's words, as "HTTP 403: Must have admin rights to Repository.": its status
/// and the message of the JSON it answered with, else gh's first line.
fn github_says(said: &str) -> String {
    let status = said
        .split("(HTTP ")
        .nth(1)
        .and_then(|rest| rest.split(')').next());
    let message = said.lines().find_map(|line| {
        serde_json::from_str::<Value>(line.trim()).ok()?["message"]
            .as_str()
            .map(String::from)
    });
    match (status, message) {
        (Some(status), Some(message)) => format!("HTTP {status}: {message}"),
        _ => said.lines().next().unwrap_or_default().trim().to_string(),
    }
}

/// whooper review-decision withdraw: takes back the approval of a posted review whose decision is
/// APPROVE, with the message, which GitHub requires for both ways. It reads the approving review from
/// GitHub first and refuses one GitHub no longer shows as approved, and confirms as approve does, with
/// WITHDRAW_REQUEST, which holds both steps. Then it dismisses the approval (method dismiss, to
/// DISMISSED); when GitHub refuses that (refused), it posts a review that requests changes at the PR's
/// head, which replaces the approval (method request_changes, to REQUEST_CHANGES, dismiss_refused
/// saying why). It records the change in submit.json's decision_changes and prints which it did.
pub fn withdraw(state: &Path, run_id: &str, message: &Message) -> Result<()> {
    let command = "whooper review-decision withdraw";
    let text = text_of(
        message,
        command,
        "GitHub requires a message to dismiss an approval or to request changes",
    )?;
    let p = posted(state, run_id, command)?;
    if decision(&p.submit) != "APPROVE" {
        fail!(
            "{command}: nothing posted: your review does not approve the PR now, so there is no approval to withdraw"
        );
    }
    let (review_id, url) = approval(&p);
    let review = match gh::review(&p.repo, &p.pr, review_id) {
        Ok(review) => review,
        Err(said) if said.contains("(HTTP 404)") => fail!(
            "{command}: nothing posted: GitHub has no review {review_id} on {}#{} any more",
            p.repo,
            p.pr
        ),
        Err(said) => fail!(
            "{command}: couldn't read the approval from GitHub: {}",
            said.trim()
        ),
    };
    if review["state"] != "APPROVED" {
        fail!(
            "{command}: nothing posted: GitHub shows your approval as {}, not approved, so there is no approval to withdraw",
            review["state"].as_str().unwrap_or("unknown").to_lowercase()
        );
    }
    let commit = head_now(&p, command)?;
    let request = json!({
        "repo": p.repo, "pr": p.pr,
        "dismiss": {"review_id": review_id, "url": url, "message": text},
        "if_github_refuses": {"commit_id": commit, "event": "REQUEST_CHANGES", "body": text},
    });
    if !confirmed(&p.run, WITHDRAW_REQUEST, &request, message, command)? {
        return Ok(());
    }
    let at = fsx::iso(&fsx::now_utc());
    let refusal = match gh::dismiss_review(&p.repo, &p.pr, review_id, &text) {
        Ok(_) => {
            let change = json!({"at": at, "from": "APPROVE", "to": "DISMISSED", "method": "dismiss",
                                "review_id": review_id, "url": url,
                                "commit_id": review["commit_id"], "message": text});
            record(p, CHANGES, change)?;
            println!("Dismissed your approval on GitHub: {url}");
            return Ok(());
        }
        Err(said) if refused(&said) => github_says(&said),
        Err(said) => fail!(
            "{command}: dismissing your approval failed; unless GitHub answered with an error, check the PR before trying again:\n{said}"
        ),
    };
    let response = match gh::post_review(&p.repo, &p.pr, &request["if_github_refuses"]) {
        Ok(response) => response,
        Err(said) => fail!(
            "{command}: GitHub refused to dismiss your approval ({refusal}), and requesting changes failed too; unless GitHub answered with an error, check the PR before trying again:\n{said}"
        ),
    };
    let posted_url = response["html_url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let change = json!({"at": at, "from": "APPROVE", "to": "REQUEST_CHANGES",
                        "method": "request_changes", "review_id": response["id"],
                        "url": posted_url, "commit_id": commit, "message": text,
                        "dismiss_refused": refusal});
    record(p, CHANGES, change)?;
    println!(
        "GitHub refused to dismiss your approval ({refusal}), so Whooper requested changes instead, which replaces the approval: {posted_url}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(value: Value) -> Object {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn the_decision_is_the_newest_changes_else_the_posted_event() {
        let posted = submit(json!({"request": {"event": "COMMENT", "commit_id": "h1"},
                                   "response": {"submitted_at": "2031-07-27T01:00:00Z"}}));
        assert_eq!(decision(&posted), "COMMENT");
        assert_eq!(decision_head(&posted), Some("h1"));
        assert_eq!(decided_at(&posted), fsx::parse_time("2031-07-27T01:00:00Z"));
        // Posted at the head the push of the fixes made.
        let pushed = submit(json!({"request": {"event": "COMMENT", "commit_id": "h1"},
                                   "fixes": {"head": "h1f", "commits": []}}));
        assert_eq!(decision_head(&pushed), Some("h1f"));
        let changed = submit(json!({"request": {"event": "COMMENT", "commit_id": "h1"},
            "decision_changes": [
                {"at": "2031-07-27T02:00:00+00:00", "to": "APPROVE", "commit_id": "h2"},
                {"at": "2031-07-27T03:00:00+00:00", "to": "REQUEST_CHANGES", "commit_id": "h3"}]}));
        assert_eq!(decision(&changed), "REQUEST_CHANGES");
        assert_eq!(decision_head(&changed), Some("h3"));
        assert_eq!(
            decided_at(&changed),
            fsx::parse_time("2031-07-27T03:00:00Z")
        );
    }

    #[test]
    fn github_says_its_status_and_message() {
        let said = "gh: Must have admin rights to Repository. (HTTP 403)\n{\"message\":\"Must have admin rights to Repository.\",\"status\":\"403\"}";
        assert!(refused(said));
        assert_eq!(
            github_says(said),
            "HTTP 403: Must have admin rights to Repository."
        );
        assert!(!refused("gh: Not Found (HTTP 404)"));
    }
}
