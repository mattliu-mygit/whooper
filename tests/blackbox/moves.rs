//! Black-box tests of whooper done and remove, which hold a PR at one head, unlike park: a review
//! marked done sits in Done and waits on no one, and one removed leaves the lists, until new commits
//! bring the PR back. The PR lives in a local origin (rebases::Rebases), and the helpers come from
//! follow_ups.rs.

use crate::follow_ups::{changed_pr, listed, on_github, sync};
use crate::rebases::{REPO, RUN_ID};
use serde_json::{Value, json};

fn review(r: &crate::rebases::Rebases) -> Value {
    r.w.status()["reviews"][0].clone()
}

#[test]
fn a_review_marked_done_waits_on_no_one_until_new_commits_bring_a_re_review() {
    let (r, _run, first, second) = changed_pr();
    let group = r.item_of(RUN_ID)["group"].clone();
    assert!(group == "ready" || group == "look", "{group}");

    // By the PR's ref, as by the run ID.
    let pr = format!("{REPO}#12");
    r.w.ok(&["done", &pr]);
    assert_eq!(r.item_of(RUN_ID)["group"], "done");
    assert_eq!(
        (&review(&r)["hold"], &review(&r)["needs_you"]),
        (&json!("done"), &json!(false))
    );
    // Undone, it is back where it was.
    r.w.ok(&["done", RUN_ID, "--undo"]);
    assert_eq!(r.item_of(RUN_ID)["group"], group);
    assert_eq!(review(&r)["needs_you"], true);
    r.w.ok(&["done", RUN_ID]);

    // A GitHub request at the head it was marked done at starts nothing.
    r.poll(&[r.item(12, &first, "main")]);
    let (work, said) = r.select();
    assert_eq!(work, Vec::<Value>::new(), "{said}");
    assert!(said.contains("marked done by you at this head"), "{said}");

    // New commits queue a re-review as for any finished review, and the next round reviews them.
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["rereview_queued"], true, "{synced}");
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work.len(), 1, "{said}");
    assert_eq!(work[0]["head_sha"], json!(second));
}

#[test]
fn a_review_removed_from_done_leaves_the_lists_and_a_queued_one_never_starts_at_that_head() {
    let (r, _run, _first, second) = changed_pr();
    r.w.ok(&["done", RUN_ID]);
    assert_eq!(r.item_of(RUN_ID)["group"], "done");
    // Removing it replaces done: the review is in no section.
    r.w.ok(&["remove", RUN_ID]);
    let status = r.w.status();
    assert!(
        !status["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == RUN_ID),
        "{status}"
    );
    assert_eq!(review(&r)["removed_by_user"], true);
    r.w.ok(&["remove", RUN_ID, "--undo"]);

    // A review that waits to start, with no run at its head yet, is removed at the head it waits at:
    // select drops it there and takes it off the recheck list, and new commits bring the PR back.
    on_github(&r, "OPEN", &second);
    assert_eq!(sync(&r)["prs"][0]["rereview_queued"], true);
    assert_eq!(listed(&r).unwrap()["head_sha"], json!(second));
    r.w.ok(&["remove", &format!("{REPO}#12")]);
    assert_eq!(r.w.intent(REPO, 12)["head"], json!(second));
    // The newest run, at the earlier head, is not removed.
    assert_eq!(review(&r)["removed_by_user"], false);
    r.poll(&[r.item(12, &second, "main")]);
    let (work, said) = r.select();
    assert_eq!(work, Vec::<Value>::new(), "{said}");
    assert!(
        said.contains("taken off the list by you at this head"),
        "{said}"
    );
    assert_eq!(listed(&r), None);
    let third = r.commit("pr-12", &[("b.txt", "more\n")], "more");
    r.poll(&[r.item(12, &third, "main")]);
    let (work, said) = r.select();
    assert_eq!(work.len(), 1, "{said}");
}
