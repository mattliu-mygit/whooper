//! Black-box tests of whooper check, the page's Check now: it asks whooper run for a whole round now,
//! outside the [schedule] hours and while paused too, says each step as the round goes, and returns once
//! the round started the reviews that may start, saying what it started; while a round runs it starts
//! none and follows that one; without whooper run it fails.

use std::fs;

use crate::common::*;
use crate::parallel::{fake_prs, gated, lines, started_reviews};
use crate::run_now::{history, outside_hours};
use serde_json::json;

#[test]
fn check_outside_the_hours_and_paused_runs_a_whole_round_and_says_what_it_started() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    // Two review requests, one review at a time: one starts, one waits for its slot.
    fake_prs(&w, &[12, 13], 1, &gated(&agents, &gate));
    outside_hours(&w);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the next round", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("outside the [schedule] hours")
    });
    w.ok(&["pause"]);
    let out = w.run(&["check"]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let text = fs::read_to_string(&log).unwrap();
    assert!(out.status.success(), "{stderr}{text}");
    assert_eq!(
        stdout, "1 review started, 1 waits for a free slot\n",
        "{text}"
    );
    // It said each step as the round reached it; a step quicker than its look may go unsaid.
    let steps: Vec<&str> = stderr.lines().collect();
    assert_eq!(steps.last(), Some(&"Starting reviews…"), "{stderr}");
    assert!(
        steps.iter().all(|s| [
            "Checking GitHub…",
            "Fetching requests…",
            "Reading Slack…",
            "Starting reviews…"
        ]
        .contains(s)),
        "{stderr}"
    );
    // It returned while the review runs, and the round is whooper run's, a whole one with a poll.
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    assert!(
        text.contains("checking now, as whooper check asked"),
        "{text}"
    );
    assert!(text.contains(" poll\n"), "{text}");
    assert!(!w.state.join("check-now").exists());
    let status = w.status();
    assert_eq!(
        (&status["round"]["running"], &status["round"]["step"]),
        (&json!(true), &json!("reviews")),
        "{status}"
    );
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12", "sample-org/plain-repo#13"],
        "{text}"
    );
    assert_eq!(history(&w)[0]["result"], "done");
}

#[test]
fn check_while_a_round_runs_starts_no_other_and_says_what_that_round_started() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12], 2, &gated(&agents, &gate));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    let said = w.ok(&["check"]);
    assert_eq!(said, "A round was already running: 1 review started\n");
    assert!(!w.state.join("check-now").exists());
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert!(!text.contains("checking now"), "{text}");
    assert_eq!(text.matches(" poll\n").count(), 1, "{text}");
}

#[test]
fn check_without_whooper_run_fails_and_asks_for_nothing() {
    let w = Whooper::new();
    let out = w.run(&["check"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("whooper run is not running"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!w.state.join("check-now").exists());
}
