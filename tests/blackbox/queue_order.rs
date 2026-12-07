//! Black-box tests of whooper queue move, the order the user sets for the reviews that wait to start:
//! a running round starts the PR the user moved up in its next free slot, while the running review
//! goes on; whooper status lists the queue in the new order at once; the order never lets a review
//! past the daily limit or the [schedule] hours; and Start now takes its PR off the order.

use std::fs;

use crate::common::*;
use crate::parallel::{counted, fake_prs, lines, started_reviews};
use crate::run_now::{earlier_review, history};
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
    // One review at a time, each 2.5 seconds, of PRs 12 to 15, which GitHub requests in that order.
    fake_prs(&w, &[12, 13, 14, 15], 1, &counted(&agents, 2.5));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    let moved: Value =
        serde_json::from_str(&w.ok(&["queue", "move", &name(15), "--top", "--json"])).unwrap();
    assert_eq!(
        moved,
        json!({"pr": name(15), "queued": [name(15), name(13), name(14)]})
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
fn the_order_never_lets_a_review_past_the_daily_limit_or_the_hours_and_start_now_takes_its_pr_off()
{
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
    // PR 13 had three reviews of other heads today, so it waits for tomorrow.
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
            entry(14, "next-round", "scheduled", 0),
            entry(13, "tomorrow", "held", 0),
        ]
    );
    w.ok(&["queue", "move", &name(14), "--top"]);
    w.ok(&["queue", "move", &name(13), "--top"]);
    assert_eq!(order(&w), json!({"prs": [name(13), name(14), name(12)]}));
    // PR 13 stays held for tomorrow, and both others still wait for the next round within the hours;
    // only their order changed.
    assert_eq!(
        queue(&w.status()),
        vec![
            entry(14, "next-round", "scheduled", 0),
            entry(12, "next-round", "scheduled", 0),
            entry(13, "tomorrow", "held", 0),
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
