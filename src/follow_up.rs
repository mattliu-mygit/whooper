//! Follow-up reviews. After the user posts a review with comments (whooper submit, event COMMENT) and
//! the author pushes commits that change the PR's code, whooper sync puts a follow-up on the recheck
//! list: a work item of kind follow_up at the new head, naming the posted review. So does each later
//! push that changes the code while the newest review the user posted is that comment, as when the
//! user did not post a follow-up. Removing the posted review means done for now, not never again: its
//! PR still gets a follow-up, which shows in the lists as a review of its own. A rebase that changes no
//! code, a later posted approval, a review the user skipped, a newest review they removed without
//! posting it (sync does not read its PR), and a merged or closed PR get none.
//!
//! Before the run starts, whooper-review saves what the follow-up checks: follow-up.json, and
//! follow-up.patch, what the author changed since the PR's newest review, the posted one or a follow-up
//! of it (incremental_diff). follow-up.json holds every round of the user's reviews of the PR, not
//! only the newest: each review of theirs that is no approval and starts a thread or has a message,
//! from the run's github.json, posted with Whooper or not. Each round's message is item r<n>-m and
//! each thread it started r<n>-c1, r<n>-c2, ..., with the thread's replies, whether GitHub shows the
//! thread resolved or outdated, and what the newest earlier follow-up said of it (judgments, by GitHub
//! ID). An item an earlier follow-up found fixed or answered, or a message asking nothing, is settled
//! while no one replied in its thread since, GitHub did not reopen it, and the PR did not change its
//! file since that follow-up's head (settle): the prompt lists it in a line without asking for a new
//! judgment. Every other item is checked again: one still open or whose fix or answer did not hold,
//! one never checked, as a comment of an earlier round the user posted outside Whooper, and one that
//! something unsettled. prompts/review-follow-up.md shows them to the agent, which says in the
//! overview's follow_up whether each was fixed, answered in its thread, or is still open, whether a fix
//! or an answer holds, and reviews what changed since (src/rereview.rs). The walkthrough's Your
//! comments and the list's row ("follow-up · 3 of 8 open") read them together and count every round,
//! settled items by the status that settled them.
//!
//! New replies queue a follow-up too, with no code change: each sync reads the review threads, the
//! conversation comments, and the reviews of the open PRs whose newest posted review is a comment
//! (REPLY_FIELDS), and a reply in any thread the user started, or a comment in the PR's conversation
//! after the user's first review with a message, that the newest review of the PR has not seen, by
//! someone other than the user and no bot, queues a follow-up at the PR's head (queue_replies). Its
//! record is named by the newest such reply too (crate::work::record_path), so a later reply queues
//! another; a code change and replies at once queue one follow-up (queue). The agent judges whether
//! each answer and fix holds, and for one that does not, drafts a reply in its thread (findings.json's
//! thread_replies), which whooper submit posts as a reply there, whatever its round. For a comment the
//! agent finds was wrong itself (doesnt_hold), Whooper drafts a retraction from the evidence
//! (submit::thread_replies), which whooper submit posts in its thread before it resolves the thread
//! by the GraphQL node ID saved with the item. Later follow-ups draft it again while the comment
//! stays settled, until the user submits one that drafted it (retracted).
//!
//! A message's replies are the comments in the PR's conversation after its review, by someone other
//! than the user and no bot, and the agent may say it asks nothing (no_ask), which leaves it out of the
//! counts and stops conversation comments alone from queuing follow-ups. The user's own comments there
//! since the review go in the prompt apart (own_comments), so the agent doesn't ask the same again. A review message has no thread, so a reply drafted for it posts as a comment in the PR's
//! conversation that quotes the message. A follow-up from before rounds named the newest review's
//! comments c1, c2, ... and its message m; items reads it in the same form, and it still shows.
//!
//! Local work gets follow-ups too, only when asked (whooper review-local-work --follow-up RUN,
//! src/local.rs): a work item of kind follow_up with a local table, whose follow_up names RUN as both
//! run_id and since_run, at RUN's head. Its rounds are the chain of local reviews RUN builds on,
//! oldest first (local_chain), and its items each round's findings, r<n>-c1, r<n>-c2, ...
//! (local_rounds), keyed across the chain by those IDs rather than GitHub's; the rest is a PR's:
//! follow-up.patch from RUN's head, judgments from the chain's overviews, settle by the files changed
//! since, the overview's follow_up, and the counts. follow-up.json says local: true, and the prompt
//! is prompts/review-local-follow-up.md, which has no replies, messages, or thread replies.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::fsx::{self, Object, Result, read_object, str_of};
use eevee_os::spawn::Spawn;

/// A follow-up's kind of work, which its records are named by: <head>.follow_up.json.
pub const KIND: &str = "follow_up";
/// The comments a follow-up checks, in its run folder.
pub const FILE: &str = "follow-up.json";
/// What the author changed since the posted review, in its run folder.
pub const PATCH: &str = "follow-up.patch";
/// The ref a follow-up's review fetches the head its diff starts at into, under refs/whooper/<run-id>/.
pub const REF: &str = "reviewed";

/// The head the user posted run's review on as a comment, from its submit.json: the head the review
/// read, or the one a no-op rebase carried it to; for an approval the user withdrew since
/// (crate::review_decision), which counts as no approval, the head of that change. None for a review
/// not posted, or whose decision now is an approval, as posted or changed to.
pub fn commented_head(run: &Path) -> Option<String> {
    let submit = read_object(&run.join("submit.json"))?;
    (str_of(&submit, "status") == Some("posted")
        && crate::review_decision::decision(&submit) != "APPROVE")
        .then(|| crate::review_decision::decision_head(&submit).map(String::from))
        .flatten()
}

/// The run of repo's PR pr whose posted review the user decided on last, with whooper submit, as an
/// approval or a comment, or since with whooper review-decision (crate::review_decision::decided_at),
/// so a newer decision on an older run's review, such as an approval of the first review after a
/// follow-up posted, counts; a run whose time is unknown counts at the time its review started, and
/// of two at one time the newer run ID wins. A submit that posted only replies in threads
/// (thread_replies) posted no review and does not count. It lists every run folder, once for each PR
/// whose code changed since a sync's last look and for each a sync reads the threads of; an index of
/// posted runs is worth it only if that listing shows in a sync's time.
fn newest_posted(state: &Path, repo: &str, pr: i64) -> Option<PathBuf> {
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter_map(|run| {
            let (started, n) = crate::status::parse_run_id(&fsx::name_of(&run))?;
            if n != pr
                || !read_object(&run.join("run.json"))
                    .is_some_and(|r| str_of(&r, "repo") == Some(repo))
            {
                return None;
            }
            let submit = read_object(&run.join("submit.json")).filter(|s| {
                str_of(s, "status") == Some("posted") && !s["response"]["id"].is_null()
            })?;
            let at = crate::review_decision::decided_at(&submit).unwrap_or(started);
            Some(((at, fsx::name_of(&run)), run))
        })
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, run)| run)
}

/// The review a follow-up of newest's PR checks: the newest review the user posted of the PR, when
/// it is a comment, with the head it was posted on, and the head newest, the PR's newest review,
/// applies to, where a follow-up's diff starts. None when the newest posted review is an approval,
/// or the user parked the PR; removing either review does not count, since sync hands over no
/// newest run the user removed but a posted comment.
struct Posted {
    repo: String,
    pr: i64,
    run: PathBuf,
    head: String,
    since: String,
}

fn posted_comment(state: &Path, newest: &Path) -> Option<Posted> {
    let ran = read_object(&newest.join("run.json"))?;
    let (repo, pr) = (
        str_of(&ran, "repo")?,
        ran.get("pr").and_then(Value::as_i64)?,
    );
    let run = newest_posted(state, repo, pr)?;
    let head = commented_head(&run)?;
    let since = crate::rebase::applies_to(newest, &ran)?;
    if crate::intent::parked(state, repo, pr) {
        return None;
    }
    Some(Posted {
        repo: repo.to_string(),
        pr,
        run,
        head,
        since,
    })
}

/// The replies in the posted review's threads that queue a follow-up (new_replies): how many, and the
/// GitHub ID of the newest, which names the follow-up's record.
pub struct NewReplies {
    pub count: usize,
    pub newest: i64,
}

/// The ID the prompt and the overview give a review's message: m alone in a follow-up from before
/// rounds, the end of r1-m, r2-m, ... since.
pub const REVIEW_MESSAGE: &str = "m";

/// What a sync reads of a PR whose newest posted review is a comment: its newest 100 review threads,
/// each with its first 100 comments, the thread's own first, its newest 100 conversation comments, and
/// its newest 100 reviews, to find the user's with a message. GitHub counts about 1 point a PR for it.
/// A thread, comment, or review past them goes unread, which only a PR with more than 100 of them
/// meets.
pub const REPLY_FIELDS: &str = "reviewThreads(last: 100) { nodes { comments(first: 100) { nodes { databaseId createdAt author { __typename login } pullRequestReview { databaseId state } } } } } comments(last: 100) { nodes { databaseId createdAt author { __typename login } } } reviews(last: 100) { nodes { databaseId state submittedAt author { login } body } }";

/// Whether author, a GitHub actor as {__typename, login} or a login alone, is a bot: GitHub's Bot
/// accounts and the logins in bots, [github] review_bots, with or without GitHub's [bot] suffix.
pub fn is_bot(author: &Value, bots: &[String]) -> bool {
    let login = author["login"]
        .as_str()
        .or(author.as_str())
        .unwrap_or_default();
    author["__typename"] == "Bot"
        || bots
            .iter()
            .any(|b| b == login || b == login.trim_end_matches("[bot]"))
}

/// The posted review's message, from run's submit.json, when it says anything.
fn message_of(submit: &Object) -> Option<&str> {
    crate::review_message::message_now(submit).filter(|m| !m.trim().is_empty())
}

/// Each PR, as (repo, pr), that the user posted a review of with whooper submit, from one look at every
/// run folder's submit.json, so a sync calls watches only for those PRs and lists the run folders once.
pub fn posted_prs(state: &Path) -> HashSet<(String, i64)> {
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter(|run| run.join("submit.json").is_file())
        .filter_map(|run| {
            let (_, pr) = crate::status::parse_run_id(&fsx::name_of(&run))?;
            let submit = read_object(&run.join("submit.json"))?;
            let posted =
                str_of(&submit, "status") == Some("posted") && !submit["response"]["id"].is_null();
            let repo = str_of(&read_object(&run.join("run.json"))?, "repo")?.to_string();
            posted.then_some((repo, pr))
        })
        .collect()
}

/// Whether a sync reads the review threads of newest's PR, whose newest review newest is: the newest
/// review the user posted of it is a comment GitHub gave an ID, and neither is skipped.
pub fn watches(state: &Path, newest: &Path) -> bool {
    posted_comment(state, newest).is_some_and(|p| review_id(&p.run).is_some())
}

/// The ID GitHub gave the review posted from run, from its submit.json.
fn review_id(run: &Path) -> Option<i64> {
    read_object(&run.join("submit.json"))?["response"]["id"].as_i64()
}

/// The replies, in pr, a pullRequest of REPLY_FIELDS, that queue a follow-up of newest's PR, in any
/// round of the user's reviews: those in a thread the user started, by login or in a review they
/// posted with whooper submit, in a review that is no approval, by anyone but the thread's first
/// commenter and a bot (is_bot); and the PR's conversation comments written after the user's first
/// review with a message that is no approval, by anyone but login and a bot. Each counts when newest,
/// the PR's newest review, has not seen it: not in its github.json, and written after it started. None
/// when there is none, or no posted comment of the user's is the PR's newest posted review.
pub fn new_replies(
    state: &Path,
    newest: &Path,
    pr: &Value,
    bots: &[String],
    login: &str,
) -> Option<NewReplies> {
    let posted = posted_comment(state, newest)?;
    let ours = posted_runs(state, &posted.repo, posted.pr);
    let mine = |author: &Value, review: &Value| {
        author["login"] == login || review.as_i64().is_some_and(|id| ours.contains_key(&id))
    };
    let github = fsx::read_json(&newest.join("github.json"));
    let seen: HashSet<i64> = github
        .as_ref()
        .and_then(|g| g["reviews"].as_array().cloned())
        .into_iter()
        .flatten()
        .flat_map(|r| r["comments"].as_array().cloned().unwrap_or_default())
        .chain(
            github
                .as_ref()
                .and_then(|g| g["comments"].as_array().cloned())
                .unwrap_or_default(),
        )
        .filter_map(|c| c["id"].as_i64())
        .collect();
    let started = crate::status::parse_run_id(&fsx::name_of(newest)).map(|(at, _)| at);
    let mut found = NewReplies {
        count: 0,
        newest: 0,
    };
    for thread in pr["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let comments = thread["comments"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let Some((first, replies)) = comments.split_first() else {
            continue;
        };
        let review = &first["pullRequestReview"];
        if !mine(&first["author"], &review["databaseId"]) || review["state"] == "APPROVED" {
            continue;
        }
        let user = &first["author"]["login"];
        for reply in replies {
            let Some(id) = reply["databaseId"].as_i64() else {
                continue;
            };
            let written = reply["createdAt"].as_str().and_then(fsx::parse_time);
            let before = matches!((written, started), (Some(w), Some(s)) if w <= s);
            if reply["author"]["login"] == *user
                || is_bot(&reply["author"], bots)
                || seen.contains(&id)
                || before
            {
                continue;
            }
            found.count += 1;
            found.newest = found.newest.max(id);
        }
    }
    // A comment in the conversation answers a review's message, which has no thread, so it counts only
    // once the user posted a review with one, after the first such review: of the PR's reviews and
    // those whooper submit posted, whose submit.json may hold the time GitHub's newest 100 reviews no
    // longer do. With no time known, every comment counts.
    let on_github = pr["reviews"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| mine(&r["author"], &r["databaseId"]) && r["state"] != "APPROVED")
        .filter(|r| r["body"].as_str().is_some_and(|b| !b.trim().is_empty()))
        .map(|r| r["submittedAt"].as_str().and_then(fsx::parse_time));
    let submitted = ours.values().filter_map(|run| {
        let submit = read_object(&run.join("submit.json"))?;
        (crate::review_decision::decision(&submit) != "APPROVE" && message_of(&submit).is_some())
            .then(|| {
                submit["response"]["submitted_at"]
                    .as_str()
                    .and_then(fsx::parse_time)
            })
    });
    let messages: Vec<Option<jiff::Timestamp>> = on_github.chain(submitted).collect();
    // A message the newest follow-up judged to ask nothing has nothing for a comment to answer,
    // unless the user posted one since that follow-up started, which it didn't judge.
    let newer_message = messages.iter().any(|at| match (at, started) {
        (Some(at), Some(started)) => *at > started,
        _ => true,
    });
    if !messages.is_empty() && (newer_message || !message_asks_nothing(newest)) {
        let posted_at = messages.iter().flatten().min().copied();
        for comment in pr["comments"]["nodes"].as_array().into_iter().flatten() {
            let Some(id) = comment["databaseId"].as_i64() else {
                continue;
            };
            let written = comment["createdAt"].as_str().and_then(fsx::parse_time);
            let before =
                |at: Option<jiff::Timestamp>| matches!((written, at), (Some(w), Some(a)) if w <= a);
            if comment["author"]["login"] == login
                || is_bot(&comment["author"], bots)
                || seen.contains(&id)
                || before(started)
                || before(posted_at)
            {
                continue;
            }
            found.count += 1;
            found.newest = found.newest.max(id);
        }
    }
    (found.count > 0).then_some(found)
}

const CODE_REASON: &str = "The author pushed code changes after you posted your review's comments, so this run follows up on them.";
const BOTH_REASON: &str = "The author pushed code changes after you posted your review's comments, and there are new replies to your review, so this run follows up on them.";
const REPLIES_REASON: &str = "There are new replies to your review since its last review, so this run checks whether they answer it.";

/// For whooper sync: puts a follow-up on the recheck list when the newest review the user posted of
/// the PR of newest, its newest review, is a comment (posted_comment), and the PR's code changed since
/// newest, at head_now, whose base branch is base_ref. The caller found the change, and the new replies
/// in the posted review's threads, if any (new_replies), which the follow-up checks too. The follow-up
/// checks the posted review's comments, and its diff (incremental_diff) starts at the head newest
/// applies to, so after a follow-up the user did not post, the next one reviews the commits since that
/// follow-up. At most one per head: none once a record at head_now names a follow-up, or the list holds
/// the PR at that head or for another kind of work (work::list_new_head). Returns whether it listed one.
pub fn queue(
    state: &Path,
    newest: &Path,
    head_now: &str,
    base_ref: &str,
    replies: Option<&NewReplies>,
) -> Result<bool> {
    let Some(posted) = posted_comment(state, newest) else {
        return Ok(false);
    };
    if posted.head == head_now {
        return Ok(false);
    }
    let mut follow = json!({"run_id": fsx::name_of(&posted.run), "head_sha": posted.head, "since_head": posted.since,
                            "since_run": fsx::name_of(newest)});
    if let Some(r) = replies {
        follow["new_replies"] = json!(r.count);
    }
    let reason = if replies.is_some() {
        BOTH_REASON
    } else {
        CODE_REASON
    };
    list(state, &posted, head_now, base_ref, reason, follow)
}

/// For whooper sync: puts a follow-up on the recheck list at head_now, the PR's head, whose base branch
/// is base_ref, for replies, the new replies in the threads of the comment the user posted last of the
/// PR of newest (new_replies), when the code did not change or queue listed none. Its record is named
/// by the newest reply (crate::work::record_path), so each further reply queues another, and the
/// holds of any follow-up apply: a skipped review, a later posted approval, a PR that is not open,
/// and the schedule. None while the list holds the PR at that head, or a record
/// names this reply. Returns whether it listed one.
pub fn queue_replies(
    state: &Path,
    newest: &Path,
    head_now: &str,
    base_ref: &str,
    replies: &NewReplies,
) -> Result<bool> {
    let Some(posted) = posted_comment(state, newest) else {
        return Ok(false);
    };
    let follow = json!({"run_id": fsx::name_of(&posted.run), "head_sha": posted.head, "since_head": posted.since,
                        "since_run": fsx::name_of(newest),
                        "new_replies": replies.count, "reply_id": replies.newest, "reply_head": head_now});
    list(state, &posted, head_now, base_ref, REPLIES_REASON, follow)
}

/// Lists a follow-up of posted at head_now with reason and follow, its follow_up, unless a record of
/// it exists (work::list_new_head says why it may not list one).
fn list(
    state: &Path,
    posted: &Posted,
    head_now: &str,
    base_ref: &str,
    reason: &str,
    follow: Value,
) -> Result<bool> {
    let item = json!({
        "kind": KIND, "repo": posted.repo, "pr": posted.pr, "head_sha": head_now,
        "base_ref": base_ref, "source": "follow_up", "slack": null,
        "reason": reason, "follow_up": follow, (crate::settle::QUEUED_BY): crate::settle::SYNC,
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
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// How incremental_diff found what changed since the head it diffs from (since_head).
#[derive(Clone, Debug, PartialEq)]
pub enum Since {
    /// The base the PR builds on did not move: the diff from the old head to the new one.
    SameBase,
    /// The base moved, by a rebase or a merge of the base branch: the diff from the old head's change
    /// replayed onto the new base to the new head, which leaves out what the base brought.
    Replayed,
    /// As Replayed, but the base's own commits edited some of the lines the old head's change edits,
    /// so the replay keeps the old head's side of each such conflict (git merge-tree -X theirs). In
    /// those files the diff shows the base's edits of those lines as if the author made them; elsewhere
    /// it leaves out what the base brought. A re-review and a follow-up save the base's changes to
    /// those files as BASE_EDITS, for the agent to check against.
    Resolved(Resolved),
    /// The base moved and the old head's change does not replay onto it even with its side winning
    /// conflicts, as when one side deleted a file the other edited: the plain diff, which holds the
    /// base's changes too.
    BaseChanges,
    /// git could not read the old head.
    Missing,
}

/// The files whose conflicts a Since::Resolved replay settled with the old head's side, and the merge
/// bases the PR's base moved between, the one the old head's change started at and the new one.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub files: Vec<String>,
    pub old_base: String,
    pub new_base: String,
}

impl Since {
    pub fn word(&self) -> &'static str {
        match self {
            Since::SameBase => "same_base",
            Since::Replayed => "replayed",
            Since::Resolved(_) => "resolved",
            Since::BaseChanges => "base_changes",
            Since::Missing => "missing",
        }
    }

    /// What run.json's scope, follow-up.json, and since.json save as resolved: the Resolved files and
    /// bases, or null for any other way.
    pub fn resolved_json(&self) -> Value {
        match self {
            Since::Resolved(r) => {
                json!({"files": r.files, "old_base": r.old_base, "new_base": r.new_base})
            }
            _ => Value::Null,
        }
    }
}

/// For whooper-review, while it holds the clone's lock after its fetch: saves in run as patch, PATCH for
/// a follow-up or rereview::PATCH for a re-review, what the author changed in the PR since `since`, the
/// head the PR's newest review applied to (since_head), as
/// git diff from that head to head with diff.patch's settings. When the PR's merge base moved from
/// the one since's change was read from (replayed_from, with reviewed_base) to merge_base, since's
/// change is first replayed onto merge_base with git merge-tree, so the diff leaves out what the new
/// base brought. When that replay kept since's side of conflicts (Since::Resolved), BASE_EDITS holds
/// the base's own changes to those files between the two merge bases, which the prompt points the
/// agent to; when git cannot write it, the diff is the plain one (Since::BaseChanges). since is
/// fetched into refs/whooper/<run-id>/reviewed when the clone lacks it; the review's cleanup deletes
/// that ref.
#[allow(clippy::too_many_arguments)]
pub fn incremental_diff(
    clone: &Path,
    run: &Path,
    patch: &str,
    since: &str,
    reviewed_base: Option<&str>,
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
    let Some((mut from, mut found)) = replayed_from(clone, since, reviewed_base, base, merge_base)
    else {
        return Since::Missing;
    };
    let attributes = format!("attr.tree={head}");
    let diff = |from: &str, to: &str, files: &[String]| {
        let mut args = vec!["-c", &attributes];
        args.extend(crate::review::PLAIN_DIFF);
        args.extend(["--abbrev=12", from, to, "--"]);
        args.extend(files.iter().map(String::as_str));
        git(clone, &args)
    };
    let _ = fs::remove_file(run.join(BASE_EDITS));
    if let Since::Resolved(r) = &found {
        // merge-tree read these files at both merge bases, so the clone holds them.
        let saved = diff(&r.old_base, &r.new_base, &r.files).is_some_and(|edits| {
            eevee_os::fs::write_atomic(&run.join(BASE_EDITS), edits.as_bytes(), 0o600).is_ok()
        });
        if !saved {
            (from, found) = (since.to_string(), Since::BaseChanges);
        }
    }
    match diff(&from, head, &[]) {
        Some(diff)
            if eevee_os::fs::write_atomic(&run.join(patch), diff.as_bytes(), 0o600).is_ok() =>
        {
            found
        }
        _ => Since::Missing,
    }
}

/// In a re-review's or a follow-up's run folder, beside its change since, when that change's replay
/// kept the reviewed head's side of conflicts with the base (Since::Resolved): the base's own changes
/// to the files where that happened, between the merge base the reviewed head's change started at and
/// the new one.
pub const BASE_EDITS: &str = "base-edits.patch";

/// Where a diff of what the author changed since `since` starts, with how it found that: since itself
/// when since's change starts at merge_base, the new head's merge base; else since's change replayed
/// onto merge_base with git merge-tree, as a tree, which leaves out what the new base brought; when
/// the base edited some of the same lines, that replay with since's side of each conflict (Resolved);
/// else, when even that fails, since with the base's changes. since's change starts at reviewed_base,
/// the merge base the review of since read its diff from (rebase::merge_base_at), when known, else at
/// since's merge base with base (a ref of the base the review diffs against). The two differ for a
/// stacked PR whose parent was amended or rebased: since's merge base with the parent's new head is
/// below the parent's old commits, whose replay onto their rewritten selves conflicts. None when git
/// cannot read since. The clone must hold since; merge-tree writes the replayed tree into it.
pub fn replayed_from(
    clone: &Path,
    since: &str,
    reviewed_base: Option<&str>,
    base: &str,
    merge_base: &str,
) -> Option<(String, Since)> {
    let old_base = match reviewed_base {
        Some(reviewed) => reviewed.to_string(),
        None => git(clone, &["merge-base", since, base])?.trim().to_string(),
    };
    if old_base == merge_base {
        return Some((since.to_string(), Since::SameBase));
    }
    let merge_base_arg = format!("--merge-base={old_base}");
    // merge-tree exits 1 for a conflict, printing the tree and the conflicted files' names, and
    // otherwise above 1 for an error.
    let replay = |favor: &[&str]| -> Option<(bool, String, Vec<String>)> {
        let out = Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["merge-tree", "--write-tree", "--name-only", "--no-messages"])
            .args(favor)
            .args([merge_base_arg.as_str(), merge_base, since])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output_locked()
            .ok()?;
        let clean = match out.status.code() {
            Some(0) => true,
            Some(1) => false,
            _ => return None,
        };
        let printed = String::from_utf8_lossy(&out.stdout);
        let mut lines = printed.lines().filter(|l| !l.is_empty()).map(String::from);
        Some((clean, lines.next()?, lines.collect()))
    };
    Some(match replay(&[]) {
        Some((true, tree, _)) => (tree, Since::Replayed),
        Some((false, _, conflicted)) => match replay(&["-X", "theirs"]) {
            Some((true, tree, _)) => (
                tree,
                Since::Resolved(Resolved {
                    files: conflicted,
                    old_base,
                    new_base: merge_base.to_string(),
                }),
            ),
            _ => (since.to_string(), Since::BaseChanges),
        },
        None => (since.to_string(), Since::BaseChanges),
    })
}

/// The head a follow-up's work item diffs from (incremental_diff): the head its PR's newest review
/// applied to when sync listed it, else, for an item listed before Whooper saved that, the posted head.
pub fn since_head(follow_up: &Value) -> Option<&str> {
    follow_up["since_head"]
        .as_str()
        .or(follow_up["head_sha"].as_str())
}

/// Whether id, an item of follow-up.json, is a review's message: m in a follow-up from before rounds,
/// r1-m, r2-m, ... since.
pub fn is_message(id: &str) -> bool {
    id == REVIEW_MESSAGE || id.ends_with("-m")
}

/// How Whooper's messages name item id: "your comment c1" and "your review message" in a follow-up
/// from before rounds, "your round 1 comment c2" and "your round 2 review message" since.
pub fn named(id: &str) -> String {
    let (round, rest) = match id.split_once('-') {
        Some((r, rest)) => (r.strip_prefix('r'), rest),
        None => (None, id),
    };
    match (round, rest) {
        (Some(n), "m") => format!("your round {n} review message"),
        (None, "m") => "your review message".into(),
        (Some(n), c) => format!("your round {n} comment {c}"),
        (None, c) => format!("your comment {c}"),
    }
}

/// The statuses that settle an item: an earlier follow-up found it fixed or answered, a message that
/// asks nothing, or a comment that was wrong itself, and nothing changed since (settle).
const SETTLED: [&str; 4] = ["fixed", "answered", "no_ask", "doesnt_hold"];

/// The files the PR changed since each head an earlier follow-up judged the user's comments at, by
/// that head, which settle reads: None for a head git could not read or diff from.
pub type Changed = HashMap<String, Option<HashSet<String>>>;

/// What the newest earlier follow-up of a PR said of one of the user's comments or review messages:
/// its overview entry, the run, the head that run read, when it started, and whether GitHub showed the
/// comment's thread resolved then (null when that follow-up did not save it).
struct Judgment {
    entry: Value,
    run_id: String,
    head: String,
    at: Option<jiff::Timestamp>,
    resolved: Value,
}

/// An item's key across follow-ups. A PR's item: whether it is a review message, and its GitHub ID
/// (the review's for a message, the comment's for a comment), such as "comment 81", which stays the
/// same while its ID in follow-up.json changes from c1 to r1-c1. Local work's item: its ID, such as
/// "local r1-c2", which names the same finding in every follow-up of its chain (local_chain).
type Key = String;

/// The key of item, an item of a follow-up of local work when local, else of a PR's; None for a PR's
/// item with no GitHub ID.
fn item_key(item: &Value, local: bool) -> Option<Key> {
    if local {
        return item["id"].as_str().map(|id| format!("local {id}"));
    }
    let id = item["github_id"].as_i64()?;
    let kind = if item["kind"] == "message" {
        "message"
    } else {
        "comment"
    };
    Some(format!("{kind} {id}"))
}

/// The key of item, of follow-up.json saved, read from the run folder run: item_key, or for a
/// message from before rounds, the ID of the review the follow-up followed up on.
fn key_of(state: &Path, saved: &Object, item: &Value) -> Option<Key> {
    if let Some(key) = item_key(item, saved.get("local") == Some(&json!(true))) {
        return Some(key);
    }
    if item["kind"] != "message" {
        return None;
    }
    let from = saved.get("run_id")?.as_str()?;
    let id = review_id(&state.join("runs").join(from))?;
    Some(format!("message {id}"))
}

/// Whether item, a work item, is of local work (whooper review-local-work), which names its checkout
/// in a local table.
fn is_local(item: &Object) -> bool {
    item.get("local").is_some_and(Value::is_object)
}

/// The local reviews a follow-up of local work that names from checks the findings of, oldest first:
/// from, and before it, for each that is itself a follow-up of local work, the review it named
/// (whooper review-local-work --follow-up), so round 1 is the first review of the chain and each
/// later round the follow-up that reviewed what changed since. A name that loops back stops it.
fn local_chain(state: &Path, from: &Path) -> Vec<PathBuf> {
    let mut chain: Vec<PathBuf> = vec![];
    let mut at = Some(from.to_path_buf());
    while let Some(run) = at.take() {
        if chain.contains(&run) || !run.is_dir() {
            break;
        }
        let ran = read_object(&run.join("run.json")).unwrap_or_default();
        if str_of(&ran, "kind") == Some(KIND) && is_local(&ran) {
            at = ran
                .get("follow_up")
                .and_then(|f| f["run_id"].as_str())
                .map(|id| state.join("runs").join(id));
        }
        chain.push(run);
    }
    chain.reverse();
    chain
}

/// A follow-up's rounds, as follow-up.json's rounds, and its items, every round's.
type Rounds = (Vec<Value>, Vec<Value>);

/// The rounds and items of a follow-up of local work, from chain, its local reviews oldest first
/// (local_chain): each review is a round, r1 the oldest, with its head, and each finding its
/// findings.json keeps is an item r<n>-c1, r<n>-c2, ..., in that order, of kind comment, with the
/// finding's own ID, path, line, side, title, and draft as its body. Local work has no GitHub, so no
/// item has a GitHub ID, a link, replies, or a thread's state.
fn local_rounds(chain: &[PathBuf]) -> Rounds {
    let (mut rounds, mut items) = (vec![], vec![]);
    for (i, run) in chain.iter().enumerate() {
        let n = i + 1;
        let head = read_object(&run.join("run.json"))
            .and_then(|r| r.get("head_sha").cloned())
            .unwrap_or(Value::Null);
        rounds.push(json!({
            "round": n, "run_id": fsx::name_of(run), "review_id": null, "url": null,
            "submitted_at": null, "commit": head,
        }));
        let findings = fsx::read_json(&run.join("findings.json")).unwrap_or_default();
        for (k, f) in findings["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            items.push(json!({
                "id": format!("r{n}-c{}", k + 1), "round": n, "kind": "comment",
                "finding_id": f["id"], "run_id": fsx::name_of(run), "github_id": null, "url": null,
                "path": f["path"], "line": f["line"], "side": f["side"], "commit": head,
                "title": f["title"], "finding_kind": f["kind"], "body": f["draft"], "replies": [],
                "resolved": null, "outdated": null,
            }));
        }
    }
    (rounds, items)
}

/// The run folders of repo's PR pr, oldest first, by run ID.
fn runs_of(state: &Path, repo: &str, pr: i64) -> Vec<PathBuf> {
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter(|run| {
            crate::status::parse_run_id(&fsx::name_of(run)).is_some_and(|(_, n)| n == pr)
                && read_object(&run.join("run.json"))
                    .is_some_and(|r| str_of(&r, "repo") == Some(repo))
        })
        .collect()
}

/// The runs whose follow-ups may have judged the items of item's follow-up, oldest first: every run of
/// a PR's, or for a follow-up of local work, the chain of local reviews it builds on (local_chain).
fn judging_runs(state: &Path, item: &Object) -> Vec<PathBuf> {
    if is_local(item) {
        return item
            .get("follow_up")
            .and_then(|f| f["run_id"].as_str())
            .map(|id| local_chain(state, &state.join("runs").join(id)))
            .unwrap_or_default();
    }
    match (str_of(item, "repo"), item.get("pr").and_then(Value::as_i64)) {
        (Some(repo), Some(pr)) => runs_of(state, repo, pr),
        _ => vec![],
    }
}

/// What the follow-ups among runs (judging_runs), oldest first, other than the run this, which starts
/// now, said of each item, by its key: the newest overview Whooper keeps with an entry for it, by run
/// ID. A follow-up leaves settled items out of its overview, so the judgment of a settled item stays
/// the one that settled it.
fn judgments(state: &Path, runs: &[PathBuf], this: &str) -> HashMap<Key, Judgment> {
    let mut found = HashMap::new();
    for run in runs {
        let run_id = fsx::name_of(run);
        if run_id == this {
            continue;
        }
        let Some(saved) = read(run) else { continue };
        let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
        let crate::diff::Overview::Kept { overview, .. } = crate::diff::read_overview(run, &patch)
        else {
            continue;
        };
        let entries = overview["follow_up"]["comments"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for item in items(&saved) {
            let entry = entries.iter().find(|e| e["id"] == item["id"]);
            let (Some(entry), Some(key)) = (entry, key_of(state, &saved, &item)) else {
                continue;
            };
            found.insert(
                key,
                Judgment {
                    entry: entry.clone(),
                    run_id: run_id.clone(),
                    head: str_of(&saved, "head_sha").unwrap_or_default().to_string(),
                    at: crate::status::parse_run_id(&run_id).map(|(at, _)| at),
                    resolved: item["resolved"].clone(),
                },
            );
        }
    }
    found
}

/// The heads earlier follow-ups of item's PR, or of its chain of local reviews, judged its items at,
/// which run, a follow-up starting, diffs the head from (changed_since) for settle, each with the
/// merge base the follow-up that judged there read its diff from (rebase::merge_base_at), when it
/// saved one.
pub fn judged_heads(state: &Path, run: &Path, item: &Object) -> HashMap<String, Option<String>> {
    judgments(state, &judging_runs(state, item), &fsx::name_of(run))
        .into_values()
        .filter(|j| !j.head.is_empty())
        .map(|j| {
            let base = crate::rebase::merge_base_at(&state.join("runs").join(&j.run_id), &j.head);
            (j.head, base)
        })
        .collect()
}

/// The files the PR changed from `from`, a head an earlier follow-up read from reviewed_base, to head,
/// with from's replay when the base moved (replayed_from), and each renamed file under both names. A
/// file where the base edited the same lines as from's change (Since::Resolved) may count as changed
/// for the base's edits alone: settle then checks its items again, which costs a judgment and hides
/// no change;
/// None when git cannot read `from`, which it fetches when the clone lacks it. The clone must be this
/// review's.
pub fn changed_since(
    clone: &Path,
    from: &str,
    reviewed_base: Option<&str>,
    head: &str,
    base: &str,
    merge_base: &str,
) -> Option<HashSet<String>> {
    let commit = format!("{from}^{{commit}}");
    if git(clone, &["cat-file", "-e", &commit]).is_none() {
        // No ref holds it: git keeps it until its next gc, and a later follow-up fetches it again.
        let fetch = ["fetch", "--quiet", "--no-write-fetch-head", "origin", from];
        git(clone, &fetch)?;
        git(clone, &["cat-file", "-e", &commit])?;
    }
    let (start, _) = replayed_from(clone, from, reviewed_base, base, merge_base)?;
    let names = git(
        clone,
        &["diff", "--name-only", "--no-renames", &start, head],
    )?;
    Some(names.lines().map(String::from).collect())
}

/// Whether item, one of the user's comments or review messages, is settled, and says so in item: its
/// last judgment (earlier) says it was fixed, answered, or asks nothing (SETTLED), no one replied
/// since, GitHub did not reopen its thread, and changed, the files the PR changed since that judgment's
/// head, holds neither the comment's file nor the one the judgment pointed at; for a message, only a
/// fix depends on code, and then any change counts, as a message names no file. why says what
/// unsettled one that was: new replies, the code, a reopened thread, or a head git could not diff from.
/// It reads files, not lines: an edit anywhere in the file checks the comment again, which costs a
/// judgment and never hides a broken fix; read hunks if that rechecks too much in large files.
fn settle(item: &mut Value, judgment: Option<&Judgment>, changed: &Changed) {
    item["settled"] = json!(false);
    let Some(j) = judgment else {
        return;
    };
    let entry = &j.entry;
    let mut earlier = json!({"status": entry["status"], "summary": entry["summary"], "evidence": entry["evidence"],
                             "run_id": j.run_id, "head": j.head});
    for key in ["problem", "path", "line"] {
        if let Some(value) = entry.get(key) {
            earlier[key] = value.clone();
        }
    }
    item["earlier"] = earlier;
    let status = entry["status"].as_str().unwrap_or_default();
    if !SETTLED.contains(&status) {
        return;
    }
    let after = |at: &Value| matches!((at.as_str().and_then(fsx::parse_time), j.at), (Some(w), Some(a)) if w > a);
    let replied = item["replies"]
        .as_array()
        .is_some_and(|rs| rs.iter().any(|r| after(&r["created_at"])));
    let message = item["kind"] == "message";
    let files: Vec<&str> = [item["path"].as_str(), entry["path"].as_str()]
        .into_iter()
        .flatten()
        .collect();
    let touched = match changed.get(&j.head) {
        _ if message && status != "fixed" => Ok(None),
        Some(Some(set)) if message => Ok((!set.is_empty()).then(|| "the code".to_string())),
        Some(Some(set)) => Ok(files
            .iter()
            .find(|f| set.contains(**f))
            .map(|f| format!("`{f}`"))),
        _ => Err(()),
    };
    let why = if replied {
        "new replies since the last check".to_string()
    } else if j.resolved == true && item["resolved"] == false {
        "reopened on GitHub since the last check".to_string()
    } else {
        match touched {
            Ok(None) => {
                item["settled"] = json!(true);
                return;
            }
            Ok(Some(what)) => format!("{what} changed since the last check"),
            Err(()) => "Whooper couldn't tell what changed since the last check".to_string(),
        }
    };
    item["why"] = json!(why);
}

/// The user's reviews of the PR in github, a run's github.json, oldest first, that a follow-up checks
/// as rounds: those by user that are no approval, as an approval ends follow-ups and its comments
/// block nothing, and that start a thread or have a message. A reply the user posted in a thread is a
/// review of its own on GitHub, with no message, and is no round.
fn user_reviews<'a>(github: &'a Value, user: &str) -> Vec<&'a Value> {
    let mut reviews: Vec<&Value> = github["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["author"] == user && r["state"] != "APPROVED")
        .filter(|r| {
            let starts = r["comments"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c["reply_to"].is_null());
            starts || r["body"].as_str().is_some_and(|b| !b.trim().is_empty())
        })
        .collect();
    reviews.sort_by_key(|r| {
        (
            r["submitted_at"].as_str().unwrap_or_default().to_string(),
            r["id"].as_i64().unwrap_or_default(),
        )
    });
    reviews
}

/// replies as follow-up.json keeps them: author, time, text, and link, oldest first.
fn kept_replies(mut replies: Vec<&Value>) -> Vec<Value> {
    replies.sort_by_key(|r| r["created_at"].as_str().unwrap_or_default().to_string());
    replies
        .into_iter()
        .map(|r| json!({"author": r["author"], "created_at": r["created_at"], "body": r["body"], "url": r["url"]}))
        .collect()
}

/// The replies to a review message posted at posted_at: the comments in github's PR conversation
/// written after it, by anyone but user and a bot (is_bot; bots is [github] review_bots).
fn message_replies(
    github: Option<&Value>,
    posted_at: Option<jiff::Timestamp>,
    user: &str,
    bots: &[String],
) -> Vec<Value> {
    let replies: Vec<&Value> = github
        .and_then(|g| g["comments"].as_array())
        .into_iter()
        .flatten()
        .filter(|c| {
            let written = c["created_at"].as_str().and_then(fsx::parse_time);
            let after = matches!((written, posted_at), (Some(w), Some(p)) if w > p);
            after && c["author"] != user && c["bot"] != true && !is_bot(&c["author"], bots)
        })
        .collect();
    kept_replies(replies)
}

/// The user's own comments in github's PR conversation written after posted_at, oldest first, which
/// the follow-up's prompt shows beside a review message so its agent doesn't ask the same again.
/// Deciding whether to queue a follow-up leaves them out (new_replies).
fn own_comments(
    github: Option<&Value>,
    posted_at: Option<jiff::Timestamp>,
    user: &str,
) -> Vec<Value> {
    let yours: Vec<&Value> = github
        .and_then(|g| g["comments"].as_array())
        .into_iter()
        .flatten()
        .filter(|c| {
            let written = c["created_at"].as_str().and_then(fsx::parse_time);
            matches!((written, posted_at), (Some(w), Some(p)) if w > p) && c["author"] == user
        })
        .collect();
    kept_replies(yours)
}

/// Whether the PR's body changed between then and now, two runs' github.json; null when either is
/// unknown.
fn body_changed(then: Option<&Value>, now: Option<&Value>) -> Value {
    let body = |g: Option<&Value>| g.and_then(|g| g["pr"]["body"].as_str().map(str::to_string));
    match (body(then), body(now)) {
        (Some(then), Some(now)) => json!(then.trim() != now.trim()),
        _ => Value::Null,
    }
}

/// The review IDs of the reviews posted from repo's PR pr's runs with whooper submit, each with its
/// run folder.
fn posted_runs(state: &Path, repo: &str, pr: i64) -> HashMap<i64, PathBuf> {
    runs_of(state, repo, pr)
        .into_iter()
        .filter_map(|run| Some((review_id(&run)?, run)))
        .collect()
}

/// The rounds and items of a follow-up, from github, this run's github.json: each review of the user's
/// (user_reviews) is a round, r1 the oldest, with its message as item r<n>-m when it has one, its
/// replies the comments in the PR's conversation since (message_replies), and each thread it started
/// as r<n>-c1, r<n>-c2, ..., in the order GitHub lists them, with the thread's replies oldest first,
/// whether GitHub shows the thread resolved and outdated, and its GraphQL node ID, which whooper submit
/// resolves a retracted comment's thread by (null when unknown). posted maps the
/// reviews posted with whooper submit to their runs, whose github.json tells whether the PR's body
/// changed since; a message names that run (posted_run), whose github.json the prompt points at.
fn from_github(
    github: &Value,
    user: &str,
    bots: &[String],
    posted: &HashMap<i64, PathBuf>,
) -> (Vec<Value>, Vec<Value>) {
    let all: Vec<&Value> = github["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["comments"].as_array().into_iter().flatten())
        .collect();
    let threads = github["threads"].as_array().cloned().unwrap_or_default();
    let pr_url = github["pr"]["url"].as_str().unwrap_or_default();
    let (mut rounds, mut items) = (vec![], vec![]);
    for (i, review) in user_reviews(github, user).into_iter().enumerate() {
        let n = i + 1;
        let url = review["id"]
            .as_i64()
            .map(|id| json!(format!("{pr_url}#pullrequestreview-{id}")))
            .unwrap_or(Value::Null);
        rounds.push(json!({"round": n, "review_id": review["id"], "url": url,
                           "submitted_at": review["submitted_at"], "commit": review["commit"]}));
        if let Some(body) = review["body"].as_str().filter(|b| !b.trim().is_empty()) {
            let posted_at = review["submitted_at"].as_str().and_then(fsx::parse_time);
            let from = review["id"].as_i64().and_then(|id| posted.get(&id));
            let then = from.and_then(|run| fsx::read_json(&run.join("github.json")));
            items.push(json!({
                "id": format!("r{n}-{REVIEW_MESSAGE}"), "round": n, "kind": "message",
                "github_id": review["id"], "url": url, "body": body,
                "replies": message_replies(Some(github), posted_at, user, bots),
                "yours": own_comments(Some(github), posted_at, user),
                "body_changed": body_changed(then.as_ref(), Some(github)),
                "posted_run": from.map(|run| fsx::name_of(run)),
            }));
        }
        let started = review["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["reply_to"].is_null());
        for (k, c) in started.enumerate() {
            let replies = all
                .iter()
                .copied()
                .filter(|r| !c["id"].is_null() && r["reply_to"] == c["id"])
                .collect();
            let thread = threads.iter().find(|t| t["comment"] == c["id"]);
            let state = |key: &str| thread.map_or(Value::Null, |t| t[key].clone());
            items.push(json!({
                "id": format!("r{n}-c{}", k + 1), "round": n, "kind": "comment",
                "github_id": c["id"], "url": c["url"], "path": c["path"], "line": c["line"],
                "side": "RIGHT", "commit": c["commit"], "body": c["body"], "replies": kept_replies(replies),
                "resolved": state("resolved"), "outdated": state("outdated"), "thread_id": state("id"),
            }));
        }
    }
    (rounds, items)
}

/// The rounds and items of a follow-up when github, this run's github.json, lacks the review posted
/// from the run `from` (submit, its submit.json): only that review, from what Whooper posted, as round
/// n, its place among the reviews the user posted as comments from the PR's runs, with no thread
/// replies or links; its message's replies come from github when there is one.
fn from_submit(
    state: &Path,
    from: &Path,
    submit: &Object,
    github: Option<&Value>,
    user: &str,
    bots: &[String],
) -> (Vec<Value>, Vec<Value>) {
    let ran = read_object(&from.join("run.json")).unwrap_or_default();
    let (repo, pr) = (
        str_of(&ran, "repo").unwrap_or_default(),
        ran.get("pr").and_then(Value::as_i64).unwrap_or_default(),
    );
    let name = fsx::name_of(from);
    let n = runs_of(state, repo, pr)
        .iter()
        .filter(|run| fsx::name_of(run) <= name && commented_head(run).is_some())
        .count()
        .max(1);
    let url = &submit["response"]["html_url"];
    let rounds = vec![
        json!({"round": n, "review_id": submit["response"]["id"], "url": url,
                             "submitted_at": submit["response"]["submitted_at"], "commit": submit["request"]["commit_id"]}),
    ];
    let mut items = vec![];
    if let Some(body) = message_of(submit) {
        let posted_at = submit["response"]["submitted_at"]
            .as_str()
            .and_then(fsx::parse_time);
        let then = fsx::read_json(&from.join("github.json"));
        items.push(json!({
            "id": format!("r{n}-{REVIEW_MESSAGE}"), "round": n, "kind": "message",
            "github_id": submit["response"]["id"], "url": url, "body": body,
            "replies": message_replies(github, posted_at, user, bots),
            "yours": own_comments(github, posted_at, user),
            // Without the PR's conversation, as when the GitHub read failed, no replies is no news.
            "replies_read": github.is_some(),
            "body_changed": body_changed(then.as_ref(), github),
            "posted_run": name,
        }));
    }
    for (k, c) in submit["request"]["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        items.push(json!({
            "id": format!("r{n}-c{}", k + 1), "round": n, "kind": "comment",
            "github_id": null, "url": null, "path": c["path"], "line": c["line"], "side": c["side"],
            "commit": submit["request"]["commit_id"], "body": c["body"], "replies": [],
            "resolved": null, "outdated": null,
        }));
    }
    (rounds, items)
}

/// For whooper-review, once it saved github.json: saves FILE in run, what item's follow-up checks: the
/// review it follows up on, the head the user posted it on, the head its diff starts at (since_head),
/// every round of the user's reviews of the PR with their items (from_github, or from_submit when
/// github.json lacks the posted review), each with what the newest earlier follow-up said of it and
/// whether that settles it (settle, with changed, the files the PR changed since each judged head),
/// and how incremental_diff found the change since. login is the user, when github.json does not name
/// the posted review's author, and bots [github] review_bots. A follow-up of local work checks the
/// findings of its chain of local reviews instead (local_rounds), and saves local: true. Returns
/// whether it saved one, which a review whose posted review's submit.json, or whose local review's
/// findings.json, is gone can't.
pub fn save(
    state: &Path,
    run: &Path,
    item: &Object,
    since: &Since,
    changed: &Changed,
    login: &str,
    bots: &[String],
) -> Result<bool> {
    let follow = item.get("follow_up").cloned().unwrap_or(Value::Null);
    let (Some(from), Some(posted)) = (follow["run_id"].as_str(), follow["head_sha"].as_str())
    else {
        return Ok(false);
    };
    let from_run = state.join("runs").join(from);
    let local = is_local(item);
    let found = if local {
        from_run
            .join("findings.json")
            .is_file()
            .then(|| (local_rounds(&local_chain(state, &from_run)), json!({})))
    } else {
        from_pr(state, run, item, &from_run, login, bots)
    };
    let Some(((rounds, mut items), about)) = found else {
        return Ok(false);
    };
    let judged = judgments(state, &judging_runs(state, item), &fsx::name_of(run));
    for i in items.iter_mut() {
        let key = item_key(i, local);
        settle(i, key.and_then(|k| judged.get(&k)), changed);
    }
    let mut saved = json!({
        "run_id": from,
        "reviewed_head": posted,
        "since_head": since_head(&follow),
        "head_sha": item.get("head_sha"),
        "review_url": about["review_url"],
        "message": about["message"],
        "rounds": rounds,
        "items": items,
        "threads_read": about["threads_read"] == true,
        "since": since.word(),
        "resolved": since.resolved_json(),
        "patch": if matches!(since, Since::Missing) { Value::Null } else { json!(PATCH) },
        // How many replies in the threads were new when sync queued it, which it checks too; null for
        // a follow-up of a code change alone.
        "new_replies": follow["new_replies"],
    });
    if local {
        saved["local"] = json!(true);
    }
    eevee_os::fs::write_atomic(
        &run.join(FILE),
        (fsx::pretty(&saved) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(true)
}

/// The rounds and items of a PR's follow-up whose posted review is from_run's (from_github, or
/// from_submit when run's github.json lacks it), with the review's link and message and whether the
/// threads came from github.json (threads_read); None when from_run's submit.json is gone.
fn from_pr(
    state: &Path,
    run: &Path,
    item: &Object,
    from_run: &Path,
    login: &str,
    bots: &[String],
) -> Option<(Rounds, Value)> {
    let submit = read_object(&from_run.join("submit.json"))?;
    let github = fsx::read_json(&run.join("github.json"));
    let review = &submit["response"]["id"];
    let found = github
        .as_ref()
        .and_then(|g| g["reviews"].as_array())
        .and_then(|reviews| {
            reviews
                .iter()
                .find(|r| !review.is_null() && &r["id"] == review)
        });
    let user = found
        .and_then(|r| r["author"].as_str())
        .unwrap_or(login)
        .to_string();
    let (repo, pr) = (
        str_of(item, "repo").unwrap_or_default(),
        item.get("pr").and_then(Value::as_i64).unwrap_or_default(),
    );
    let checked = match (github.as_ref(), found) {
        (Some(g), Some(_)) => from_github(g, &user, bots, &posted_runs(state, repo, pr)),
        _ => from_submit(state, from_run, &submit, github.as_ref(), &user, bots),
    };
    let about = json!({"review_url": submit["response"]["html_url"], "message": submit["request"]["body"],
                       "threads_read": found.is_some()});
    Some((checked, about))
}

/// What run's FILE says, or None for a review that is no follow-up.
pub fn read(run: &Path) -> Option<Object> {
    read_object(&run.join(FILE))
}

/// The items a follow-up checks, from saved, its FILE: its items, or in a follow-up from before rounds,
/// its review message as m, then its comments c1, c2, ..., each with its kind, message or comment.
pub fn items(saved: &Object) -> Vec<Value> {
    if let Some(items) = saved.get("items").and_then(Value::as_array) {
        return items.clone();
    }
    let message = saved.get("review_message").filter(|m| m.is_object());
    let comments = saved.get("comments").and_then(Value::as_array);
    let kinds = message
        .map(|m| (m, "message"))
        .into_iter()
        .chain(comments.into_iter().flatten().map(|c| (c, "comment")));
    kinds
        .map(|(item, kind)| {
            let mut item = item.clone();
            item["kind"] = json!(kind);
            item
        })
        .collect()
}

/// The IDs of the items a follow-up checks, which the overview's follow_up may name, settled ones too,
/// in case the agent finds one no longer holds; None for a review that is no follow-up.
pub fn ids(run: &Path) -> Option<HashSet<String>> {
    let saved = read(run)?;
    Some(
        items(&saved)
            .iter()
            .filter_map(|c| c["id"].as_str().map(String::from))
            .collect(),
    )
}

/// A follow-up run's items, every round's, and the entries its kept overview (diff::read_overview)
/// gives them; None for a review that is no follow-up or whose overview says nothing of its items.
fn judged_items(run: &Path) -> Option<(Vec<Value>, Vec<Value>)> {
    let saved = read(run)?;
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let crate::diff::Overview::Kept { overview, .. } = crate::diff::read_overview(run, &patch)
    else {
        return None;
    };
    let entries = overview["follow_up"]["comments"].as_array()?.clone();
    Some((items(&saved), entries))
}

/// An item's status: its entry's, else for a settled item the one that settled it, else none.
fn item_status<'a>(entries: &'a [Value], item: &'a Value) -> Option<&'a str> {
    match entries.iter().find(|e| e["id"] == item["id"]) {
        Some(entry) => entry["status"].as_str(),
        None if item["settled"] == true => item["earlier"]["status"].as_str(),
        None => None,
    }
}

/// What run, a follow-up, found of the items it checks, as whooper review-local-work --json prints it:
/// the review it follows up on (of_run), the head its diff starts at, the overview's summary, the
/// counts (addressed, with the words the lists say), and each item, every round's, with its ID, round,
/// the run and finding it came from (local work's), where it is, its title, its status (item_status,
/// or unchecked when it has none), whether an earlier follow-up settled it, and that judgment's
/// summary, evidence, problem, and the file and line the evidence points at. None for a review that
/// is no follow-up.
pub fn report(run: &Path) -> Option<Value> {
    let saved = read(run)?;
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let summary = match crate::diff::read_overview(run, &patch) {
        crate::diff::Overview::Kept { overview, .. } => overview["follow_up"]["summary"].clone(),
        _ => Value::Null,
    };
    let (items, entries) = judged_items(run).unwrap_or_else(|| (items(&saved), vec![]));
    let listed: Vec<Value> = items
        .iter()
        .map(|item| {
            let entry = entries.iter().find(|e| e["id"] == item["id"]);
            let settled = entry.is_none() && item["settled"] == true;
            let judgment = entry.or(settled.then_some(&item["earlier"]));
            let said = |key: &str| judgment.and_then(|j| j.get(key)).cloned().unwrap_or(Value::Null);
            json!({"id": item["id"], "round": item["round"], "run_id": item["run_id"],
                   "finding_id": item["finding_id"], "path": item["path"], "line": item["line"],
                   "title": item["title"], "status": item_status(&entries, item).unwrap_or("unchecked"),
                   "settled": settled, "summary": said("summary"), "evidence": said("evidence"),
                   "problem": said("problem"), "evidence_path": said("path"),
                   "evidence_line": said("line")})
        })
        .collect();
    let counts = addressed(run);
    Some(json!({
        "of_run": saved.get("run_id"),
        "since_head": saved.get("since_head"),
        "summary": summary,
        "counts": counts.as_ref().map(Addressed::to_json),
        "words": counts.as_ref().map(Addressed::words),
        "items": listed,
    }))
}

/// Whether run, a follow-up, judged its newest round's review message to ask nothing (no_ask), and
/// every earlier round's message settled (fixed, answered, or no_ask), so a conversation comment has
/// no question left to answer.
fn message_asks_nothing(run: &Path) -> bool {
    let Some((items, entries)) = judged_items(run) else {
        return false;
    };
    let newest = items.iter().filter_map(|i| i["round"].as_u64()).max();
    let messages: Vec<&Value> = items.iter().filter(|i| i["kind"] == "message").collect();
    let newest_asks_nothing = messages
        .iter()
        .any(|i| i["round"].as_u64() == newest && item_status(&entries, i) == Some("no_ask"));
    newest_asks_nothing
        && messages.iter().all(|i| {
            matches!(
                item_status(&entries, i),
                Some("fixed" | "answered" | "no_ask")
            )
        })
}

/// The comments of run, a follow-up, that its kept overview says were wrong themselves (doesnt_hold),
/// each with the evidence, in the overview's order, then the settled ones an earlier follow-up found
/// so, with its evidence, until a follow-up that offered their retraction is submitted (offered), as
/// the user posted it or left it out then, or GitHub shows their thread resolved. Empty for a review
/// that is no follow-up or says none.
pub fn retracted(run: &Path) -> Vec<(Value, String)> {
    let Some(saved) = read(run) else {
        return vec![];
    };
    // A follow-up whose overview says nothing of its items still carries the settled ones.
    let (items, entries) = judged_items(run).unwrap_or_else(|| (items(&saved), vec![]));
    let judged = entries
        .iter()
        .filter(|e| e["status"] == "doesnt_hold")
        .filter_map(|e| {
            let item = items.iter().find(|i| i["id"] == e["id"])?;
            Some((item.clone(), e["evidence"].as_str()?.to_string()))
        });
    let settled = items.iter().filter(|i| {
        i["settled"] == true
            && i["earlier"]["status"] == "doesnt_hold"
            && i["resolved"] != true
            && !entries.iter().any(|e| e["id"] == i["id"])
            && !offered(run, i)
    });
    let settled =
        settled.filter_map(|i| Some((i.clone(), i["earlier"]["evidence"].as_str()?.to_string())));
    judged.chain(settled).collect()
}

/// Whether a follow-up of run's PR other than run, which the user submitted or is submitting, offered
/// the retraction of item, settled at an earlier follow-up's doesnt_hold: that follow-up, or one that
/// settled item at the same judgment and so drafted it again.
fn offered(run: &Path, item: &Value) -> bool {
    let by = &item["earlier"]["run_id"];
    let ran = read_object(&run.join("run.json")).unwrap_or_default();
    let (Some(state), Some(repo), Some(pr)) = (
        run.parent().and_then(Path::parent),
        str_of(&ran, "repo"),
        ran.get("pr").and_then(Value::as_i64),
    ) else {
        return false;
    };
    runs_of(state, repo, pr)
        .iter()
        .filter(|other| {
            fsx::name_of(other) != fsx::name_of(run) && other.join("submit.json").exists()
        })
        .any(|other| {
            *by == fsx::name_of(other)
                || read(other).is_some_and(|saved| {
                    items(&saved).iter().any(|i| {
                        i["github_id"] == item["github_id"]
                            && i["settled"] == true
                            && i["earlier"]["run_id"] == *by
                    })
                })
        })
}

/// What the overview Whooper keeps (diff::read_overview) says of a follow-up's items, every round's:
/// each item's status is its entry's, else for a settled item the one that settled it, else none.
/// How many were fixed or answered and hold, how many there are to address (a message that asks
/// nothing, no_ask, and a comment that was wrong itself, doesnt_hold, are none), how many the author fixed or answered in a way that doesn't hold
/// (fixed_incorrectly, answer_wrong), whether the newest round's message is still open, how many items
/// of each earlier round are still open or unchecked, and how many GitHub shows resolved whose fix or
/// answer is missing or doesn't hold. None for a review that is no follow-up or whose overview says
/// nothing of its items.
pub fn addressed(run: &Path) -> Option<Addressed> {
    let (items, entries) = judged_items(run)?;
    let newest = items.iter().filter_map(|i| i["round"].as_u64()).max();
    let mut counts = Addressed {
        done: 0,
        total: 0,
        wrong: 0,
        message_open: false,
        earlier_open: vec![],
        resolved_unfixed: 0,
    };
    for item in &items {
        let status = item_status(&entries, item);
        let open = matches!(status, None | Some("open"));
        let wrong = matches!(status, Some("fixed_incorrectly" | "answer_wrong"));
        counts.done += usize::from(matches!(status, Some("fixed" | "answered")));
        counts.total += usize::from(!matches!(status, Some("no_ask" | "doesnt_hold")));
        counts.wrong += usize::from(wrong);
        counts.resolved_unfixed += usize::from(item["resolved"] == true && (open || wrong));
        let round = item["round"].as_u64();
        match round.filter(|r| Some(*r) < newest) {
            Some(r) if open => match counts.earlier_open.iter_mut().find(|(n, _)| *n == r) {
                Some((_, count)) => *count += 1,
                None => counts.earlier_open.push((r, 1)),
            },
            Some(_) => {}
            None => counts.message_open |= item["kind"] == "message" && status == Some("open"),
        }
    }
    counts.earlier_open.sort();
    Some(counts)
}

/// What addressed counts.
#[derive(Debug, PartialEq)]
pub struct Addressed {
    pub done: usize,
    pub total: usize,
    pub wrong: usize,
    pub message_open: bool,
    /// For each earlier round with items still open or unchecked, (round, how many), oldest first.
    pub earlier_open: Vec<(u64, usize)>,
    pub resolved_unfixed: usize,
}

impl Addressed {
    /// The words the lists and notifications say, such as "2 of 4 addressed · 1 doesn't hold",
    /// "3 of 4 addressed · review message still open", or "5 of 8 addressed · 2 from round 1 still
    /// open · 1 resolved on GitHub but not fixed".
    pub fn words(&self) -> String {
        let mut words = format!("{} of {} addressed", self.done, self.total);
        if self.wrong > 0 {
            words.push_str(&format!(
                " · {} {}",
                self.wrong,
                if self.wrong == 1 {
                    "doesn't hold"
                } else {
                    "don't hold"
                }
            ));
        }
        if !self.earlier_open.is_empty() {
            let rounds: Vec<String> = self
                .earlier_open
                .iter()
                .map(|(round, count)| format!("{count} from round {round}"))
                .collect();
            words.push_str(&format!(" · {} still open", rounds.join(" and ")));
        }
        if self.resolved_unfixed > 0 {
            words.push_str(&format!(
                " · {} resolved on GitHub but not fixed",
                self.resolved_unfixed
            ));
        }
        if self.message_open {
            words.push_str(" · review message still open");
        }
        words
    }

    /// The short words a list's row says, so they fit it: how many items still wait on the author of
    /// how many there are to address, "3 of 8 open", counting every round's and the review message,
    /// and an item fixed or answered in a way that doesn't hold; "all addressed" once none waits.
    /// None when nothing asks to be addressed. Your comments and the notifications say which (words).
    pub fn row_words(&self) -> Option<String> {
        let open = self.total.saturating_sub(self.done);
        match (self.total, open) {
            (0, _) => None,
            (_, 0) => Some("all addressed".into()),
            (total, open) => Some(format!("{open} of {total} open")),
        }
    }

    /// The counts as whooper show gives them to the lists (status::follow_up_counts).
    pub fn to_json(&self) -> Value {
        json!({"addressed": self.done, "total": self.total, "wrong": self.wrong,
               "message_open": self.message_open, "earlier_open": self.earlier_open,
               "resolved_unfixed": self.resolved_unfixed})
    }

    /// The counts to_json gave, or None without addressed and total.
    pub fn from_json(counts: &Value) -> Option<Addressed> {
        let count = |key: &str| counts[key].as_u64().map(|n| n as usize);
        Some(Addressed {
            done: count("addressed")?,
            total: count("total")?,
            wrong: count("wrong").unwrap_or(0),
            message_open: counts["message_open"] == true,
            earlier_open: counts["earlier_open"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pair| Some((pair[0].as_u64()?, pair[1].as_u64()? as usize)))
                .collect(),
            resolved_unfixed: count("resolved_unfixed").unwrap_or(0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PR_URL: &str = "https://github.com/o/r/pull/12";

    fn comment(
        id: i64,
        reply_to: Option<i64>,
        author: &str,
        at: &str,
        path: &str,
        body: &str,
    ) -> Value {
        json!({"id": id, "url": format!("u{id}"), "reply_to": reply_to, "author": author, "created_at": at,
               "path": path, "line": 3, "commit": "c1", "body": body})
    }

    /// The PR's conversation across two rounds of sam's: round 1 (review 7) on 2031-07-27 with a
    /// message and comments 70 and 71, which alice answered in review 8; a reply sam posted in 70's
    /// thread later (review 10, no round); bob's review 9; sam's approval 11, no round either; and
    /// round 2 (review 12) on 2031-07-29 with comment 120. GitHub shows 71's thread resolved.
    fn two_rounds() -> Value {
        let review = |id: i64,
                      author: &str,
                      state: &str,
                      at: &str,
                      body: &str,
                      comments: Vec<Value>| {
            json!({"id": id, "author": author, "state": state, "submitted_at": at, "commit": format!("h{id}"),
                   "body": body, "comments": comments})
        };
        json!({"pr": {"url": PR_URL, "body": "b"},
            "reviews": [
                review(7, "sam", "COMMENTED", "2031-07-27T01:00:00Z", "Why a queue?", vec![
                    comment(70, None, "sam", "2031-07-27T01:00:00Z", "a.txt", "Why 3?"),
                    comment(71, None, "sam", "2031-07-27T01:00:00Z", "b.txt", "Typo."),
                ]),
                review(8, "alice", "COMMENTED", "2031-07-28T01:00:00Z", "", vec![
                    comment(80, Some(71), "alice", "2031-07-28T01:00:00Z", "b.txt", "Fixed."),
                ]),
                review(9, "bob", "COMMENTED", "2031-07-28T02:00:00Z", "", vec![
                    comment(90, None, "bob", "2031-07-28T02:00:00Z", "a.txt", "Looks fine."),
                ]),
                review(10, "sam", "COMMENTED", "2031-07-28T03:00:00Z", "", vec![
                    comment(100, Some(70), "sam", "2031-07-28T03:00:00Z", "a.txt", "Still 3?"),
                ]),
                review(11, "sam", "APPROVED", "2031-07-28T04:00:00Z", "LGTM", vec![
                    comment(110, None, "sam", "2031-07-28T04:00:00Z", "a.txt", "nit: 4"),
                ]),
                review(12, "sam", "COMMENTED", "2031-07-29T01:00:00Z", "", vec![
                    comment(120, None, "sam", "2031-07-29T01:00:00Z", "c.txt", "And here?"),
                ]),
            ],
            "comments": [
                {"id": 5, "url": "ic5", "author": "alice", "bot": false, "created_at": "2031-07-28T05:00:00Z", "body": "No queue needed."},
            ],
            "threads": [{"comment": 70, "resolved": false, "outdated": true, "id": "PRRT_70"},
                        {"comment": 71, "resolved": true, "outdated": false}]})
    }

    #[test]
    fn every_round_of_the_users_reviews_is_listed_with_its_threads_replies_and_state() {
        let (rounds, items) = from_github(&two_rounds(), "sam", &[], &HashMap::new());
        let numbered: Vec<(&Value, &Value)> = rounds
            .iter()
            .map(|r| (&r["round"], &r["review_id"]))
            .collect();
        assert_eq!(numbered, [(&json!(1), &json!(7)), (&json!(2), &json!(12))]);
        let ids: Vec<&str> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["r1-m", "r1-c1", "r1-c2", "r2-c1"]);
        let m = &items[0];
        assert_eq!(
            (&m["kind"], &m["github_id"], &m["url"], &m["body"]),
            (
                &json!("message"),
                &json!(7),
                &json!(format!("{PR_URL}#pullrequestreview-7")),
                &json!("Why a queue?")
            )
        );
        assert_eq!(m["replies"][0]["body"], "No queue needed.");
        // The user's own later reply is in the thread too, and the thread's state and node ID come with it.
        let c1 = &items[1];
        assert_eq!(
            (
                &c1["github_id"],
                &c1["replies"][0]["body"],
                &c1["resolved"],
                &c1["outdated"],
                &c1["thread_id"]
            ),
            (
                &json!(70),
                &json!("Still 3?"),
                &json!(false),
                &json!(true),
                &json!("PRRT_70")
            )
        );
        assert_eq!(
            (&items[2]["replies"][0]["author"], &items[2]["resolved"]),
            (&json!("alice"), &json!(true))
        );
        assert_eq!(
            (&items[3]["round"], &items[3]["resolved"]),
            (&json!(2), &Value::Null)
        );
    }

    fn judgment(status: &str, path: Option<&str>) -> Judgment {
        let mut entry = json!({"id": "c1", "summary": "s", "status": status, "evidence": "e"});
        if let Some(path) = path {
            entry["path"] = json!(path);
        }
        Judgment {
            entry,
            run_id: "20310728T060000Z-12".into(),
            head: "h1".into(),
            at: fsx::parse_time("2031-07-28T06:00:00Z"),
            resolved: json!(false),
        }
    }

    fn changed(files: &[&str]) -> Changed {
        HashMap::from([(
            "h1".to_string(),
            Some(files.iter().map(|f| f.to_string()).collect()),
        )])
    }

    /// An item an earlier follow-up found fixed stays settled while nothing changed since; new
    /// replies, an edit to its file or the one the judgment pointed at, a reopened thread, or a head git
    /// could not diff from check it again, and an item that was open, or never checked, is never
    /// settled.
    #[test]
    fn a_fixed_item_is_settled_until_a_reply_its_code_or_its_thread_changes() {
        let (_, items) = from_github(&two_rounds(), "sam", &[], &HashMap::new());
        let c2 = items[2].clone();
        let settled = |item: &Value, j: Option<&Judgment>, changed: &Changed| {
            let mut item = item.clone();
            settle(&mut item, j, changed);
            (
                item["settled"] == true,
                item["why"].as_str().map(String::from),
            )
        };
        let fixed = judgment("fixed", Some("lib.txt"));
        assert_eq!(
            settled(&c2, Some(&fixed), &changed(&["z.txt"])),
            (true, None)
        );
        let mut item = c2.clone();
        settle(&mut item, Some(&fixed), &changed(&[]));
        assert_eq!(
            (
                &item["earlier"]["status"],
                &item["earlier"]["head"],
                &item["earlier"]["path"]
            ),
            (&json!("fixed"), &json!("h1"), &json!("lib.txt"))
        );
        for (file, why) in [("b.txt", "`b.txt`"), ("lib.txt", "`lib.txt`")] {
            assert_eq!(
                settled(&c2, Some(&fixed), &changed(&[file])),
                (false, Some(format!("{why} changed since the last check")))
            );
        }
        let mut replied = c2.clone();
        replied["replies"] =
            json!([{"author": "alice", "created_at": "2031-07-28T07:00:00Z", "body": "Undid it."}]);
        assert_eq!(
            settled(&replied, Some(&fixed), &changed(&[])),
            (false, Some("new replies since the last check".into()))
        );
        let mut reopened = c2.clone();
        reopened["resolved"] = json!(false);
        let was_resolved = Judgment {
            resolved: json!(true),
            ..judgment("fixed", None)
        };
        assert_eq!(
            settled(&reopened, Some(&was_resolved), &changed(&[])),
            (
                false,
                Some("reopened on GitHub since the last check".into())
            )
        );
        assert_eq!(
            settled(
                &c2,
                Some(&fixed),
                &HashMap::from([("h1".to_string(), None)])
            ),
            (
                false,
                Some("Whooper couldn't tell what changed since the last check".into())
            )
        );
        assert_eq!(
            settled(&c2, Some(&judgment("open", None)), &changed(&[])),
            (false, None)
        );
        assert_eq!(settled(&c2, None, &changed(&[])), (false, None));
        // A message answered stays settled through code changes; one fixed does not.
        let m = &items[0];
        assert_eq!(
            settled(m, Some(&judgment("answered", None)), &changed(&["a.txt"])),
            (true, None)
        );
        assert_eq!(
            settled(m, Some(&judgment("fixed", None)), &changed(&["a.txt"])),
            (false, Some("the code changed since the last check".into()))
        );
    }

    /// A state folder with PR 12's runs: round 1 posted from run 1 (review 7) and judged by follow-up
    /// run 2, which found c1 (comment 70) open and c2 (comment 71) fixed, round 2 posted from run 2
    /// (review 12), and run 3, the follow-up of round 2, reading two_rounds.
    #[test]
    fn a_no_ask_newest_message_gates_comments_only_while_no_older_message_asks_still() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path();
        let message =
            |n: u64| json!({"id": format!("r{n}-m"), "round": n, "kind": "message", "body": "b"});
        fs::write(
            run.join(FILE),
            json!({"run_id": "r", "head_sha": "h", "items": [message(1), message(2)]}).to_string(),
        )
        .unwrap();
        let judged = |first: &str| {
            let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "e"});
            fs::write(
                run.join("overview.json"),
                json!({"verdict_reason": "r", "places": [],
                       "layers": [], "flow": null, "checked": [], "not_checked": [],
                       "follow_up": {"summary": "s", "comments": [entry("r1-m", first), entry("r2-m", "no_ask")]}})
                .to_string(),
            )
            .unwrap();
        };
        // Round 1 asked "Why a queue?" and nobody answered: a comment may answer it.
        judged("open");
        assert!(!message_asks_nothing(run));
        judged("answered");
        assert!(message_asks_nothing(run));
    }

    fn state_with_rounds() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let runs = dir.path().join("runs");
        let run = |name: &str, files: &[(&str, Value)]| {
            let folder = runs.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("run.json"),
                json!({"repo": "o/r", "pr": 12, "head_sha": "h"}).to_string(),
            )
            .unwrap();
            for (file, body) in files {
                fs::write(folder.join(file), body.to_string()).unwrap();
            }
            folder
        };
        let posted = |id: i64, head: &str| {
            json!({"status": "posted", "request": {"commit_id": head, "event": "COMMENT", "body": "", "comments": []},
                   "response": {"id": id, "html_url": format!("{PR_URL}#pullrequestreview-{id}")}})
        };
        run("20310727T000000Z-12", &[("submit.json", posted(7, "h7"))]);
        // The follow-up from before rounds that judged round 1, by c1 and c2.
        let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "e"});
        run(
            "20310728T060000Z-12",
            &[
                ("submit.json", posted(12, "h1")),
                (
                    "follow-up.json",
                    json!({"run_id": "20310727T000000Z-12", "head_sha": "h1", "comments": [
                {"id": "c1", "github_id": 70, "path": "a.txt", "line": 3, "body": "Why 3?", "replies": []},
                {"id": "c2", "github_id": 71, "path": "b.txt", "line": 3, "body": "Typo.", "replies": []}]}),
                ),
                (
                    "overview.json",
                    json!({"verdict_reason": "r", "places": [],
                "layers": [], "flow": null, "checked": [], "not_checked": [],
                "follow_up": {"summary": "s", "comments": [entry("c1", "open"), entry("c2", "fixed")]}}),
                ),
            ],
        );
        let follow = run("20310729T020000Z-12", &[("github.json", two_rounds())]);
        (dir, follow)
    }

    fn saved_items(state: &Path, follow: &Path, changed: &Changed) -> Vec<Value> {
        let item = json!({"kind": KIND, "repo": "o/r", "pr": 12, "head_sha": "h2",
                          "follow_up": {"run_id": "20310728T060000Z-12", "head_sha": "h1", "since_head": "h1"}});
        assert!(
            save(
                state,
                follow,
                item.as_object().unwrap(),
                &Since::SameBase,
                changed,
                "sam",
                &[]
            )
            .unwrap()
        );
        items(&read(follow).unwrap())
    }

    /// After round 2 is posted, round 1's comment that was still open stays in the follow-up, and the
    /// one an earlier follow-up found fixed is settled while its file did not change, by its GitHub ID
    /// though that follow-up named it c2.
    #[test]
    fn a_follow_up_of_round_2_keeps_round_1s_open_comment_and_settles_its_fixed_one() {
        let (dir, follow) = state_with_rounds();
        assert_eq!(
            judged_heads(
                dir.path(),
                &follow,
                json!({"repo": "o/r", "pr": 12}).as_object().unwrap()
            ),
            HashMap::from([("h1".to_string(), None)])
        );
        let items = saved_items(dir.path(), &follow, &changed(&["c.txt"]));
        let state: Vec<(&str, bool, Option<&str>)> = items
            .iter()
            .map(|i| {
                (
                    i["id"].as_str().unwrap(),
                    i["settled"] == true,
                    i["earlier"]["status"].as_str(),
                )
            })
            .collect();
        assert_eq!(
            state,
            [
                ("r1-m", false, None),
                ("r1-c1", false, Some("open")),
                ("r1-c2", true, Some("fixed")),
                ("r2-c1", false, None)
            ]
        );
        assert_eq!(
            read(&follow).unwrap()["rounds"].as_array().unwrap().len(),
            2
        );
        // Once the PR changes b.txt again, round 1's fixed comment is checked again.
        let items = saved_items(dir.path(), &follow, &changed(&["b.txt"]));
        assert_eq!(
            (&items[2]["settled"], &items[2]["why"]),
            (
                &json!(false),
                &json!("`b.txt` changed since the last check")
            )
        );
        assert_eq!(
            ids(&follow).unwrap(),
            HashSet::from(["r1-m", "r1-c1", "r1-c2", "r2-c1"].map(String::from))
        );
    }

    /// The counts take in every round: a settled item counts by the status that settled it, an earlier
    /// round's open or unchecked item says its round, and a thread GitHub shows resolved whose fix
    /// doesn't hold says so.
    #[test]
    fn the_counts_cover_every_round_and_name_the_earlier_rounds_still_open() {
        let (dir, follow) = state_with_rounds();
        saved_items(dir.path(), &follow, &changed(&[]));
        let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "e", "problem": "p"});
        let overview = |entries: Vec<Value>| {
            json!({"verdict_reason": "r", "places": [], "layers": [],
                   "flow": null, "checked": [], "not_checked": [], "follow_up": {"summary": "s", "comments": entries}})
        };
        fs::write(
            follow.join("overview.json"),
            overview(vec![
                entry("r1-m", "open"),
                entry("r1-c1", "open"),
                entry("r2-c1", "fixed"),
            ])
            .to_string(),
        )
        .unwrap();
        let counts = addressed(&follow).unwrap();
        assert_eq!(
            counts,
            Addressed {
                done: 2,
                total: 4,
                wrong: 0,
                message_open: false,
                earlier_open: vec![(1, 2)],
                resolved_unfixed: 0
            }
        );
        assert_eq!(
            counts.words(),
            "2 of 4 addressed · 2 from round 1 still open"
        );
        assert_eq!(Addressed::from_json(&counts.to_json()), Some(counts));

        // Round 1's c2 checked again, its thread resolved on GitHub but the fix doesn't hold.
        saved_items(dir.path(), &follow, &changed(&["b.txt"]));
        fs::write(
            follow.join("overview.json"),
            overview(vec![
                entry("r1-m", "no_ask"),
                entry("r1-c2", "fixed_incorrectly"),
            ])
            .to_string(),
        )
        .unwrap();
        let counts = addressed(&follow).unwrap();
        assert_eq!(
            counts.words(),
            "0 of 3 addressed · 1 doesn't hold · 1 from round 1 still open · 1 resolved on GitHub but not fixed"
        );

        // Round 1's c1 was wrong itself: it counts for nothing to address, and retracted names it.
        fs::write(
            follow.join("overview.json"),
            overview(vec![entry("r1-m", "no_ask"), entry("r1-c1", "doesnt_hold")]).to_string(),
        )
        .unwrap();
        let counts = addressed(&follow).unwrap();
        assert_eq!(
            counts.words(),
            "0 of 2 addressed · 1 from round 1 still open · 1 resolved on GitHub but not fixed"
        );
        let retracted: Vec<(Value, String)> = retracted(&follow);
        assert_eq!(retracted.len(), 1);
        assert_eq!(
            (&retracted[0].0["id"], retracted[0].1.as_str()),
            (&json!("r1-c1"), "e")
        );
    }

    #[test]
    fn the_words_say_when_the_newest_review_message_is_still_open() {
        let words = |message_open| {
            Addressed {
                done: 3,
                total: 4,
                wrong: 0,
                message_open,
                earlier_open: vec![],
                resolved_unfixed: 0,
            }
            .words()
        };
        assert_eq!(words(false), "3 of 4 addressed");
        assert_eq!(words(true), "3 of 4 addressed · review message still open");
        let several = Addressed {
            done: 5,
            total: 8,
            wrong: 0,
            message_open: false,
            earlier_open: vec![(1, 2), (2, 1)],
            resolved_unfixed: 0,
        };
        assert_eq!(
            several.words(),
            "5 of 8 addressed · 2 from round 1 and 1 from round 2 still open"
        );
    }

    /// A row says only how many items still wait of how many, each round's, the message, and those
    /// that don't hold among them, so the line fits; Your comments says which.
    #[test]
    fn a_rows_words_count_the_open_items_of_every_round() {
        let counts = |done, total, wrong| Addressed {
            done,
            total,
            wrong,
            message_open: true,
            earlier_open: vec![(1, 2)],
            resolved_unfixed: 0,
        };
        assert_eq!(counts(4, 7, 0).row_words().as_deref(), Some("3 of 7 open"));
        assert_eq!(counts(5, 6, 1).row_words().as_deref(), Some("1 of 6 open"));
        assert_eq!(
            counts(6, 6, 0).row_words().as_deref(),
            Some("all addressed")
        );
        assert_eq!(counts(0, 0, 0).row_words(), None);
    }

    /// A review message's replies are the comments in the PR's conversation after the review was
    /// posted, oldest first, without the user's and bots' (GitHub's Bot accounts and review_bots).
    #[test]
    fn a_review_messages_replies_are_later_conversation_comments_by_people_but_the_user() {
        let comment = |id: i64, author: &str, bot: bool, at: &str| json!({"id": id, "url": format!("c{id}"), "author": author, "bot": bot, "created_at": at, "body": format!("b{id}")});
        let github = json!({"comments": [
            comment(1, "alice", false, "2031-07-27T00:30:00Z"),
            comment(2, "alice", false, "2031-07-28T02:00:00Z"),
            comment(3, "sam", false, "2031-07-28T01:00:00Z"),
            comment(4, "example-bot", true, "2031-07-28T01:00:00Z"),
            comment(5, "ci-review-bot", false, "2031-07-28T01:00:00Z"),
            comment(6, "bob", false, "2031-07-28T01:00:00Z"),
        ]});
        let bots = vec!["ci-review-bot".to_string()];
        let replies = message_replies(
            Some(&github),
            fsx::parse_time("2031-07-27T01:00:00Z"),
            "sam",
            &bots,
        );
        let authors: Vec<&Value> = replies.iter().map(|r| &r["author"]).collect();
        assert_eq!(authors, [&json!("bob"), &json!("alice")]);
        // The user's own, which the prompt shows apart so the agent doesn't ask the same again.
        let yours = own_comments(
            Some(&github),
            fsx::parse_time("2031-07-27T01:00:00Z"),
            "sam",
        );
        let bodies: Vec<&Value> = yours.iter().map(|r| &r["body"]).collect();
        assert_eq!(bodies, [&json!("b3")]);
        assert_eq!(
            body_changed(
                Some(&json!({"pr": {"body": "old"}})),
                Some(&json!({"pr": {"body": "new"}}))
            ),
            json!(true)
        );
        assert_eq!(body_changed(None, Some(&github)), Value::Null);
    }

    /// Without the posted review in github.json, the follow-up lists what Whooper posted as its round,
    /// counted among the reviews the user posted as comments, with no replies or links.
    #[test]
    fn without_the_review_in_the_conversation_the_posted_comments_come_from_submit_json() {
        let (dir, _) = state_with_rounds();
        let from = dir.path().join("runs/20310728T060000Z-12");
        let mut submit = read_object(&from.join("submit.json")).unwrap();
        submit["request"]["comments"] =
            json!([{"path": "a.txt", "line": 3, "side": "RIGHT", "body": "Why 3?"}]);
        let (rounds, items) = from_submit(dir.path(), &from, &submit, None, "sam", &[]);
        assert_eq!(rounds[0]["round"], 2);
        assert_eq!(
            items,
            vec![
                json!({"id": "r2-c1", "round": 2, "kind": "comment", "github_id": null, "url": null,
                        "path": "a.txt", "line": 3, "side": "RIGHT", "commit": "h1", "body": "Why 3?",
                        "replies": [], "resolved": null, "outdated": null})
            ]
        );
    }

    /// A follow-up from before rounds reads as items too: m first, then c1, c2, ...
    #[test]
    fn a_follow_up_from_before_rounds_reads_as_items() {
        let saved =
            json!({"review_message": {"id": "m", "body": "Why?"}, "comments": [{"id": "c1"}]});
        let ids: Vec<(Value, Value)> = items(saved.as_object().unwrap())
            .into_iter()
            .map(|i| (i["id"].clone(), i["kind"].clone()))
            .collect();
        assert_eq!(
            ids,
            [
                (json!("m"), json!("message")),
                (json!("c1"), json!("comment"))
            ]
        );
        assert!(is_message("m") && is_message("r2-m") && !is_message("r2-c1"));
        assert_eq!(named("r1-c2"), "your round 1 comment c2");
        assert_eq!(named("r2-m"), "your round 2 review message");
        assert_eq!(named("m"), "your review message");
        assert_eq!(named("c1"), "your comment c1");
    }

    /// A sync queues a follow-up for a reply in a thread of an earlier round, and for a comment in the
    /// conversation after round 1's message, though the newest posted review, round 2, has neither.
    #[test]
    fn a_reply_in_round_1s_thread_queues_a_follow_up_after_round_2() {
        let (dir, _) = state_with_rounds();
        let newest = dir.path().join("runs/20310728T060000Z-12");
        let node = |id: i64, login: &str, at: &str, review: i64, state: &str| {
            json!({"databaseId": id, "createdAt": at, "author": {"__typename": "User", "login": login},
                   "pullRequestReview": {"databaseId": review, "state": state}})
        };
        let pr = |replies: Vec<Value>, comments: Vec<Value>, approved: bool| {
            let state = if approved { "APPROVED" } else { "COMMENTED" };
            let mut thread = vec![node(70, "sam", "2031-07-27T00:00:00Z", 7, state)];
            thread.extend(replies);
            json!({"reviewThreads": {"nodes": [{"comments": {"nodes": thread}}]},
                   "comments": {"nodes": comments},
                   "reviews": {"nodes": [{"databaseId": 7, "state": "COMMENTED", "submittedAt": "2031-07-27T00:00:00Z",
                                          "author": {"login": "sam"}, "body": "Why a queue?"}]}})
        };
        let alice = node(81, "alice", "2031-07-29T00:00:00Z", 13, "COMMENTED");
        let found = new_replies(
            dir.path(),
            &newest,
            &pr(vec![alice.clone()], vec![], false),
            &[],
            "sam",
        );
        assert_eq!(found.map(|f| (f.count, f.newest)), Some((1, 81)));
        // A thread of an approval queues none.
        assert!(
            new_replies(
                dir.path(),
                &newest,
                &pr(vec![alice], vec![], true),
                &[],
                "sam"
            )
            .is_none()
        );
        let comment = json!({"databaseId": 99, "createdAt": "2031-07-29T00:00:00Z", "author": {"__typename": "User", "login": "alice"}});
        let found = new_replies(
            dir.path(),
            &newest,
            &pr(vec![], vec![comment.clone()], false),
            &[],
            "sam",
        );
        assert_eq!(found.map(|f| f.newest), Some(99));
        // A review with a message but no date still lets the comment count.
        let mut undated = pr(vec![], vec![comment.clone()], false);
        undated["reviews"]["nodes"][0]["submittedAt"] = Value::Null;
        assert!(new_replies(dir.path(), &newest, &undated, &[], "sam").is_some());
        // With no review message, a conversation comment answers nothing.
        let mut silent = pr(vec![], vec![comment.clone()], false);
        silent["reviews"]["nodes"][0]["body"] = json!("");
        assert!(new_replies(dir.path(), &newest, &silent, &[], "sam").is_none());

        // Once the newest follow-up judged the message to ask nothing, a conversation comment alone
        // queues none; a reply in a thread still does.
        let mut saved = read(&newest).unwrap();
        saved.insert(
            "review_message".into(),
            json!({"id": "m", "body": "Nice cleanup, a few nits inline.", "replies": []}),
        );
        fs::write(
            newest.join("follow-up.json"),
            Value::Object(saved).to_string(),
        )
        .unwrap();
        let mut overview: Value =
            serde_json::from_str(&fs::read_to_string(newest.join("overview.json")).unwrap())
                .unwrap();
        overview["follow_up"]["comments"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "m", "summary": "s", "status": "no_ask", "evidence": "e"}));
        fs::write(newest.join("overview.json"), overview.to_string()).unwrap();
        assert!(
            new_replies(
                dir.path(),
                &newest,
                &pr(vec![], vec![comment.clone()], false),
                &[],
                "sam"
            )
            .is_none()
        );
        let bob = node(82, "bob", "2031-07-29T00:00:00Z", 13, "COMMENTED");
        assert!(
            new_replies(
                dir.path(),
                &newest,
                &pr(vec![bob], vec![], false),
                &[],
                "sam"
            )
            .is_some()
        );
        // A message the user posted after that follow-up started asks again, so comments count.
        let mut asked = pr(vec![], vec![comment.clone()], false);
        asked["reviews"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({
            "databaseId": 12, "state": "COMMENTED", "submittedAt": "2031-07-28T07:00:00Z",
            "author": {"login": "sam"}, "body": "Could you split this PR?"}));
        assert!(new_replies(dir.path(), &newest, &asked, &[], "sam").is_some());
    }
}
