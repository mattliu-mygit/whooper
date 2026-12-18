//! Black-box tests of whooper queue move, the order the user sets for the reviews that wait to start:
//! a running round starts the PR the user moved up in its next free slot, while the running review
//! goes on; whooper status lists the queue in the new order at once; the order never lets a review
//! past the [schedule] hours; and Start now takes its PR off the order. A review that waits for the
//! next round, moved among the running round's queue, joins that round and starts there, unless a
//! pause or the hours hold it back, which the move says. whooper unqueue takes a waiting review off
//! the running round's queue, and whooper remove holds it back at that head in later rounds too.

use std::fs;

use crate::common::*;
use crate::parallel::{counted, fake_prs, gated, lines, started_reviews};
use crate::run_now::{earlier_review, history, outside_hours};
use crate::sync_start::waiting_run;
use serde_json::{Value, json};

/// The status's queued, as (PR, when, start, ahead).
fn queue(status: &Value) -> Vec<(String, String, String, u64)> {
    status["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            (
                format!("{}#{}", q["repo"].as_str().unwrap(), q["pr"]),
                q["when"].as_str().unwrap().to_string(),
                q["start"].as_str().unwrap().to_string(),
                q["ahead"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn entry(pr: i64, when: &str, start: &str, ahead: u64) -> (String, String, String, u64) {
    (name(pr), when.into(), start.into(), ahead)
}

fn name(pr: i64) -> String {
    format!("sample-org/plain-repo#{pr}")
}

fn order(w: &Whooper) -> Value {
    fs::read_to_string(w.state.join("queue-order.json"))
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap_or(Value::Null)
}

#[test]
fn a_running_round_starts_the_pr_moved_to_the_top_in_its_next_free_slot_and_the_running_review_goes_on()
 {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    // One review at a time of PRs 12 to 15, which GitHub requests in that order. Each runs until the
    // gate opens, so PR 12's runs through the moves however slowly a loaded Mac runs them.
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13, 14, 15], 1, &gated(&agents, &gate));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    let moved: Value =
        serde_json::from_str(&w.ok(&["queue", "move", &name(15), "--top", "--json"])).unwrap();
    assert_eq!(
        moved,
        json!({"pr": name(15), "queued": [name(15), name(13), name(14)], "pulled": false})
    );
    // whooper status gives the new order at once, with how many wait ahead of each.
    let status = w.status();
    assert_eq!(
        queue(&status),
        vec![
            entry(15, "this-round", "waits", 0),
            entry(13, "this-round", "waits", 1),
            entry(14, "this-round", "waits", 2),
        ]
    );
    assert_eq!(status["round"]["reviewing"], json!([name(12)]));
    // The review that runs is no review that waits, so it doesn't move.
    let refused = w.run(&["queue", "move", &name(12), "--top"]);
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        format!(
            "whooper queue move: {} has no review waiting to start; whooper status lists those under queued\n",
            name(12)
        )
    );
    // A move before another PR, in words.
    assert_eq!(
        w.ok(&["queue", "move", &name(14), "--before", &name(13)]),
        format!("moved {} ahead of {}\n", name(14), name(13))
    );
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        [name(12), name(15), name(14), name(13)],
        "{text}"
    );
    // PR 12 ran on alone from start to end, one review at a time throughout.
    assert!(
        lines(&agents.join("counts")).iter().all(|c| c == "1"),
        "{text}"
    );
    // Each PR left the order as its review started.
    assert_eq!(order(&w), Value::Null);
}

#[test]
fn the_order_never_lets_a_review_past_the_hours_and_start_now_takes_its_pr_off() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let head = fake_prs(&w, &[12, 13, 14], 2, &counted(&agents, 0.2));
    // No poll lists them; the recheck list holds a review of each.
    fs::write(w.fakes.join("requested"), "").unwrap();
    let id = earlier_review(&w, 12);
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    for pr in [12, 13, 14] {
        fs::write(
            w.state
                .join(format!("rechecks/sample-org-plain-repo-{pr}.json")),
            work_item("sample-org/plain-repo", pr, &head).to_string(),
        )
        .unwrap();
    }
    // PR 13 had three reviews of other heads today; no daily limit holds it, so it waits for the next
    // round like the others.
    let folder = w.state.join("prs/sample-org-plain-repo-13");
    fs::create_dir_all(&folder).unwrap();
    for n in 1..=3 {
        fs::write(
            folder.join(format!("{}.first_review.json", n.to_string().repeat(40))),
            json!({"status": "done", "failures": 0, "started_at": jiff::Timestamp::now().to_string()})
                .to_string(),
        )
        .unwrap();
    }
    let (_run, log) = waiting_run(&w);
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(12, "next-round", "scheduled", 0),
            entry(13, "next-round", "scheduled", 0),
            entry(14, "next-round", "scheduled", 0),
        ]
    );
    w.ok(&["queue", "move", &name(14), "--top"]);
    w.ok(&["queue", "move", &name(13), "--top"]);
    assert_eq!(order(&w), json!({"prs": [name(13), name(14), name(12)]}));
    // No round runs, so a move only orders: it starts nothing.
    assert!(!w.state.join("start-now").exists());
    // All three still wait for the next round within the hours; only their order changed.
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(13, "next-round", "scheduled", 0),
            entry(14, "next-round", "scheduled", 0),
            entry(12, "next-round", "scheduled", 0),
        ]
    );
    assert!(
        !fs::read_to_string(&log).unwrap().contains("--- review"),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    // Start now on PR 12 takes it off the order, so it starts next, as it did before any move.
    w.ok(&["start", &id]);
    assert_eq!(order(&w), json!({"prs": [name(13), name(14)]}));
    wait_for("the round to end", || !history(&w).is_empty());
    assert_eq!(
        started_reviews(&fs::read_to_string(&log).unwrap()),
        [name(12)]
    );
}

/// A review run's lines of sh, as counted's for 0.2 seconds, except that PR 12's runs until <folder>/go
/// exists, so the round runs on while a test moves the reviews that wait.
fn held_review(folder: &std::path::Path) -> String {
    format!(
        "{}\ncase \"$WHOOPER_RUN_ID\" in *-12) while [ ! -e '{}/go' ]; do sleep 0.1; done ;; esac",
        counted(folder, 0.2),
        folder.display()
    )
}

/// A round runs PR 12's review, which runs until <root>/agents/go exists, one review at a time, with
/// PR 13, a GitHub request, waiting in its queue; then a sync queues re-reviews of prs on the recheck
/// list, which wait for the next round. Returns whooper run and its log.
fn round_with_later_reviews(w: &Whooper, prs: &[i64]) -> (Started, std::path::PathBuf) {
    let agents = w.root().join("agents");
    let all: Vec<i64> = [12, 13].iter().chain(prs).copied().collect();
    let head = fake_prs(w, &all, 1, &held_review(&agents));
    // GitHub requests only PRs 12 and 13.
    let requested: String = [12, 13]
        .iter()
        .map(|pr| format!("https://github.com/sample-org/plain-repo/pull/{pr}\n"))
        .collect();
    fs::write(w.fakes.join("requested"), requested).unwrap();
    let log = w.root().join("log");
    let run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    for &pr in prs {
        let mut item = work_item("sample-org/plain-repo", pr, &head);
        item["source"] = json!("reviewed_by_user");
        fs::write(
            w.state
                .join(format!("rechecks/sample-org-plain-repo-{pr}.json")),
            item.to_string(),
        )
        .unwrap();
    }
    (run, log)
}

#[test]
fn a_next_round_review_moved_to_the_top_of_the_running_rounds_queue_joins_the_round_and_starts_next()
 {
    let w = Whooper::new();
    let (_run, log) = round_with_later_reviews(&w, &[14]);
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(13, "this-round", "waits", 0),
            entry(14, "next-round", "scheduled", 0),
        ]
    );
    let moved: Value =
        serde_json::from_str(&w.ok(&["queue", "move", &name(14), "--top", "--json"])).unwrap();
    assert_eq!(
        moved,
        json!({"pr": name(14), "queued": [name(14), name(13)], "pulled": true})
    );
    // The move waited for the round to take PR 14 into its queue, ahead of PR 13.
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(14, "this-round", "waits", 0),
            entry(13, "this-round", "waits", 1),
        ]
    );
    // A review of the running round moved past its last stays in the round.
    assert_eq!(
        w.ok(&["queue", "move", &name(14), "--after", &name(13)]),
        format!("moved {} after {}\n", name(14), name(13))
    );
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(13, "this-round", "waits", 0),
            entry(14, "this-round", "waits", 1),
        ]
    );
    fs::write(w.root().join("agents/go"), "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        [name(12), name(13), name(14)],
        "{text}"
    );
    assert_eq!(history(&w).len(), 1, "{text}");
}

#[test]
fn a_later_review_that_a_pause_or_the_hours_hold_back_stays_out_of_the_running_round() {
    let w = Whooper::new();
    let (_run, log) = round_with_later_reviews(&w, &[14]);
    let before = vec![
        entry(13, "this-round", "waits", 0),
        entry(14, "next-round", "scheduled", 0),
    ];
    assert_eq!(queue(&w.status()), before);
    let refused = |pr: i64| {
        let out = w.run(&["queue", "move", &name(pr), "--before", &name(13)]);
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let why = |pr: i64, why: &str| {
        format!(
            "whooper queue move: {} can't start this round: {why}\n",
            name(pr)
        )
    };
    w.ok(&["pause"]);
    assert_eq!(refused(14), why(14, "Whooper is paused"));
    w.ok(&["resume"]);
    outside_hours(&w);
    let message = refused(14);
    assert!(
        message.starts_with(&format!(
            "whooper queue move: {} can't start this round: outside review days (",
            name(14)
        )),
        "{message}"
    );
    // Each refused move left the queue, the order, and the round as they were.
    assert_eq!(queue(&w.status()), before);
    assert_eq!(order(&w), Value::Null);
    assert!(!w.state.join("start-now").exists());
    fs::write(w.root().join("agents/go"), "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(started_reviews(&text), [name(12), name(13)], "{text}");
}

#[test]
fn unqueue_takes_a_review_off_the_running_rounds_queue_and_remove_also_holds_back_its_head() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13, 14], 1, &gated(&agents, &gate));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    assert_eq!(
        w.ok(&["unqueue", &name(13)]),
        format!(
            "took {}'s review off the queue; the next poll, sync, or request may queue it again\n",
            name(13)
        )
    );
    // whooper status no longer lists it, at once.
    assert_eq!(
        queue(&w.status()),
        vec![entry(14, "this-round", "waits", 0)]
    );
    // A queued review with no run yet is taken off the list at the head it waits at.
    let removed = w.ok(&["remove", &name(14)]);
    assert!(
        removed.starts_with(&format!("removed {} from the list at ", name(14))),
        "{removed}"
    );
    assert_eq!(w.intent("sample-org/plain-repo", 14)["state"], "removed");
    assert_eq!(queue(&w.status()), vec![]);
    // The review that runs, and a PR with nothing queued, have no review to take off.
    for pr in [12, 13] {
        let refused = w.run(&["unqueue", &name(pr)]);
        assert_eq!(
            String::from_utf8_lossy(&refused.stderr),
            format!(
                "whooper-unqueue: {} has no review waiting to start; whooper status lists those under queued\n",
                name(pr)
            )
        );
    }
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    // GitHub still requests PRs 13 and 14 at the same heads: a later round reviews 13, which unqueue
    // held back from the running round only, and leaves 14 alone at the head it was removed at.
    w.ok(&["check"]);
    wait_for("the check's round to end", || history(&w).len() >= 2);
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(started_reviews(&text), [name(12), name(13)], "{text}");
}
