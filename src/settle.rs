//! The settle wait ([sync] settle_minutes): a re-review or follow-up a sync queued starts only once its
//! PR has been quiet for settle_minutes, so an author who pushes and then answers the user's comments
//! a minute later gets one follow-up that sees both, not one that misses the answers and a second for
//! them.
//!
//! A sync marks the items it puts on the recheck list with queued_by "sync" (crate::sync,
//! crate::follow_up). Right before such an item's review starts, the round's look at GitHub
//! (crate::sync::look) also reads when the PR last had activity (activity): the newest of the head
//! commit's committer date, a review-thread comment or conversation comment, and an edit of the PR's
//! description, leaving out the user's own and the review bots'. GitHub keeps no time a commit was
//! pushed (Commit.pushedDate is always null now), so the committer date stands for it: a commit made
//! well before its push counts from when it was made, and only the replies and edits after it hold
//! the review back. A PR whose last activity is less than settle_minutes old keeps its item listed
//! with settles_at, the Unix time it may start, and the round goes on without it; a look that fails
//! starts it, as before the wait. When the look finds a newer head than the item's, the item moves to
//! that head first, so the one review covers the new commits too.
//!
//! whooper run looks at the list every second (Wake) and, once an item's settles_at passes, asks for a
//! round of the reviews that wait to start (crate::round::RUN_NOW), which looks at GitHub again: new
//! activity in the meantime sets a later settles_at, and the review starts once the PR stayed quiet.
//!
//! The wait holds automatic rounds, the round whooper check asks for, and the reviews a sync the user runs starts. It
//! does not hold what the user asked for one review: Rerun and Review anyway (a record that says
//! retry), and Start now and a drag into the running round (a start-now file with skips_settle).

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fsx::{self, Object, Result, read_object, str_of};

/// The field of a recheck-list item that says who queued it, and its value for a sync.
pub const QUEUED_BY: &str = "queued_by";
pub const SYNC: &str = "sync";
/// The field of a recheck-list item that holds the Unix time its review may start.
pub const FIELD: &str = "settles_at";
/// The field of a start-now file (crate::work::ask_start) that lets the review start at once.
pub const SKIPS: &str = "skips_settle";

/// Whether item, a recheck-list item, waits for its PR to settle: a sync queued it, and the user did not
/// ask for this review: its record does not say retry and no start-now file for it skips the wait.
pub fn applies(state: &Path, item: &Object) -> bool {
    if str_of(item, QUEUED_BY) != Some(SYNC) {
        return false;
    }
    let record = read_object(&crate::work::record_path(state, item));
    if record.is_some_and(|r| str_of(&r, "status") == Some("retry")) {
        return false;
    }
    let skips = read_object(&crate::work::start_path(state, item))
        .is_some_and(|mark| mark.get(SKIPS) == Some(&json!(true)));
    !(skips && crate::work::start_asked(state, item))
}

/// The settles_at of item, as it is listed now, when that is still to come and the wait applies to it.
pub fn until(state: &Path, item: &Object, now: i64) -> Option<i64> {
    let listed = read_object(&crate::work::recheck_path(state, item))?;
    let at = listed
        .get(FIELD)
        .and_then(Value::as_i64)
        .filter(|&at| at > now)?;
    (listed.get("kind") == item.get("kind") && applies(state, &listed)).then_some(at)
}

/// Whether item's settles_at passed, so a round of the reviews that wait to start takes it
/// (crate::select::select_user).
pub fn due(item: &Object, now: i64) -> bool {
    item.get(FIELD)
        .and_then(Value::as_i64)
        .is_some_and(|at| at <= now)
}

/// When a PR last had activity, from a pullRequest of crate::sync's look with ACTIVITY_FIELDS: the
/// newest of its head commit's committer date, its review-thread and conversation comments, and the
/// last edit of its description, leaving out those of login, the user, and of bots ([github]
/// review_bots and GitHub's Bot accounts). None when it has none of them.
pub fn activity(pr: &Value, bots: &[String], login: &str) -> Option<i64> {
    let others = |author: &Value| {
        !author.is_null() && author["login"] != login && !crate::follow_up::is_bot(author, bots)
    };
    let at = |text: &Value| {
        text.as_str()
            .and_then(fsx::parse_time)
            .map(|t| t.as_second())
    };
    let nodes = |v: &Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let commit = nodes(&pr["headCommit"])
        .first()
        .and_then(|n| at(&n["commit"]["committedDate"]));
    let edit = others(&pr["editor"])
        .then(|| at(&pr["lastEditedAt"]))
        .flatten();
    let comments = nodes(&pr["reviewThreads"])
        .iter()
        .flat_map(|t| nodes(&t["comments"]))
        .chain(nodes(&pr["comments"]))
        .filter(|c| others(&c["author"]))
        .filter_map(|c| at(&c["createdAt"]))
        .max();
    [commit, edit, comments].into_iter().flatten().max()
}

/// What a pullRequest of crate::sync's look reads for activity: its head commit's committer date, the
/// last 5 comments of each of its newest 100 review threads, its last 20 conversation comments, and the
/// last edit of its description, each with its author. A thread past those 100 goes unread, as for
/// crate::follow_up::REPLY_FIELDS.
pub const ACTIVITY_FIELDS: &str = "headCommit: commits(last: 1) { nodes { commit { committedDate } } } lastEditedAt editor { __typename login } reviewThreads(last: 100) { nodes { comments(last: 5) { nodes { createdAt author { __typename login } } } } } comments(last: 20) { nodes { createdAt author { __typename login } } }";

/// When item may start, as the round's look found its PR, look, right before its review would start;
/// None when it starts now. A settles_at still to come holds it without a look. A look that found a
/// newer head moves the item there first (crate::work::move_listed), in place. A PR whose newest
/// activity, at the latest now, is less than minutes old holds it until then, saved as its settles_at.
/// No look starts it, as when GitHub couldn't say.
pub fn check(
    state: &Path,
    item: &mut Object,
    look: Option<&crate::sync::Look>,
    minutes: i64,
    now: i64,
) -> Result<Option<i64>> {
    if let Some(at) = item
        .get(FIELD)
        .and_then(Value::as_i64)
        .filter(|&at| at > now)
    {
        return Ok(Some(at));
    }
    let Some(look) = look else {
        return Ok(None);
    };
    if !look.head.is_empty() && str_of(item, "head_sha") != Some(&look.head) {
        *item = crate::work::move_listed(state, item, &look.head)?;
    }
    let Some(at) = look.activity.map(|t| t.min(now) + minutes * 60) else {
        return Ok(None);
    };
    if at <= now {
        return Ok(None);
    }
    crate::work::set_listed(state, item, FIELD, json!(at))?;
    item.insert(FIELD.into(), json!(at));
    Ok(Some(at))
}

/// How often whooper run looks for items whose settles_at passed.
const WAKE_LOOK: Duration = Duration::from_secs(1);

/// whooper run's look for items whose settles_at passed (tick).
pub struct Wake {
    /// The time up to which it asked for a round for every settles_at; 0 at first, so items that came
    /// due while no whooper run ran start once it does.
    through: i64,
    looked: Option<Instant>,
}

impl Wake {
    pub fn new() -> Wake {
        Wake {
            through: 0,
            looked: None,
        }
    }

    /// Asks for a round of the reviews that wait to start (crate::round::RUN_NOW), which the running
    /// round takes too, once a recheck-list item's settles_at passed since the last look. It asks once
    /// for each settles_at, so an item select holds back, as for a skipped review, asks no more.
    pub fn tick(&mut self, state: &Path) {
        if self.looked.is_some_and(|l| l.elapsed() < WAKE_LOOK) {
            return;
        }
        self.looked = Some(Instant::now());
        let now = jiff::Timestamp::now().as_second();
        let came_due = fsx::entries(&state.join("rechecks"))
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| read_object(p))
            .filter_map(|item| item.get(FIELD).and_then(Value::as_i64))
            .any(|at| at > self.through && at <= now);
        self.through = now;
        if came_due {
            let _ = eevee_os::fs::write_atomic(
                &state.join(crate::round::RUN_NOW),
                format!("{now}\n").as_bytes(),
                0o600,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn author(login: &str, kind: &str) -> Value {
        json!({"__typename": kind, "login": login})
    }

    #[test]
    fn a_pr_quiet_long_enough_starts_now_and_one_whose_activity_is_in_the_future_waits_from_now() {
        let state = tempfile::tempdir().unwrap();
        let mut item = json!({"repo": "example-org/repo", "pr": 12, "head_sha": "a".repeat(40),
                              "kind": "re_review", "queued_by": SYNC})
        .as_object()
        .unwrap()
        .clone();
        let listed = crate::work::recheck_path(state.path(), &item);
        std::fs::create_dir_all(listed.parent().unwrap()).unwrap();
        std::fs::write(&listed, Value::Object(item.clone()).to_string()).unwrap();
        let now = 2_000_000_000;
        let look = |activity: i64| crate::sync::Look {
            repo: "example-org/repo".into(),
            pr: 12,
            state: "open".into(),
            head: "a".repeat(40),
            base: crate::base_change::BaseNow {
                base_ref: "main".into(),
                base_oid: None,
                trunk: Some("main".into()),
                parent: None,
                parent_head: None,
                merged: None,
            },
            activity: Some(activity),
        };
        // Last activity 6 minutes ago, with a 5-minute wait: it starts now.
        assert_eq!(
            check(state.path(), &mut item, Some(&look(now - 360)), 5, now).unwrap(),
            None
        );
        // A committer clock ahead of this Mac's dates the head commit an hour from now: the wait
        // counts from now, not from that hour.
        assert_eq!(
            check(state.path(), &mut item, Some(&look(now + 3600)), 5, now).unwrap(),
            Some(now + 300)
        );
        assert_eq!(item[FIELD], json!(now + 300));
        assert_eq!(read_object(&listed).unwrap()[FIELD], json!(now + 300));
    }

    #[test]
    fn activity_is_the_newest_commit_comment_or_edit_by_someone_but_the_user_and_bots() {
        let bots = vec!["ci-review-bot".to_string()];
        let comment = |at: &str, who: Value| json!({"createdAt": at, "author": who});
        let pr = json!({
            "headCommit": {"nodes": [{"commit": {"committedDate": "2031-07-27T10:00:00Z"}}]},
            "lastEditedAt": "2031-07-27T10:09:00Z", "editor": author("sam-example", "User"),
            "reviewThreads": {"nodes": [{"comments": {"nodes": [
                comment("2031-07-27T10:02:00Z", author("alice", "User")),
                comment("2031-07-27T10:08:00Z", author("sam-example", "User")),
            ]}}]},
            "comments": {"nodes": [
                comment("2031-07-27T10:03:00Z", author("alice", "User")),
                comment("2031-07-27T10:07:00Z", author("ci-review-bot", "User")),
                comment("2031-07-27T10:06:00Z", author("dependabot", "Bot")),
            ]},
        });
        let at = |t: &str| fsx::parse_time(t).unwrap().as_second();
        assert_eq!(
            activity(&pr, &bots, "sam-example"),
            Some(at("2031-07-27T10:03:00Z"))
        );
        // An edit of the description by the author counts.
        let mut edited = pr.clone();
        edited["editor"] = author("alice", "User");
        assert_eq!(
            activity(&edited, &bots, "sam-example"),
            Some(at("2031-07-27T10:09:00Z"))
        );
        // With no comments, the head commit's committer date.
        let quiet = json!({"headCommit": pr["headCommit"].clone(), "editor": null});
        assert_eq!(
            activity(&quiet, &bots, "sam-example"),
            Some(at("2031-07-27T10:00:00Z"))
        );
        assert_eq!(activity(&json!({}), &bots, "sam-example"), None);
    }
}
