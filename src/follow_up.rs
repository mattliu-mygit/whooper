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
//! overview's follow_up whether each comment was fixed, answered in its thread, or is still open,
//! whether a fix or an answer holds, and
//! re-reviews the PR at the head. The walkthrough's Your comments and the list's row ("follow-up · 2 of
//! 4 addressed · 1 doesn't hold") read the two together.
//!
//! New replies queue a follow-up too, with no code change: each sync reads the review threads and
//! the conversation comments of the open PRs whose newest posted review is a comment (REPLY_FIELDS),
//! and a reply in a thread of that review, or for a review with a message, a comment in the PR's
//! conversation after it, that the newest review of the PR has not seen, by someone other than the
//! user and no bot, queues a follow-up at the PR's head (queue_replies). Its record is named by the
//! newest such reply too (crate::work::record_path), so a later reply queues another; a code change
//! and replies at once queue one follow-up (queue). The agent judges whether each answer and fix
//! holds, and for one that does not, drafts a reply in its thread (findings.json's thread_replies),
//! which whooper submit posts as a reply there.
//!
//! The review's message is checked too, as item m (REVIEW_MESSAGE), when it is not empty: its replies
//! are the comments in the PR's conversation after the review, by someone other than the user and no
//! bot, and the agent may say it asks nothing (no_ask), which leaves it out of the counts. A review
//! message has no thread, so a reply drafted for it posts as a comment in the PR's conversation that
//! quotes the message.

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
/// review from with whooper submit, as an approval or a comment; a submit that posted only replies in
/// threads (thread_replies) posted no review and does not count. It lists every run folder, once for
/// each PR whose code changed since a sync's last look and for each a sync reads the threads of; an
/// index of posted runs is worth it only if that listing shows in a sync's time.
fn newest_posted(state: &Path, repo: &str, pr: i64) -> Option<PathBuf> {
    fsx::entries(&state.join("runs"))
        .into_iter()
        .rev()
        .find(|run| {
            crate::status::parse_run_id(&fsx::name_of(run)).is_some_and(|(_, n)| n == pr)
                && read_object(&run.join("run.json"))
                    .is_some_and(|r| str_of(&r, "repo") == Some(repo))
                && read_object(&run.join("submit.json")).is_some_and(|s| {
                    str_of(&s, "status") == Some("posted") && !s["response"]["id"].is_null()
                })
        })
}

/// The review a follow-up of newest's PR checks: the newest review the user posted of the PR, when it is
/// a comment, with the head it was posted on, and the head newest, the PR's newest review, applies to,
/// where a follow-up's diff starts. None when the newest posted review is an approval, or the user
/// skipped it or newest; removing either does not count, since sync hands over no newest run the user
/// removed but a posted comment.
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
    let skipped = |run: &Path| run.join(SKIPPED_BY_USER).exists();
    if skipped(&run) || skipped(newest) {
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

/// The ID the prompt and the overview give the posted review's message (follow-up.json's
/// review_message), apart from its comments c1, c2, ...
pub const REVIEW_MESSAGE: &str = "m";

/// What a sync reads of a PR whose newest posted review is a comment: its newest 100 review threads,
/// each with its first 100 comments, the thread's own first, and its newest 100 conversation comments.
/// GitHub counts about 1 point a PR for it. A thread or comment past them goes unread, which only a PR
/// with more than 100 threads, replies, or conversation comments meets.
pub const REPLY_FIELDS: &str = "reviewThreads(last: 100) { nodes { comments(first: 100) { nodes { databaseId createdAt author { __typename login } pullRequestReview { databaseId } } } } } comments(last: 100) { nodes { databaseId createdAt author { __typename login } } }";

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
    submit["request"]["body"]
        .as_str()
        .filter(|m| !m.trim().is_empty())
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

/// The replies, in pr, a pullRequest of REPLY_FIELDS, that queue a follow-up of newest's PR: those in
/// a thread the user's newest posted review started, a comment, by anyone but the thread's first
/// commenter, the user, and but a bot (is_bot), and when that review has a message, the PR's
/// conversation comments written after it was posted by anyone but login, the user, and a bot; each
/// one that newest, the PR's newest review, has not seen: not in its github.json, and written after it
/// started. None when there is none, or no such posted review.
pub fn new_replies(
    state: &Path,
    newest: &Path,
    pr: &Value,
    bots: &[String],
    login: &str,
) -> Option<NewReplies> {
    let posted = posted_comment(state, newest)?;
    let submit = read_object(&posted.run.join("submit.json"))?;
    let review = submit["response"]["id"].as_i64()?;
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
        if first["pullRequestReview"]["databaseId"].as_i64() != Some(review) {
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
    // A comment in the conversation answers the review's message, which has no thread, so it counts
    // only for a review with one, and only once the review was posted.
    let posted_at = submit["response"]["submitted_at"]
        .as_str()
        .and_then(fsx::parse_time);
    if message_of(&submit).is_some() {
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
    let mut follow = json!({"run_id": fsx::name_of(&posted.run), "head_sha": posted.head, "since_head": posted.since});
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
/// and select's daily limit and schedule. None while the list holds the PR at that head, or a record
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
        "reason": reason, "follow_up": follow,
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

/// The posted review's message as the item the follow-up checks (REVIEW_MESSAGE), or None for a review
/// without one: its link and text, its replies, the comments in the PR's conversation written after
/// the review was posted, oldest first, by anyone but login, the user, and a bot (is_bot), and whether
/// the PR's body changed since the review read it (body_changed; null when either body is unknown).
/// github is this run's github.json and posted_github the posted review's.
fn review_message(
    submit: &Object,
    github: Option<&Value>,
    posted_github: Option<&Value>,
    login: &str,
    bots: &[String],
) -> Option<Value> {
    let message = message_of(submit)?;
    let review_id = &submit["response"]["id"];
    // When GitHub dated the review: its conversation's date, else the one submit got back.
    let posted_at = github
        .and_then(|g| g["reviews"].as_array())
        .and_then(|reviews| {
            reviews
                .iter()
                .find(|r| !review_id.is_null() && &r["id"] == review_id)
        })
        .map(|r| &r["submitted_at"])
        .unwrap_or(&submit["response"]["submitted_at"])
        .as_str()
        .and_then(fsx::parse_time);
    let mut replies: Vec<&Value> = github
        .and_then(|g| g["comments"].as_array())
        .into_iter()
        .flatten()
        .filter(|c| {
            let written = c["created_at"].as_str().and_then(fsx::parse_time);
            let after = matches!((written, posted_at), (Some(w), Some(p)) if w > p);
            after && c["author"] != login && c["bot"] != true && !is_bot(&c["author"], bots)
        })
        .collect();
    replies.sort_by_key(|c| c["created_at"].as_str().unwrap_or_default().to_string());
    let replies: Vec<Value> = replies
        .into_iter()
        .map(|c| json!({"author": c["author"], "created_at": c["created_at"], "body": c["body"], "url": c["url"]}))
        .collect();
    let body = |g: Option<&Value>| g.and_then(|g| g["pr"]["body"].as_str().map(str::to_string));
    let body_changed = match (body(posted_github), body(github)) {
        (Some(then), Some(now)) => json!(then.trim() != now.trim()),
        _ => Value::Null,
    };
    Some(json!({
        "id": REVIEW_MESSAGE, "url": submit["response"]["html_url"], "body": message,
        "replies": replies, "body_changed": body_changed,
    }))
}

/// For whooper-review, once it saved github.json: saves FILE in run, what item's follow-up checks: the
/// review it follows up on, the head the user posted it on, the head its diff starts at (since_head),
/// the review's message and comments with their threads' replies (posted_comments), the message as an
/// item to check with its replies in the PR's conversation (review_message; login is the user and bots
/// [github] review_bots), and how incremental_diff found the change since. Returns whether it saved
/// one, which a review whose posted review's submit.json is gone can't.
pub fn save(
    state: &Path,
    run: &Path,
    item: &Object,
    since: &Since,
    login: &str,
    bots: &[String],
) -> Result<bool> {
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
    let posted_github = fsx::read_json(&state.join("runs").join(from).join("github.json"));
    let message = review_message(
        &submit,
        github.as_ref(),
        posted_github.as_ref(),
        login,
        bots,
    );
    let mut saved = json!({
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
        // How many replies in the threads were new when sync queued it, which it checks too; null for
        // a follow-up of a code change alone.
        "new_replies": follow["new_replies"],
    });
    // Left out for a review without a message, as an older Whooper leaves it out of every follow-up.
    if let Some(message) = message {
        saved["review_message"] = message;
    }
    fsx::write_file(&run.join(FILE), &(fsx::pretty(&saved) + "\n"), false)?;
    Ok(true)
}

/// What run's FILE says, or None for a review that is no follow-up.
pub fn read(run: &Path) -> Option<Object> {
    read_object(&run.join(FILE))
}

/// The IDs of the comments a follow-up checks, which the overview's follow_up may name, with
/// REVIEW_MESSAGE when it checks the review's message too; None for a review that is no follow-up.
pub fn ids(run: &Path) -> Option<HashSet<String>> {
    let saved = read(run)?;
    let mut ids: HashSet<String> = saved
        .get("comments")?
        .as_array()?
        .iter()
        .filter_map(|c| c["id"].as_str().map(String::from))
        .collect();
    if saved.get("review_message").is_some_and(Value::is_object) {
        ids.insert(REVIEW_MESSAGE.into());
    }
    Some(ids)
}

/// What the overview Whooper keeps (diff::read_overview) says of a follow-up's comments and review
/// message: how many were fixed or answered and hold, how many there are to address, how many the
/// author fixed or answered in a way that doesn't hold (fixed_incorrectly, answer_wrong), and whether
/// the review message is still open. A message that asks nothing (no_ask) is not one to address; a
/// comment or message the overview leaves out counts as not addressed. None for a review that is no
/// follow-up or whose overview says nothing of its comments.
pub fn addressed(run: &Path) -> Option<Addressed> {
    let ids = ids(run)?;
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let crate::diff::Overview::Kept { overview, .. } = crate::diff::read_overview(run, &patch)
    else {
        return None;
    };
    let entries = overview["follow_up"]["comments"].as_array()?;
    let statuses: Vec<&str> = entries
        .iter()
        .filter_map(|c| c["status"].as_str())
        .collect();
    let count = |of: &[&str]| statuses.iter().filter(|s| of.contains(s)).count();
    let message = entries
        .iter()
        .find(|c| c["id"] == REVIEW_MESSAGE)
        .and_then(|c| c["status"].as_str());
    Some(Addressed {
        done: count(&["fixed", "answered"]),
        total: ids.len() - usize::from(message == Some("no_ask")),
        wrong: count(&["fixed_incorrectly", "answer_wrong"]),
        message_open: message == Some("open"),
    })
}

/// What addressed counts.
pub struct Addressed {
    pub done: usize,
    pub total: usize,
    pub wrong: usize,
    pub message_open: bool,
}

impl Addressed {
    /// The words the lists and notifications say, such as "2 of 4 addressed · 1 doesn't hold" or
    /// "3 of 4 addressed · review message still open".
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
        if self.message_open {
            words.push_str(" · review message still open");
        }
        words
    }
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

    /// The review message's replies are the comments in the PR's conversation after the review was
    /// posted, oldest first, without the user's and bots' (GitHub's Bot accounts and review_bots).
    #[test]
    fn the_review_messages_replies_are_later_conversation_comments_by_people_but_the_user() {
        let mut posted = submit();
        posted["request"]["body"] = json!("Did you consider a batch route?");
        posted["response"]["html_url"] = json!("u7");
        let comment = |id: i64, author: &str, bot: bool, at: &str| json!({"id": id, "url": format!("c{id}"), "author": author, "bot": bot, "created_at": at, "body": format!("b{id}")});
        let github = json!({"pr": {"body": "new"},
        "reviews": [{"id": 7, "submitted_at": "2031-07-27T01:00:00Z", "comments": []}],
        "comments": [
            comment(1, "alice", false, "2031-07-27T00:30:00Z"),
            comment(2, "alice", false, "2031-07-28T02:00:00Z"),
            comment(3, "sam", false, "2031-07-28T01:00:00Z"),
            comment(4, "wandbot-3000", true, "2031-07-28T01:00:00Z"),
            comment(5, "ci-review-bot", false, "2031-07-28T01:00:00Z"),
            comment(6, "bob", false, "2031-07-28T01:00:00Z"),
        ]});
        let then = json!({"pr": {"body": "old"}});
        let bots = vec!["ci-review-bot".to_string()];
        let m = review_message(&posted, Some(&github), Some(&then), "sam", &bots).unwrap();
        assert_eq!(
            (&m["id"], &m["url"], &m["body"], &m["body_changed"]),
            (
                &json!("m"),
                &json!("u7"),
                &json!("Did you consider a batch route?"),
                &json!(true)
            )
        );
        let authors: Vec<&Value> = m["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["author"])
            .collect();
        assert_eq!(authors, [&json!("bob"), &json!("alice")]);
        assert_eq!(
            review_message(&posted, Some(&github), None, "sam", &bots).unwrap()["body_changed"],
            Value::Null
        );
        // A message of only spaces, or none, is no item to check.
        posted["request"]["body"] = json!("  \n");
        assert_eq!(
            review_message(&posted, Some(&github), None, "sam", &bots),
            None
        );
    }

    #[test]
    fn the_words_say_when_the_review_message_is_still_open() {
        let words = |message_open| {
            Addressed {
                done: 3,
                total: 4,
                wrong: 0,
                message_open,
            }
            .words()
        };
        assert_eq!(words(false), "3 of 4 addressed");
        assert_eq!(words(true), "3 of 4 addressed · review message still open");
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
