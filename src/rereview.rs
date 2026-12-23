//! What a re-review or a follow-up reviews. When the PR's earlier review finished and read the whole
//! diff, a later review of the PR reviews only what the author changed since that review's head, the
//! interdiff (follow_up::incremental_diff, which leaves out what a moved base brought), with the whole
//! PR in the worktrees as context: prompts/review-incremental.md says so. A re-review saves the
//! interdiff as PATCH; a follow-up reads its follow-up.patch. Whooper reviews the whole PR again only
//! when full_review_reason gives a reason, which run.json's scope records for the review page:
//! {incremental, since_head, reason}.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::follow_up::Since;
use crate::fsx::{self, Object, read_object, str_of};

/// The interdiff a re-review reads, in its run folder; a follow-up reads follow_up::PATCH instead.
pub const PATCH: &str = "since.patch";

/// The review a later review of the PR builds on: the head it applies to, the merge base it read that
/// head's change from (rebase::merge_base_at), when it saved one, and whether it finished having read
/// the whole diff, which an agent that declined the PR (status skipped) did not.
pub struct Earlier {
    pub head: String,
    pub merge_base: Option<String>,
    pub whole: bool,
}

/// The review item's review builds on, other than own, the run being made: for a follow-up, the PR's
/// newest review when sync queued it, at the head the follow-up's diff starts at; else the PR's newest
/// run whose review finished with findings that fit, at the head it applies to (rebase::applies_to),
/// leaving out a run the user removed, as carried::source does, since its findings aren't carried and
/// so would cover none of the PR. None when the PR has no such review.
pub fn earlier_review(state: &Path, item: &Object, own: &str) -> Option<Earlier> {
    let schema = crate::status::findings_schema().ok()?;
    let finished = |run: &Path| {
        let review = crate::status::read_review(run, &HashMap::new(), &schema);
        (review.outcome == "reviewed")
            .then(|| review.findings.is_some_and(|f| f["status"] != "skipped"))
    };
    if str_of(item, "kind") == Some(crate::follow_up::KIND) {
        let follow = item.get("follow_up")?;
        let from = state
            .join("runs")
            .join(follow["since_run"].as_str().or(follow["run_id"].as_str())?);
        let head = crate::follow_up::since_head(follow)?;
        return Some(Earlier {
            head: head.to_string(),
            merge_base: crate::rebase::merge_base_at(&from, head),
            whole: finished(&from) == Some(true),
        });
    }
    let (repo, pr) = (str_of(item, "repo")?, item.get("pr")?.as_i64()?);
    for run in fsx::entries(&state.join("runs")).into_iter().rev() {
        let name = fsx::name_of(&run);
        if name == own || crate::status::parse_run_id(&name).is_none_or(|(_, n)| n != pr) {
            continue;
        }
        let Some(ran) =
            read_object(&run.join("run.json")).filter(|r| str_of(r, "repo") == Some(repo))
        else {
            continue;
        };
        if crate::decide::hold_of_run(state, &run) == crate::decide::Hold::Removed {
            continue;
        }
        if let Some(whole) = finished(&run) {
            let head = crate::rebase::applies_to(&run, &ran)?;
            return Some(Earlier {
                merge_base: crate::rebase::merge_base_at(&run, &head),
                head,
                whole,
            });
        }
    }
    None
}

/// Why item's review reads the whole PR rather than what changed since earlier, the review it builds
/// on, whose head the change since was read from as since; None when it reviews only that change.
pub fn full_review_reason(
    item: &Object,
    earlier: Option<(&Earlier, &Since)>,
) -> Option<&'static str> {
    if item.get("force_full") == Some(&json!(true)) {
        return Some("you asked for a full review");
    }
    let Some((earlier, since)) = earlier else {
        return Some("no earlier review to build on");
    };
    if !earlier.whole {
        Some("the earlier review did not read the whole diff")
    // A follow-up of new replies alone reads the same head: it judges the replies, and nothing is new.
    } else if str_of(item, "head_sha") == Some(earlier.head.as_str())
        && str_of(item, "kind") != Some(crate::follow_up::KIND)
    {
        Some("the earlier review read this same head")
    } else {
        match since {
            Since::Missing => Some("the reviewed head is gone"),
            Since::BaseChanges => Some("replaying onto the moved base conflicted"),
            Since::SameBase | Since::Replayed | Since::Resolved(_) => None,
        }
    }
}

/// run.json's scope: whether the review read only what changed since since_head, the head of the review
/// it builds on, if any, and else why it read the whole PR; for one that read a change since whose
/// replay kept the earlier head's side of conflicts with the base (Since::Resolved), resolved too.
pub fn scope(since_head: Option<&str>, since: Option<&Since>, reason: Option<&str>) -> Value {
    let mut scope =
        json!({"incremental": reason.is_none(), "since_head": since_head, "reason": reason});
    if let Some(found @ Since::Resolved(_)) = since.filter(|_| reason.is_none()) {
        scope["resolved"] = found.resolved_json();
    }
    scope
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, head: &str, force: bool) -> Object {
        let mut item = json!({"kind": kind, "head_sha": head});
        if force {
            item["force_full"] = json!(true);
        }
        item.as_object().cloned().unwrap()
    }

    fn earlier(head: &str, whole: bool) -> Earlier {
        Earlier {
            head: head.into(),
            merge_base: None,
            whole,
        }
    }

    #[test]
    fn a_later_review_reads_what_changed_unless_a_trigger_asks_for_the_whole_pr() {
        let review = item("first_review", "h2", false);
        let read = earlier("h1", true);
        for since in [Since::SameBase, Since::Replayed] {
            assert_eq!(full_review_reason(&review, Some((&read, &since))), None);
        }
        for (since, reason) in [
            (Since::Missing, "the reviewed head is gone"),
            (
                Since::BaseChanges,
                "replaying onto the moved base conflicted",
            ),
        ] {
            assert_eq!(
                full_review_reason(&review, Some((&read, &since))),
                Some(reason)
            );
        }
        let cases = [
            (
                item("first_review", "h2", true),
                earlier("h1", true),
                "you asked for a full review",
            ),
            (
                review.clone(),
                earlier("h1", false),
                "the earlier review did not read the whole diff",
            ),
            (
                review.clone(),
                earlier("h2", true),
                "the earlier review read this same head",
            ),
        ];
        for (item, read, reason) in cases {
            assert_eq!(
                full_review_reason(&item, Some((&read, &Since::SameBase))),
                Some(reason)
            );
        }
        assert_eq!(
            full_review_reason(&review, None),
            Some("no earlier review to build on")
        );
        // A follow-up of new replies alone builds on a review of its own head.
        let replies = item(crate::follow_up::KIND, "h1", false);
        assert_eq!(
            full_review_reason(&replies, Some((&read, &Since::SameBase))),
            None
        );
    }
}
