//! Black-box tests of whooper check, the page's Check now: it asks whooper run for a whole round now,
//! outside the [schedule] hours and while paused too, says each step as the round goes, and returns once
//! the round started the reviews that may start, saying what it started; while a round runs its
//! reviews, that round checks beside them and adds only new reviews to its own queue; without whooper
//! run it fails.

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

/// Has gh list prs, of those fake_prs made, as the review requests waiting now.
fn requested(w: &Whooper, prs: &[i64]) {
    let urls: String = prs
        .iter()
        .map(|n| format!("https://github.com/sample-org/plain-repo/pull/{n}\n"))
        .collect();
    fs::write(w.fakes.join("requested"), urls).unwrap();
}

#[test]
fn check_while_a_round_runs_its_reviews_checks_beside_them_and_starts_the_new_review_in_that_round()
{
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    // Two reviews at a time; the round finds only PR 12, and PR 13's request comes after.
    fake_prs(&w, &[12, 13], 2, &gated(&agents, &gate));
    requested(&w, &[12]);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    requested(&w, &[12, 13]);
    let out = w.run(&["check"]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let text = fs::read_to_string(&log).unwrap();
    assert!(out.status.success(), "{stderr}{text}");
    assert_eq!(
        stdout, "Checked while a round runs: 1 review started\n",
        "{text}"
    );
    // It said the check's steps as the round reached them; a step quicker than its look may go unsaid.
    assert!(
        stderr.lines().all(|s| [
            "Checking GitHub…",
            "Fetching requests…",
            "Reading Slack…",
            "Starting reviews…"
        ]
        .contains(&s)),
        "{stderr}"
    );
    // PR 13's review runs beside PR 12's, in the same round, which polled once more.
    wait_for("PR 13's review to run", || {
        lines(&agents.join("order")).len() == 2
    });
    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("checking now beside the round's reviews"),
        "{text}"
    );
    assert_eq!(text.matches(" poll\n").count(), 2, "{text}");
    assert!(!w.state.join("check-now").exists());
    let status = w.status();
    assert_eq!(
        (&status["round"]["step"], &status["round"]["reviewing"]),
        (
            &json!("reviews"),
            &json!(["sample-org/plain-repo#12", "sample-org/plain-repo#13"])
        ),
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
    assert_eq!(history(&w).len(), 1, "{text}");
    assert_eq!(history(&w)[0]["result"], "done");
}

#[test]
fn check_beside_a_full_round_queues_only_the_new_review_for_a_free_slot() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    // One review at a time: PR 12's runs and PR 13's waits; PR 14's request comes after.
    fake_prs(&w, &[12, 13, 14], 1, &gated(&agents, &gate));
    requested(&w, &[12, 13]);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    requested(&w, &[12, 13, 14]);
    let said = w.ok(&["check"]);
    // The check found 12 running and 13 queued, so only 14 joined the queue, behind 13.
    assert_eq!(
        said,
        "Checked while a round runs: 1 waits for a free slot\n"
    );
    assert_eq!(
        w.status()["round"]["reviewing"],
        json!(["sample-org/plain-repo#12"])
    );
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec![
            "sample-org/plain-repo#12",
            "sample-org/plain-repo#13",
            "sample-org/plain-repo#14"
        ],
        "{text}"
    );
    assert_eq!(history(&w).len(), 1, "{text}");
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

#[test]
fn check_with_a_command_or_done_names_the_sandbox_command_and_asks_for_nothing() {
    let w = Whooper::new();
    let refused = |args: &[&str], says: &str| {
        let out = w.run(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(says), "{args:?}: {stderr}");
    };
    refused(
        &["check", "--", "cargo", "test"],
        "whooper sandbox run -- <command>",
    );
    refused(
        &["check", "--fresh", "--pr", "12", "--", "make"],
        "whooper sandbox run -- <command>",
    );
    refused(&["check", "--done"], "whooper sandbox delete");
    // whooper sandbox takes run or delete.
    refused(&["sandbox"], "usage: whooper sandbox run");
    refused(&["sandbox", "run"], "usage: whooper sandbox run");
    assert!(!w.state.join("check-now").exists());
}

#[test]
fn a_round_whose_reviews_run_past_the_interval_polls_beside_them_and_starts_the_new_review() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    // Two reviews at a time; the round finds only PR 12, and PR 13's request comes after.
    fake_prs(&w, &[12, 13], 2, &gated(&agents, &gate));
    requested(&w, &[12]);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    requested(&w, &[12, 13]);
    // [schedule] interval_minutes passes, by whooper run's clock for the next poll, while PR 12's
    // review runs: whooper run asks the round to check beside it, with no whooper check.
    let next = w.state.join("next-check");
    assert!(next.exists());
    fs::write(
        &next,
        format!("{}\n", jiff::Timestamp::now().as_second() - 1),
    )
    .unwrap();
    wait_for("PR 13's review to run", || {
        lines(&agents.join("order")).len() == 2
    });
    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains(
            "checking now beside the round's reviews, as [schedule] interval_minutes passed since the last poll started"
        ),
        "{text}"
    );
    assert_eq!(text.matches(" poll\n").count(), 2, "{text}");
    assert!(!w.state.join("check-now").exists());
    // The next poll is an interval after this one.
    let at: i64 = fs::read_to_string(&next).unwrap().trim().parse().unwrap();
    assert!(at > jiff::Timestamp::now().as_second() + 14 * 60, "{at}");
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12", "sample-org/plain-repo#13"],
        "{text}"
    );
    assert_eq!(history(&w).len(), 1, "{text}");
}

#[test]
fn a_paused_round_whose_reviews_run_past_the_interval_does_not_poll_beside_them() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13], 2, &gated(&agents, &gate));
    requested(&w, &[12]);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    requested(&w, &[12, 13]);
    w.ok(&["pause"]);
    let next = w.state.join("next-check");
    fs::write(
        &next,
        format!("{}\n", jiff::Timestamp::now().as_second() - 1),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(5));
    assert!(!w.state.join("check-now").exists());
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(text.matches(" poll\n").count(), 1, "{text}");
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12"],
        "{text}"
    );
}

#[test]
fn whooper_run_starts_the_next_rounds_poll_an_interval_after_the_last_poll_started_not_ended() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12], 1, &gated(&agents, &gate));
    requested(&w, &[12]);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    std::thread::sleep(std::time::Duration::from_secs(5));
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let round = &history(&w)[0];
    let (started, ended) = (
        round["started_at"].as_i64().unwrap(),
        round["ended_at"].as_i64().unwrap(),
    );
    assert!(ended - started >= 5, "{round}");
    wait_for("whooper run to set the next round", || {
        w.state.join("next-round").exists()
    });
    let next: i64 = fs::read_to_string(w.state.join("next-round"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // [schedule] interval_minutes is 15, from the round's start, give or take whooper run's start of it.
    assert!((next - (started + 15 * 60)).abs() <= 3, "{next} {round}");
}
