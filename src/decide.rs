//! What the user's intent (crate::intent) does to a PR, the one rule whooper status and select both
//! apply (hold), and the section of the lists a PR's newest review goes in (section).

use std::path::Path;

use serde_json::Value;

use crate::fsx::{Object, read_object, str_of};
use crate::intent::Intent;

/// What the user's intent does to a PR at one head: nothing; parked, held out of the reviews at every
/// head; done, finished at this head; or removed, off the lists at this head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    None,
    Parked,
    Done,
    Removed,
}

impl Hold {
    /// How whooper status, whooper reviews, and whooper show give it in a review's hold: null,
    /// "parked", "done", or "removed".
    pub fn to_json(self) -> Value {
        match self {
            Hold::None => Value::Null,
            Hold::Parked => "parked".into(),
            Hold::Done => "done".into(),
            Hold::Removed => "removed".into(),
        }
    }
}

/// What intent, a PR's, does to the PR at head: status reads it at a review's head for the review's
/// section and whether it needs the user, and select at a work item's head for whether a round reviews
/// it. Parked holds at every head; done and removed only at the head the user marked, so new commits
/// bring the PR back.
pub fn hold(intent: Option<&Intent>, head: &str) -> Hold {
    match intent {
        Some(Intent::Parked { .. }) => Hold::Parked,
        Some(Intent::Done { head: at, .. }) if at == head => Hold::Done,
        Some(Intent::Removed { head: at, .. }) if at == head => Hold::Removed,
        _ => Hold::None,
    }
}

/// hold for repo's PR pr at head, from its intent.json.
pub fn hold_at(state: &Path, repo: &str, pr: i64, head: &str) -> Hold {
    hold(crate::intent::read(state, repo, pr).as_ref(), head)
}

/// hold for the run folder run's PR at the run's head, by its run.json; None for a run that names no
/// PR, such as local work's.
pub fn hold_of_run(state: &Path, run: &Path) -> Hold {
    let Some(ran) = read_object(&run.join("run.json")) else {
        return Hold::None;
    };
    match (str_of(&ran, "repo"), ran.get("pr").and_then(Value::as_i64)) {
        (Some(repo), Some(pr)) => hold_at(state, repo, pr, str_of(&ran, "head_sha").unwrap_or("")),
        _ => Hold::None,
    }
}

/// Whether whooper-rerun queued another review of the review's PR that has not started.
pub fn rerun_queued(review: &Object) -> bool {
    review
        .get("rerun_queued_at")
        .is_some_and(|at| !at.is_null())
}

/// Whether GitHub merged or closed the review's PR, by the last sync, and its review no longer runs.
fn closed(review: &Object) -> bool {
    matches!(
        review.get("pr_state").and_then(Value::as_str),
        Some("merged" | "closed")
    ) && review["outcome"] != "running"
}

/// The status group of a PR's newest review, a record whooper status made with its hold: None once the
/// user removed it; local for local work; parked while the user parked its PR; reviewing while a rerun
/// the user queued waits for its round, since the next review is on its way as for one that waits, and
/// the run it reruns no longer needs the user; done when GitHub merged or closed the PR, before the
/// review started, which left nothing to review, or after; not-reviewed when the review agent declined
/// to review the PR, until the user submits it; ready or look while it waits on the user's decision,
/// look when its submit pushed the fixes but didn't post it (unposted), until the user posts it with
/// whooper submit --post-only or records with --posted-by-hand that they posted it;
/// done once the user is finished with it, by posting it or marking it done at its head; reviewing
/// while it runs or waits without a cause that stops every review; waiting while it waits or failed at
/// such a cause; and failed when it failed at a cause of its own PR's.
pub fn section(review: &Object) -> Option<&'static str> {
    if review["removed_by_user"] == true {
        return None;
    }
    // Local work is in a group of its own, which waits on no one: no one submits it.
    if review.get("local").is_some_and(|l| !l.is_null()) {
        return Some("local");
    }
    if review.get("hold").is_some_and(|h| h == "parked") {
        return Some("parked");
    }
    let closed = closed(review);
    // Marked done at its head, which holds once the review no longer runs, as merged or closed does.
    let done = review["hold"] == "done" && review["outcome"] != "running";
    if !closed && rerun_queued(review) {
        return Some("reviewing");
    }
    if review["outcome"] == "not_reviewed" {
        return Some("done");
    }
    let reviewed = review["outcome"] == "reviewed";
    if reviewed && review["skipped"] == true && review["submitted"].is_null() && !closed && !done {
        return Some("not-reviewed");
    }
    let finished = !review["submitted"].is_null()
        || closed
        || done
        || reviewed && review["needs_you"] == false;
    if reviewed && review["needs_you"] == true && !finished {
        // A submit that pushed the fixes but failed to post the review locks the page's Submit, so
        // nothing approves it from Whooper: the user posts it on GitHub by hand.
        return Some(
            if review["safe_to_approve"] == true && review.get("unposted") != Some(&true.into()) {
                "ready"
            } else {
                "look"
            },
        );
    }
    if finished {
        return Some("done");
    }
    if review["outcome"] == "running" {
        return Some("reviewing");
    }
    let blocking = review["cause"]["scope"] == "all";
    if review["outcome"] == "waiting" {
        return Some(if blocking { "waiting" } else { "reviewing" });
    }
    Some(if blocking { "waiting" } else { "failed" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hold_parks_a_pr_at_every_head_and_marks_it_done_or_removed_at_one() {
        assert_eq!(hold(None, "h1"), Hold::None);
        assert_eq!(hold(Some(&Intent::Parked { at: 1 }), "h1"), Hold::Parked);
        let done = Intent::Done {
            head: "h1".into(),
            at: 1,
        };
        assert_eq!(hold(Some(&done), "h1"), Hold::Done);
        assert_eq!(hold(Some(&done), "h2"), Hold::None);
        let removed = Intent::Removed {
            head: "h1".into(),
            at: 1,
        };
        assert_eq!(hold(Some(&removed), "h1"), Hold::Removed);
        assert_eq!(hold(Some(&removed), "h2"), Hold::None);
    }

    #[test]
    fn a_parked_pr_and_a_merged_or_closed_one_leave_the_sections_that_wait_on_the_user() {
        let review = |fields: Value| {
            let mut r = json!({"outcome": "reviewed", "skipped": false, "submitted": null,
                "needs_you": true, "safe_to_approve": false, "cause": null, "hold": null,
                "removed_by_user": false, "pr_state": "open", "rerun_queued_at": null});
            for (k, v) in fields.as_object().unwrap() {
                r[k] = v.clone();
            }
            r.as_object().cloned().unwrap()
        };
        let failed = json!({"outcome": "failed", "needs_you": true, "cause": {"scope": "pr"}});
        for (fields, group) in [
            (json!({}), Some("look")),
            (json!({"safe_to_approve": true}), Some("ready")),
            // A submit that pushed the fixes but didn't post waits on the user, who posts by hand.
            (
                json!({"safe_to_approve": true, "unposted": true}),
                Some("look"),
            ),
            // Parked holds every section, a running review's and a queued rerun's too.
            (
                json!({"hold": "parked", "needs_you": false}),
                Some("parked"),
            ),
            (
                json!({"hold": "parked", "outcome": "running", "needs_you": false}),
                Some("parked"),
            ),
            (
                json!({"hold": "parked", "rerun_queued_at": "t", "needs_you": false}),
                Some("parked"),
            ),
            (failed.clone(), Some("failed")),
            // Removed hides a parked review.
            (json!({"hold": "parked", "removed_by_user": true}), None),
            // A merged or closed PR is done, whatever its review said, unless it still runs.
            (
                json!({"pr_state": "merged", "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"pr_state": "closed", "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"pr_state": "merged", "skipped": true, "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"pr_state": "merged", "outcome": "failed", "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"pr_state": "merged", "rerun_queued_at": "t", "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"pr_state": "merged", "outcome": "running", "needs_you": false}),
                Some("reviewing"),
            ),
            (json!({"rerun_queued_at": "t"}), Some("reviewing")),
            // Done at its head: in Done, a failed review's too, no longer waiting on the user; a
            // review that runs at that head is in Reviewing.
            (json!({"hold": "done", "needs_you": false}), Some("done")),
            (
                json!({"hold": "done", "outcome": "failed", "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"hold": "done", "skipped": true, "needs_you": false}),
                Some("done"),
            ),
            (
                json!({"hold": "done", "outcome": "running", "needs_you": false}),
                Some("reviewing"),
            ),
            (
                json!({"skipped": true, "needs_you": false}),
                Some("not-reviewed"),
            ),
        ] {
            assert_eq!(section(&review(fields.clone())), group, "{fields}");
        }
    }
}
