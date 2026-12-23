//! Black-box tests of the reviews the user queues starting now: whooper rerun asks whooper run to start
//! them at once, outside the [schedule] hours too, in a round of their own while no round runs, and in a
//! free slot of the round that runs, ahead of the reviews that wait there; a pause holds them until
//! whooper resume, and a restart in place keeps that.

use std::fs;
use std::time::Duration;

use crate::common::*;
use crate::parallel::{counted, fake_prs, gated, lines, started_reviews};
use serde_json::{Value, json};

/// Sets [schedule] days to every day but today and tomorrow, so whooper run starts no scheduled
/// round, whatever the time of day: a test that runs past midnight is still a day from the next one.
pub(crate) fn outside_hours(w: &Whooper) {
    let today = jiff::Zoned::now().weekday().to_monday_one_offset() as usize - 1;
    let days: Vec<String> = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != today && *i != (today + 1) % 7)
        .map(|(_, d)| format!("\"{d}\""))
        .collect();
    w.set_config(
        r#"days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]"#,
        &format!("days = [{}]", days.join(", ")),
    );
}

/// A finished review of sample-org/plain-repo's PR pr from an hour ago, at an older head, to rerun;
/// returns its run ID.
pub(crate) fn earlier_review(w: &Whooper, pr: i64) -> String {
    let ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
    let id = format!("{}-{pr}", ago.strftime("%Y%m%dT%H%M%SZ"));
    w.finished_run(
        &id,
        "sample-org/plain-repo",
        pr,
        findings(vec![], "approve_once_ci_passes"),
    );
    id
}

/// The detail line of the row of run id in whooper status.
pub(crate) fn detail(w: &Whooper, id: &str) -> String {
    let status = w.status();
    status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(id))
        .map(|i| i["detail"].as_str().unwrap().to_string())
        .unwrap_or_else(|| panic!("no row for {id}: {status}"))
}

pub(crate) fn history(w: &Whooper) -> Vec<Value> {
    lines(&w.state.join("rounds.jsonl"))
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_rerun_outside_the_hours_starts_its_review_at_once_in_a_round_of_the_users_reviews_alone() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    // PR 13 is a GitHub review request that a scheduled round would review.
    let head = fake_prs(&w, &[12, 13], 2, &counted(&agents, 0.2));
    outside_hours(&w);
    let id = earlier_review(&w, 12);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the next round", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("outside the [schedule] hours")
    });
    let said = w.ok(&["rerun", &id]);
    // whooper rerun waits 3 s for the review to start, which a loaded Mac can stretch past; outside
    // the hours, only the rerun starts the round below.
    let what = format!(
        "another review of sample-org/plain-repo#12 at {}",
        &head[..12]
    );
    assert!(
        said == format!("started {what}\n")
            || said == format!("queued {what}; it starts as a slot frees\n"),
        "{said}{}",
        fs::read_to_string(&log).unwrap()
    );
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    // The round reviewed PR 12 alone: no poll, so not PR 13, and it left last-round.json to the
    // scheduled rounds.
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12"],
        "{text}"
    );
    assert!(!text.contains(" poll\n"), "{text}");
    assert!(!w.state.join("poll").exists());
    assert!(!w.state.join("last-round.json").exists());
    let round = &history(&w)[0];
    assert_eq!(
        (&round["result"], &round["selected"], &round["reason"]),
        (&json!("done"), &json!(1), &json!("reviews you queued")),
        "{text}"
    );
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    assert_eq!(read_json(&record)["status"], "done");
    assert!(!w.state.join("run-now").exists());
}

#[test]
fn a_rerun_during_a_round_starts_in_its_free_slot_at_once() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13], 2, &gated(&agents, &gate));
    // The round's poll lists PR 13 alone.
    fs::write(
        w.fakes.join("requested"),
        "https://github.com/sample-org/plain-repo/pull/13\n",
    )
    .unwrap();
    let id = earlier_review(&w, 12);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("PR 13's review to run", || {
        lines(&agents.join("order")).len() == 1
    });
    let said = w.ok(&["rerun", &id]);
    // whooper rerun waits 3 s for the round to take it, which a loaded Mac can stretch past.
    assert!(
        said.starts_with("started another review of sample-org/plain-repo#12 at ")
            || said.ends_with("; it starts as a slot frees\n"),
        "{said}{}",
        fs::read_to_string(&log).unwrap()
    );
    // PR 12's review runs beside PR 13's.
    wait_for("PR 12's review to run", || {
        lines(&agents.join("order")).len() == 2
    });
    assert_eq!(fs::read_dir(agents.join("running")).unwrap().count(), 2);
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#13", "sample-org/plain-repo#12"],
        "{text}"
    );
    fs::write(&gate, "").unwrap();
}

#[test]
fn a_rerun_of_a_review_that_still_cleans_up_waits_for_its_cleanup_then_runs() {
    let w = Whooper::new();
    fake_prs(&w, &[12], 2, "true");
    let (tearing, gate) = (w.root().join("tearing"), w.root().join("gate"));
    // The first review's teardown runs until the test opens the gate.
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nteardown = \"teardown.sh\"\n",
    );
    let first = w.root().join("first-teardown");
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        &format!(
            "if mkdir '{}' 2>/dev/null; then touch '{}'; for i in $(seq 1200); do [ -e '{}' ] && exit 0; sleep 0.05; done; fi",
            first.display(),
            tearing.display(),
            gate.display()
        ),
    );
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("the first review's teardown", || tearing.exists());
    let runs = || -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(w.state.join("runs"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    };
    let id = runs()[0].clone();
    // It wrote its findings, so it no longer runs and Rerun starts another review of the PR, which
    // waits for the cleanup that still holds the PR's lock instead of failing to take it.
    w.ok(&["rerun", &id]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(runs().len(), 1, "{}", fs::read_to_string(&log).unwrap());
    fs::write(&gate, "").unwrap();
    wait_for("the second review", || {
        runs().len() == 2
            && w.state
                .join("runs")
                .join(&runs()[1])
                .join("findings.json")
                .exists()
    });
    let second = runs()[1].clone();
    wait_for("the second review to end", || {
        let shown: Value = serde_json::from_str(&w.ok(&["show", &second])).unwrap();
        shown["outcome"] != "running"
    });
    let shown: Value = serde_json::from_str(&w.ok(&["show", &second])).unwrap();
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(shown["outcome"], "reviewed", "{text}");
    assert!(!text.contains("already reviewing"), "{text}");
    assert!(
        !text.contains("review of sample-org/plain-repo#12 failed"),
        "{text}"
    );
}

#[test]
fn stop_ends_a_teardown_that_hangs_after_the_review_wrote_its_findings() {
    let w = Whooper::new();
    fake_prs(&w, &[12], 1, "true");
    let tearing = w.root().join("tearing");
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nteardown = \"teardown.sh\"\n",
    );
    // A teardown that hangs, as a docker compose down that never returns.
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        &format!("touch '{}'; exec sleep 120", tearing.display()),
    );
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("the teardown", || tearing.exists());
    let id = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    let started = std::time::Instant::now();
    let out = w.ok(&["stop", &id]);
    assert!(out.contains("stopped the teardown"), "{out}");
    assert!(started.elapsed() < Duration::from_secs(60), "{out}");
    let lock = w.state.join("locks/sample-org-plain-repo-12");
    wait_for("the cleanup to end", || !lock.exists());
    // The review itself had ended: it stays reviewed, not stopped.
    let shown: Value = serde_json::from_str(&w.ok(&["show", &id])).unwrap();
    assert_eq!(shown["outcome"], "reviewed", "{shown}");
}

#[test]
fn a_rerun_while_every_slot_is_busy_starts_next_ahead_of_the_reviews_that_wait() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    // The reviews run until the test opens the gate, so both slots stay busy while it queues the rerun.
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13, 14, 15], 2, &gated(&agents, &gate));
    fs::write(
        w.fakes.join("requested"),
        (13..=15)
            .map(|n| format!("https://github.com/sample-org/plain-repo/pull/{n}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let id = earlier_review(&w, 12);
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("two reviews to run", || {
        lines(&agents.join("order")).len() == 2
    });
    let said = w.ok(&["rerun", &id]);
    assert!(
        said.starts_with("queued another review of sample-org/plain-repo#12 at ")
            && said.ends_with("; it starts when a review finishes\n"),
        "{said}"
    );
    assert_eq!(
        detail(&w, &id),
        "plain-repo#12 · Rerun queued · starts next"
    );
    fs::write(&gate, "").unwrap();
    wait_for("every review to start", || {
        lines(&agents.join("order")).len() == 4
    });
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec![
            "sample-org/plain-repo#13",
            "sample-org/plain-repo#14",
            "sample-org/plain-repo#12",
            "sample-org/plain-repo#15"
        ],
        "{text}"
    );
    // Never more than 2 at once.
    assert!(
        lines(&agents.join("counts"))
            .iter()
            .all(|c| c.parse::<usize>().unwrap() <= 2)
    );
}

#[test]
fn a_pause_holds_a_rerun_through_a_restart_in_place_until_resume_starts_it() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let head = fake_prs(&w, &[12], 2, &counted(&agents, 0.2));
    outside_hours(&w);
    let id = earlier_review(&w, 12);
    let log = w.root().join("log");
    let run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the next round", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("outside the [schedule] hours")
    });
    w.ok(&["pause"]);
    let said = w.ok(&["rerun", &id]);
    assert_eq!(
        said,
        format!(
            "queued another review of sample-org/plain-repo#12 at {}; Whooper is paused, and whooper resume starts it\n",
            &head[..12]
        )
    );
    assert_eq!(
        detail(&w, &id),
        "plain-repo#12 · Rerun queued · Whooper is paused"
    );
    let said = w.ok(&["restart"]);
    assert!(said.contains("restarted"), "{said}");
    wait_for("the new run to wait", || {
        fs::read_to_string(&log)
            .unwrap()
            .matches("outside the [schedule] hours")
            .count()
            >= 2
    });
    std::thread::sleep(Duration::from_millis(600));
    assert!(
        !agents.join("order").exists(),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert!(w.state.join("paused").exists());
    w.ok(&["resume"]);
    // whooper run starts the round; outside the hours nothing else would start it.
    wait_for("whooper run to start the reviews you queued", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("starting the reviews you queued")
    });
    wait_for("the rerun's review to start", || {
        agents.join("order").exists()
    });
    wait_for("the round to end", || !history(&w).is_empty());
    assert_eq!(pid_of_run(&w), run.0.id() as i32);
}

fn pid_of_run(w: &Whooper) -> i32 {
    fs::read_to_string(w.state.join("run.lock/pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}
