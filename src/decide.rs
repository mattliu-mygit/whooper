//! What the user's intent (crate::intent) does to a PR, the one rule whooper status and select both
//! apply (hold), and the section of the lists a PR's newest review goes in (section).

use serde_json::Value;

use crate::fsx::Object;
use crate::intent::Intent;

/// What the user's intent does to a PR: nothing, or parked, held out of the reviews at every head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    None,
    Parked,
}

impl Hold {
    /// How whooper status, whooper reviews, and whooper show give it in a review's hold: null, or
    /// "parked".
    pub fn to_json(self) -> Value {
        match self {
            Hold::None => Value::Null,
            Hold::Parked => "parked".into(),
        }
    }
}

/// What intent, a PR's, does to the PR: status reads it for the review's section and whether it
/// needs the user, and select for whether a round reviews the PR.
pub fn hold(intent: Option<&Intent>) -> Hold {
    match intent {
        Some(Intent::Parked { .. }) => Hold::Parked,
        None => Hold::None,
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
/// to review the PR, until the user submits it; ready or look while it waits on the user's decision;
/// done once the user is finished with it; reviewing while it runs or waits without a cause that stops
/// every review; waiting while it waits or failed at such a cause; and failed when it failed at a cause
/// of its own PR's.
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
    if !closed && rerun_queued(review) {
        return Some("reviewing");
    }
    if review["outcome"] == "not_reviewed" {
        return Some("done");
    }
    let reviewed = review["outcome"] == "reviewed";
    if reviewed && review["skipped"] == true && review["submitted"].is_null() && !closed {
        return Some("not-reviewed");
    }
    let finished =
        !review["submitted"].is_null() || closed || reviewed && review["needs_you"] == false;
    if reviewed && review["needs_you"] == true && !finished {
        return Some(if review["safe_to_approve"] == true {
            "ready"
        } else {
            "look"
        });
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
    fn hold_parks_a_pr_the_user_parked() {
        assert_eq!(hold(None), Hold::None);
        assert_eq!(hold(Some(&Intent::Parked { at: 1 })), Hold::Parked);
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
            (
                json!({"skipped": true, "needs_you": false}),
                Some("not-reviewed"),
            ),
        ] {
            assert_eq!(section(&review(fields.clone())), group, "{fields}");
        }
    }
}
