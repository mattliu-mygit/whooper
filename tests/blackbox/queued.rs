//! Black-box tests of the reviews that start soon, which whooper status and whooper reviews list in
//! queued: those the running round's queue holds, in its order, each with how many wait ahead of it,
//! then the recheck list's items a later round reviews, with the next round's time, also for a PR whose
//! newest review the user removed; a row's next_review says the same.

use std::fs;

use crate::common::*;
use crate::follow_ups::posted;
use crate::parallel::{counted, fake_prs, lines};
use crate::sync_start::{queued_rereview, waiting_run};
use serde_json::{Value, json};

/// The status's queued, as (PR, kind, start, ahead, words, can_start).
fn queue(status: &Value) -> Vec<(String, String, String, u64, String, bool)> {
    status["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            (
                format!("{}#{}", q["repo"].as_str().unwrap(), q["pr"]),
                q["kind"].as_str().unwrap().to_string(),
                q["start"].as_str().unwrap().to_string(),
                q["ahead"].as_u64().unwrap(),
                q["words"].as_str().unwrap().to_string(),
                q["can_start"] == true,
            )
        })
        .collect()
}

fn entry(
    pr: i64,
    kind: &str,
    start: &str,
    ahead: u64,
    words: &str,
    can_start: bool,
) -> (String, String, String, u64, String, bool) {
    (
        format!("sample-org/plain-repo#{pr}"),
        kind.into(),
        start.into(),
        ahead,
        words.into(),
        can_start,
    )
}

#[test]
fn the_reviews_a_running_round_has_yet_to_start_are_listed_in_its_order_with_how_many_wait_ahead() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    // One review at a time, each 5 seconds, of PRs 12 to 15, which GitHub requests in that order.
    fake_prs(&w, &[12, 13, 14, 15], 1, &counted(&agents, 5.0));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    let status = w.status();
    assert_eq!(
        queue(&status),
        vec![
            entry(
                13,
                "first review",
                "waits",
                0,
                "first review · starts next",
                false
            ),
            entry(
                14,
                "first review",
                "waits",
                1,
                "first review · 1 ahead",
                false
            ),
            entry(
                15,
                "first review",
                "waits",
                2,
                "first review · 2 ahead",
                false
            ),
        ],
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(
        status["round"]["reviewing"],
        json!(["sample-org/plain-repo#12"])
    );
    let first = &status["queued"][0];
    assert_eq!(
        first["url"],
        "https://github.com/sample-org/plain-repo/pull/13"
    );
    assert_eq!(first["run_id"], Value::Null);
    // whooper reviews, which the page's lists read, gives the same.
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    assert_eq!(listed["queued"], status["queued"]);
}

#[test]
fn a_queued_re_review_is_listed_with_the_next_rounds_time_and_its_row_says_the_same() {
    let w = Whooper::new();
    let (id, head) = queued_rereview(&w);
    let (_run, _log) = waiting_run(&w);
    let status = w.status();
    let next = status["next_round"].as_str().unwrap().to_string();
    let queued = &status["queued"].as_array().unwrap()[..];
    assert_eq!(queued.len(), 1, "{status}");
    let q = &queued[0];
    assert_eq!(
        (
            &q["kind"],
            &q["start"],
            &q["starts_at"],
            &q["run_id"],
            &q["head_sha"],
            &q["can_start"]
        ),
        (
            &json!("re-review"),
            &json!("scheduled"),
            &json!(next),
            &json!(id),
            &json!(head),
            &json!(true)
        )
    );
    let words = q["words"].as_str().unwrap();
    assert!(words.starts_with("re-review · starts at "), "{words}");
    let review = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == json!(id))
        .unwrap();
    let row = &review["next_review"];
    assert_eq!(
        (&row["start"], &row["starts_at"]),
        (&q["start"], &q["starts_at"])
    );
    assert_eq!(
        row["words"].as_str().unwrap(),
        words.replace("re-review · ", "re-review queued · ")
    );

    // A pause holds it, which both say.
    w.ok(&["pause"]);
    let status = w.status();
    assert_eq!(
        queue(&status),
        vec![entry(
            12,
            "re-review",
            "paused",
            0,
            "re-review · Whooper is paused",
            true
        )]
    );
}

#[test]
fn a_follow_up_of_a_posted_review_the_user_removed_is_listed() {
    let w = Whooper::new();
    let (id, head) = queued_rereview(&w);
    // The user posted the earlier review as a comment, then removed it, so it is in Past reviews and
    // has no row; the author's new commits queued a follow-up.
    let run = w.state.join("runs").join(&id);
    posted(&run, &"a".repeat(40), "COMMENT");
    w.ok(&["remove", &id]);
    let mut item = work_item("sample-org/plain-repo", 12, &head);
    item["kind"] = json!("follow_up");
    item["source"] = json!("follow_up");
    item["follow_up"] =
        json!({"run_id": id, "head_sha": "a".repeat(40), "since_head": "a".repeat(40)});
    fs::write(
        w.state.join("rechecks/sample-org-plain-repo-12.json"),
        item.to_string(),
    )
    .unwrap();
    let (_run, _log) = waiting_run(&w);
    let status = w.status();
    assert!(
        !status["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == json!(id)),
        "{status}"
    );
    let q = &status["queued"][0];
    assert_eq!(
        (&q["kind"], &q["start"], &q["run_id"], &q["can_start"]),
        (
            &json!("follow-up"),
            &json!("scheduled"),
            &json!(id),
            &json!(true)
        ),
        "{status}"
    );
    assert!(
        q["words"]
            .as_str()
            .unwrap()
            .starts_with("follow-up · starts at "),
        "{q}"
    );

    // Removed without posting, the review still lets the follow-up through, as select does: removing
    // holds back only the head it was removed at, and the follow-up is at the new commits' head.
    fs::remove_file(run.join("submit.json")).unwrap();
    assert_eq!(w.status()["queued"].as_array().unwrap().len(), 1);
}
