//! Follow-up reviews. After the user posts a review with comments (whooper submit, event COMMENT) and
//! the author pushes commits that change the PR's code, whooper sync puts a follow-up on the recheck
//! list: a work item of kind follow_up at the new head, naming the posted review. So does each later
//! push that changes the code while the newest review the user posted is that comment, as when the
//! user did not post a follow-up. Removing the posted review means done for now, not never again: its
//! PR still gets a follow-up, which shows in the lists as a review of its own. A rebase that changes no
//! code, a later posted approval, a review the user skipped, a newest review they removed without
//! posting it (sync does not read its PR), and a merged or closed PR get none.
//!
//! Before the run starts, whooper-review saves what the follow-up checks: follow-up.json, the comments
//! the user posted with each thread's replies, from the review's github.json, and follow-up.patch, what
//! the author changed since the PR's newest review, the posted one or a follow-up of it
//! (incremental_diff). prompts/review-follow-up.md shows them to the agent, which says in the
//! overview's follow_up whether each comment was fixed, answered in its thread, or is still open, and
//! reviews only what changed since. The walkthrough's Your comments and the list's row ("follow-up · 3
//! of 4 addressed") read the two together.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::status::SKIPPED_BY_USER;

/// A follow-up's kind of work, which its records are named by: <head>.follow_up.json.
pub const KIND: &str = "follow_up";
/// The comments a follow-up checks, in its run folder.
pub const FILE: &str = "follow-up.json";
/// What the author changed since the posted review, in its run folder.
pub const PATCH: &str = "follow-up.patch";
/// The ref a follow-up's review fetches the head its diff starts at into, under refs/whooper/<run-id>/.
pub const REF: &str = "reviewed";

/// The head the user posted run's review on as a comment, from its submit.json: the head the review
/// read, or the one a no-op rebase carried it to. None for a review not posted, or posted as approval.
pub fn commented_head(run: &Path) -> Option<String> {
    let submit = read_object(&run.join("submit.json"))?;
    let request = submit.get("request")?;
    (str_of(&submit, "status") == Some("posted") && request["event"] == "COMMENT")
        .then(|| request["commit_id"].as_str().map(String::from))
        .flatten()
}

/// The run of repo's PR pr with the newest run ID, the time its review started, that the user posted a
/// review from with whooper submit, as an approval or a comment. It lists every run folder, once for
/// each PR whose code changed since a sync's last look; an index of posted runs is worth it only if
/// that listing shows in a sync's time.
fn newest_posted(state: &Path, repo: &str, pr: i64) -> Option<PathBuf> {
    fsx::entries(&state.join("runs"))
        .into_iter()
        .rev()
        .find(|run| {
            crate::status::parse_run_id(&fsx::name_of(run)).is_some_and(|(_, n)| n == pr)
                && read_object(&run.join("run.json"))
                    .is_some_and(|r| str_of(&r, "repo") == Some(repo))
                && read_object(&run.join("submit.json"))
                    .is_some_and(|s| str_of(&s, "status") == Some("posted"))
        })
}

/// For whooper sync: puts a follow-up on the recheck list when the newest review the user posted of
/// the PR of newest, its newest review, is a comment, and the PR's code changed since newest, at
/// head_now, whose base branch is base_ref. The caller found the change. The follow-up checks the
/// posted review's comments, and its diff (incremental_diff) starts at the head newest applies to, so
/// after a follow-up the user did not post, the next one reviews only the commits since that follow-up.
/// None when the newest posted review is an approval, or the user skipped it or newest; removing either
/// does not count, since sync hands over no newest run the user removed but a posted comment. At
/// most one per head: none once a record at head_now names a follow-up, or the list holds the PR at
/// that head or for another kind of work (work::list_new_head). Returns whether it listed one.
pub fn queue(state: &Path, newest: &Path, head_now: &str, base_ref: &str) -> Result<bool> {
    let Some(ran) = read_object(&newest.join("run.json")) else {
        return Ok(false);
    };
    let (Some(repo), Some(pr)) = (str_of(&ran, "repo"), ran.get("pr").and_then(Value::as_i64))
    else {
        return Ok(false);
    };
    let Some(posted_run) = newest_posted(state, repo, pr) else {
        return Ok(false);
    };
    let (Some(posted), Some(since)) = (
        commented_head(&posted_run),
        crate::rebase::applies_to(newest, &ran),
    ) else {
        return Ok(false);
    };
    let skipped = |run: &Path| run.join(SKIPPED_BY_USER).exists();
    if posted == head_now || skipped(&posted_run) || skipped(newest) {
        return Ok(false);
    }
    let item = json!({
        "kind": KIND, "repo": repo, "pr": pr, "head_sha": head_now,
        "base_ref": base_ref, "source": "follow_up", "slack": null,
        "reason": "The author pushed code changes after you posted your review's comments, so this run follows up on them.",
        "follow_up": {"run_id": fsx::name_of(&posted_run), "head_sha": posted, "since_head": since},
    });
    let item = item.as_object().unwrap();
    if crate::work::record_path(state, item).exists() {
        return Ok(false);
    }
    crate::work::list_new_head(state, item)
}

/// git in clone, with its error output dropped; what it printed, or None when it failed.
pub fn git(clone: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(args)
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// How incremental_diff found what changed since the head it diffs from (since_head).
pub enum Since {
    /// The base the PR builds on did not move: the diff from the old head to the new one.
    SameBase,
    /// The base moved, by a rebase or a merge of the base branch: the diff from the old head's change
    /// replayed onto the new base to the new head, which leaves out what the base brought.
    Replayed,
    /// The base moved and the old head's change does not replay onto it without conflicts: the plain diff,
    /// which holds the base's changes too.
    BaseChanges,
    /// git could not read the old head.
    Missing,
}

impl Since {
    pub fn word(&self) -> &'static str {
        match self {
            Since::SameBase => "same_base",
            Since::Replayed => "replayed",
            Since::BaseChanges => "base_changes",
            Since::Missing => "missing",
        }
    }
}

/// For whooper-review, while it holds the clone's lock after its fetch: saves in run PATCH, what the
/// author changed in the PR since `since`, the head the PR's newest review applied to (since_head), as
/// git diff from that head to head with diff.patch's settings. When the PR's merge base moved from
/// since's merge base with base (a ref of the base the review diffs against) to merge_base, since's
/// change is first replayed onto merge_base with git merge-tree, so the diff leaves out what the new
/// base brought. since is fetched into refs/whooper/<run-id>/reviewed when the clone lacks it; the
/// review's cleanup deletes that ref.
pub fn incremental_diff(
    clone: &Path,
    run: &Path,
    since: &str,
    head: &str,
    base: &str,
    merge_base: &str,
) -> Since {
    let commit = format!("{since}^{{commit}}");
    if git(clone, &["cat-file", "-e", &commit]).is_none() {
        let refspec = format!("{since}:refs/whooper/{}/{REF}", fsx::name_of(run));
        let fetch = [
            "fetch",
            "--quiet",
            "--no-write-fetch-head",
            "origin",
            &refspec,
        ];
        if git(clone, &fetch).is_none() || git(clone, &["cat-file", "-e", &commit]).is_none() {
            return Since::Missing;
        }
    }
    let Some((from, found)) = replayed_from(clone, since, base, merge_base) else {
        return Since::Missing;
    };
    let attributes = format!("attr.tree={head}");
    let mut args = vec!["-c", &attributes];
    args.extend(crate::review::PLAIN_DIFF);
    args.extend(["--abbrev=12", &from, head]);
    match git(clone, &args) {
        Some(patch) if fsx::write_file(&run.join(PATCH), &patch, false).is_ok() => found,
        _ => Since::Missing,
    }
}

/// Where a diff of what the author changed since `since` starts, with how it found that: since itself
/// when its merge base with base (a ref of the base the review diffs against) is merge_base, the new
/// head's; else since's change replayed onto merge_base with git merge-tree, as a tree, which leaves out
/// what the new base brought; else, when that replay conflicts, since with the base's changes. None when
/// git cannot read since. The clone must hold since; merge-tree writes the replayed tree into it.
pub fn replayed_from(
    clone: &Path,
    since: &str,
    base: &str,
    merge_base: &str,
) -> Option<(String, Since)> {
    let old_base = git(clone, &["merge-base", since, base])?;
    let old_base = old_base.trim();
    if old_base == merge_base {
        return Some((since.to_string(), Since::SameBase));
    }
    let merge_base_arg = format!("--merge-base={old_base}");
    let replay = [
        "merge-tree",
        "--write-tree",
        "--no-messages",
        &merge_base_arg,
        merge_base,
        since,
    ];
    Some(match git(clone, &replay) {
        Some(tree) => (tree.trim().to_string(), Since::Replayed),
        None => (since.to_string(), Since::BaseChanges),
    })
}

/// The posted review's comments, each with an ID the prompt and the overview name it by, c1, c2, ...,
/// in the order they were posted, from github.json, the conversation the review read: the comments of
/// the review whose ID submit.json's response gives, and each reply in their threads, oldest first.
/// Without that review in github.json, the comments submit.json posted, with no replies or links.
fn posted_comments(submit: &Object, github: Option<&Value>) -> (Vec<Value>, bool) {
    let review_id = &submit["response"]["id"];
    let reviews = github
        .and_then(|g| g["reviews"].as_array())
        .cloned()
        .unwrap_or_default();
    let posted = reviews
        .iter()
        .find(|r| !review_id.is_null() && &r["id"] == review_id);
    let Some(posted) = posted else {
        let comments = submit["request"]["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, c)| {
                json!({"id": format!("c{}", i + 1), "github_id": null, "url": null, "path": c["path"],
                       "line": c["line"], "side": c["side"], "body": c["body"], "replies": []})
            })
            .collect();
        return (comments, false);
    };
    let all: Vec<&Value> = reviews
        .iter()
        .flat_map(|r| r["comments"].as_array().into_iter().flatten())
        .collect();
    let comments = posted["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["reply_to"].is_null())
        .enumerate()
        .map(|(i, c)| {
            let mut replies: Vec<&&Value> = all
                .iter()
                .filter(|r| !c["id"].is_null() && r["reply_to"] == c["id"])
                .collect();
            replies.sort_by_key(|r| r["created_at"].as_str().unwrap_or_default().to_string());
            let replies: Vec<Value> = replies
                .into_iter()
                .map(|r| json!({"author": r["author"], "created_at": r["created_at"], "body": r["body"], "url": r["url"]}))
                .collect();
            json!({"id": format!("c{}", i + 1), "github_id": c["id"], "url": c["url"], "path": c["path"],
                   "line": c["line"], "side": "RIGHT", "body": c["body"], "replies": replies})
        })
        .collect();
    (comments, true)
}

/// The head a follow-up's work item diffs from (incremental_diff): the head its PR's newest review
/// applied to when sync listed it, else, for an item listed before Whooper saved that, the posted head.
pub fn since_head(follow_up: &Value) -> Option<&str> {
    follow_up["since_head"]
        .as_str()
        .or(follow_up["head_sha"].as_str())
}

/// For whooper-review, once it saved github.json: saves FILE in run, what item's follow-up checks: the
/// review it follows up on, the head the user posted it on, the head its diff starts at (since_head),
/// the review's message and comments with their threads' replies (posted_comments), and how
/// incremental_diff found the change since. Returns whether it saved one, which a review whose posted
/// review's submit.json is gone can't.
pub fn save(state: &Path, run: &Path, item: &Object, since: &Since) -> Result<bool> {
    let follow = item.get("follow_up").cloned().unwrap_or(Value::Null);
    let (Some(from), Some(posted)) = (follow["run_id"].as_str(), follow["head_sha"].as_str())
    else {
        return Ok(false);
    };
    let Some(submit) = read_object(&state.join("runs").join(from).join("submit.json")) else {
        return Ok(false);
    };
    let github = fsx::read_json(&run.join("github.json"));
    let (comments, threads) = posted_comments(&submit, github.as_ref());
    let saved = json!({
        "run_id": from,
        "reviewed_head": posted,
        "since_head": since_head(&follow),
        "head_sha": item.get("head_sha"),
        "review_url": submit["response"]["html_url"],
        "message": submit["request"]["body"],
        "comments": comments,
        "threads_read": threads,
        "since": since.word(),
        "patch": if matches!(since, Since::Missing) { Value::Null } else { json!(PATCH) },
    });
    fsx::write_file(&run.join(FILE), &(fsx::pretty(&saved) + "\n"), false)?;
    Ok(true)
}

/// What run's FILE says, or None for a review that is no follow-up.
pub fn read(run: &Path) -> Option<Object> {
    read_object(&run.join(FILE))
}

/// The IDs of the comments a follow-up checks, which the overview's follow_up may name; None for a
/// review that is no follow-up.
pub fn ids(run: &Path) -> Option<HashSet<String>> {
    Some(
        read(run)?
            .get("comments")?
            .as_array()?
            .iter()
            .filter_map(|c| c["id"].as_str().map(String::from))
            .collect(),
    )
}

/// How many of a follow-up's comments the overview Whooper keeps (diff::read_overview) says were fixed
/// or answered, and how many the user posted; a comment the overview leaves out counts as not
/// addressed. None for a review that is no follow-up or whose overview says nothing of its comments.
pub fn addressed(run: &Path) -> Option<(usize, usize)> {
    let total = ids(run)?.len();
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let crate::diff::Overview::Kept { overview, .. } = crate::diff::read_overview(run, &patch)
    else {
        return None;
    };
    let done = overview["follow_up"]["comments"]
        .as_array()?
        .iter()
        .filter(|c| matches!(c["status"].as_str(), Some("fixed" | "answered")))
        .count();
    Some((done, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit() -> Object {
        json!({"status": "posted", "request": {"commit_id": "a", "event": "COMMENT", "body": "",
               "comments": [{"path": "a.txt", "line": 3, "side": "RIGHT", "body": "Why 3?"}]},
               "response": {"id": 7}})
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn the_posted_comments_come_with_their_threads_replies_oldest_first() {
        let github = json!({"reviews": [
            {"id": 7, "comments": [
                {"id": 70, "reply_to": null, "url": "u70", "path": "a.txt", "line": 3, "body": "Why 3?"},
                {"id": 71, "reply_to": null, "url": "u71", "path": "b.txt", "line": 1, "body": "Typo."}]},
            {"id": 8, "comments": [{"id": 80, "reply_to": 70, "author": "alice", "created_at": "2031-07-28T02:00:00Z", "body": "Later.", "url": "u80"}]},
            {"id": 9, "comments": [{"id": 90, "reply_to": 70, "author": "alice", "created_at": "2031-07-28T01:00:00Z", "body": "First.", "url": "u90"}]},
        ]});
        let (comments, threads) = posted_comments(&submit(), Some(&github));
        assert!(threads);
        assert_eq!(comments.len(), 2);
        assert_eq!(
            (&comments[0]["id"], &comments[0]["url"]),
            (&json!("c1"), &json!("u70"))
        );
        let bodies: Vec<&str> = comments[0]["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["body"].as_str().unwrap())
            .collect();
        assert_eq!(bodies, ["First.", "Later."]);
        assert_eq!(comments[1]["replies"], json!([]));
    }

    #[test]
    fn without_the_review_in_the_conversation_the_posted_comments_come_from_submit_json() {
        let (comments, threads) = posted_comments(&submit(), None);
        assert!(!threads);
        assert_eq!(
            comments,
            vec![
                json!({"id": "c1", "github_id": null, "url": null, "path": "a.txt", "line": 3, "side": "RIGHT", "body": "Why 3?", "replies": []})
            ]
        );
    }
}
