//! Black-box tests of the queued reviews a sync the user runs starts: whooper sync, as the page's Sync
//! runs it, starts the recheck list's items a round would start, such as a re-review new commits
//! queued, at once and outside the [schedule] hours too, keeping the list's holds and a pause, while
//! whooper run's own syncs leave them to a round within the hours. whooper start starts one PR's, and
//! Poll now's round reviews them as any round does. Status rows say when a queued re-review starts.

use std::fs;
use std::time::Duration;

use crate::common::*;
use crate::parallel::{counted, fake_prs, fake_review_agent, gated, lines, started_reviews};
use crate::run_now::{detail, earlier_review, history, outside_hours};
use serde_json::{Value, json};

const LIST: &str = "rechecks/sample-org-plain-repo-12.json";
const MARK: &str = "start-now/sample-org-plain-repo-12.json";

/// PR 12 of fake_prs, reviewed an hour ago at an older head (earlier_review), with a re-review of the
/// PR's head on the recheck list, as a sync queues it once new commits change the code, and a sync's
/// read of GitHub that finds the PR open at the reviewed head, so that sync queues nothing itself, and
/// the round's look that finds it at the queued head.
/// Reviews take 0.2 seconds, and each adds its run ID to <root>/agents/order. Returns the run ID and
/// the PR's head.
pub(crate) fn queued_rereview(w: &Whooper) -> (String, String) {
    let agents = w.root().join("agents");
    let head = fake_prs(w, &[12], 2, &counted(&agents, 0.2));
    // No poll lists PR 12, so only the recheck list brings it in.
    fs::write(w.fakes.join("requested"), "").unwrap();
    let id = earlier_review(w, 12);
    let mut item = work_item("sample-org/plain-repo", 12, &head);
    item["reason"] = json!("New commits changed the code since this PR's last review.");
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    fs::write(w.state.join(LIST), item.to_string()).unwrap();
    let reply = json!({"data": {"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1},
        "p0": {"pullRequest": {"state": "OPEN", "headRefOid": "a".repeat(40), "baseRefName": "main", "headRefName": "pr-12",
               "isCrossRepository": false, "commits": {"nodes": [{"commit": {"oid": "a".repeat(40)}}]}}}}});
    fs::write(w.fakes.join("graphql.json"), reply.to_string()).unwrap();
    // The round's look right before the review starts finds the PR at the queued head.
    let look = json!({"data": {"p0": {"defaultBranchRef": {"name": "main"},
        "pullRequest": {"state": "OPEN", "headRefOid": head, "baseRefName": "main", "headRefName": "pr-12",
            "isCrossRepository": false, "commits": {"nodes": []}}}}});
    fs::write(w.fakes.join("look.json"), look.to_string()).unwrap();
    (id, head)
}

/// Starts whooper run outside the [schedule] hours with its own syncs off, and waits until it waits
/// for the next round; returns it and its log.
pub(crate) fn waiting_run(w: &Whooper) -> (Started, std::path::PathBuf) {
    outside_hours(w);
    w.set_config(
        "[schedule]\n",
        "[sync]\ninterval_minutes = 0\n\n[schedule]\n",
    );
    let log = w.root().join("log");
    let run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the next round", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("outside the [schedule] hours")
    });
    (run, log)
}

fn sync(w: &Whooper) -> Value {
    serde_json::from_str(&w.ok(&["sync"])).unwrap()
}

/// What a sync says of the one re-review it asked whooper run to start, by start_now's word for it:
/// "started" once the round started it, or "pending" when the round had not started it within the 3
/// seconds start_now waits, as a loaded Mac can take longer. Any other word fails the test.
pub(crate) fn start_words(start: &Value) -> &'static str {
    match start.as_str() {
        Some("started") => "started 1 re-review",
        Some("pending") => "1 re-review start soon",
        _ => panic!("the review neither started nor starts soon: {start}"),
    }
}

/// Checks what whooper start said of PR 12's re-review at head: that it started it, or, when the round
/// had not started it within the 3 seconds start_now waits, that it starts soon. log is whooper run's.
pub(crate) fn started_or_soon(said: &str, head: &str, log: &std::path::Path) {
    let what = format!(
        "the re-review of sample-org/plain-repo#12 at {}",
        &head[..12]
    );
    assert!(
        said == format!("started {what}\n")
            || said == format!("queued {what}; it starts as a slot frees\n"),
        "{said}{}",
        fs::read_to_string(log).unwrap()
    );
}

/// The status item of run id.
fn item(w: &Whooper, id: &str) -> Value {
    w.status()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(id))
        .cloned()
        .unwrap()
}

#[test]
fn a_sync_the_user_runs_starts_a_queued_re_review_at_once_outside_the_hours() {
    let w = Whooper::new();
    let (id, head) = queued_rereview(&w);
    let (_run, log) = waiting_run(&w);
    let row = item(&w, &id);
    let words = row["detail"].as_str().unwrap();
    assert!(
        words.starts_with("plain-repo#12 · no findings · re-review queued · starts at "),
        "{words}"
    );
    assert!(
        row["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("start-now")),
        "{row}"
    );

    // The review runs until the gate opens, so the sync can only come back before it ends.
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_review_agent(&w, &gated(&agents, &gate));
    let synced = sync(&w);
    let start = synced["start"]["reviews"][0]["start"].clone();
    assert_eq!(
        synced["start"],
        json!({"reviews": [{"repo": "sample-org/plain-repo", "pr": 12, "kind": "first_review",
                            "head_sha": head, "start": start}],
               "words": start_words(&start)}),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert!(history(&w).is_empty());
    wait_for("the re-review to start", || agents.join("order").exists());
    fs::write(&gate, "").unwrap();
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12"],
        "{text}"
    );
    assert!(!text.contains(" poll\n"), "{text}");
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    assert_eq!(read_json(&record)["status"], "done");
    // The review's start ended the ask, and the old review says nothing is queued.
    let old = w.status()["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == json!(id))
        .cloned()
        .unwrap();
    assert_eq!(old["next_review"], Value::Null);
}

#[test]
fn whooper_runs_own_sync_and_the_check_as_a_review_opens_start_nothing() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, _) = queued_rereview(&w);
    outside_hours(&w);
    // [sync] interval_minutes is 5 by default, so whooper run syncs as it starts.
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run's sync", || {
        fs::read_to_string(&log).unwrap().contains(" sync: ")
    });
    let checked: Value = serde_json::from_str(&w.ok(&["sync", "--run", &id])).unwrap();
    assert_eq!(checked["checked"], true, "{checked}");
    std::thread::sleep(Duration::from_millis(1000));
    let text = fs::read_to_string(&log).unwrap();
    assert!(!agents.join("order").exists(), "{text}");
    assert!(w.state.join(LIST).exists());
    assert!(!w.state.join(MARK).exists());
    assert!(!w.state.join("run-now").exists());
    assert!(
        detail(&w, &id).contains("re-review queued · starts at "),
        "{}",
        detail(&w, &id)
    );
}

#[test]
fn a_pause_holds_the_reviews_a_sync_starts_until_resume() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, _) = queued_rereview(&w);
    let (_run, log) = waiting_run(&w);
    w.ok(&["pause"]);
    assert_eq!(
        detail(&w, &id),
        "plain-repo#12 · no findings · re-review queued · Whooper is paused"
    );
    let synced = sync(&w);
    assert_eq!(
        synced["start"]["words"],
        "1 re-review queued (Whooper is paused)"
    );
    std::thread::sleep(Duration::from_millis(600));
    assert!(
        !agents.join("order").exists(),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    // Start now has nothing more to ask.
    assert!(
        !item(&w, &id)["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("start-now"))
    );
    w.ok(&["resume"]);
    // whooper run starts the round; outside the hours nothing else would start it.
    wait_for("whooper run to start the reviews you queued", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("starting the reviews you queued")
    });
    wait_for("the re-review to start", || agents.join("order").exists());
    wait_for("the round to end", || !history(&w).is_empty());
}

#[test]
fn a_sync_starts_no_queued_review_that_a_park_holds() {
    // The user parked the PR: select holds every item of it.
    let w = Whooper::new();
    let (id, _) = queued_rereview(&w);
    let (_run, _log) = waiting_run(&w);
    w.ok(&["park", &id]);
    let synced = sync(&w);
    assert_eq!(synced["start"], json!({"reviews": [], "words": null}));
    assert!(!w.state.join(MARK).exists());
    assert!(!detail(&w, &id).contains("queued"), "{}", detail(&w, &id));
}

#[test]
fn no_daily_limit_holds_a_queued_review_however_many_reviews_its_pr_had_today() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, head) = queued_rereview(&w);
    let (_run, log) = waiting_run(&w);
    let folder = w.state.join("prs/sample-org-plain-repo-12");
    fs::create_dir_all(&folder).unwrap();
    for n in 1..=5 {
        fs::write(
            folder.join(format!("{}.first_review.json", n.to_string().repeat(40))),
            json!({"status": "done", "failures": 0, "started_at": fsx_now()}).to_string(),
        )
        .unwrap();
    }
    let row = item(&w, &id);
    let words = row["detail"].as_str().unwrap();
    assert!(
        words.starts_with("plain-repo#12 · no findings · re-review queued · starts at "),
        "{words}"
    );
    assert!(
        row["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("start-now")),
        "{row}"
    );
    started_or_soon(&w.ok(&["start", &id]), &head, &log);
    wait_for("the round to end", || !history(&w).is_empty());
    assert_eq!(lines(&agents.join("order")).len(), 1);
}

/// The time now as records write it.
fn fsx_now() -> String {
    jiff::Timestamp::now().to_string()
}

#[test]
fn start_now_starts_one_prs_queued_re_review_at_once_outside_the_hours() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, head) = queued_rereview(&w);
    let (_run, log) = waiting_run(&w);
    started_or_soon(&w.ok(&["start", &id]), &head, &log);
    wait_for("the round to end", || !history(&w).is_empty());
    assert_eq!(lines(&agents.join("order")).len(), 1);
    // A PR with nothing listed has nothing to start.
    let other = earlier_review(&w, 13);
    let refused = w.run(&["start", &other]);
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        format!("whooper-start: no review of {other}'s PR waits to start\n")
    );
}

#[test]
fn poll_now_reviews_a_queued_re_review_outside_the_hours() {
    let w = Whooper::new();
    let (_, head) = queued_rereview(&w);
    outside_hours(&w);
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    assert_eq!(ends(&mut round.0, 300), Some(0));
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        vec!["sample-org/plain-repo#12"],
        "{text}"
    );
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    assert_eq!(read_json(&record)["status"], "done");
}

#[test]
fn whooper_runs_own_sync_within_the_hours_starts_the_re_review_a_sync_queued_without_a_poll() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (_, head) = queued_rereview(&w);
    // whooper run waits outside the hours, its first sync at once, which starts nothing.
    outside_hours(&w);
    w.set_config(
        "[schedule]\n",
        "[sync]\ninterval_minutes = 1\nsettle_minutes = 0\n\n[schedule]\n",
    );
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run's first sync", || {
        fs::read_to_string(&log).unwrap().contains(" sync: ")
    });
    assert!(!agents.join("order").exists());
    // A sync queued the re-review, and the hours come.
    let mut item = read_json(&w.state.join(LIST));
    item["queued_by"] = json!("sync");
    fs::write(w.state.join(LIST), item.to_string()).unwrap();
    w.set_config(
        r#"days = ["#,
        r#"days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun", "#,
    );
    // A minute later, by the last sync's clock, the next sync starts the re-review in a round of the
    // reviews that wait to start, before any poll.
    let path = w.state.join("sync/last.json");
    let mut saved = read_json(&path);
    let started: jiff::Timestamp = saved["started_at"].as_str().unwrap().parse().unwrap();
    saved["started_at"] = json!((started - jiff::SignedDuration::from_secs(61)).to_string());
    fs::write(&path, saved.to_string()).unwrap();
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    wait_for("the re-review to end", || {
        record.exists() && read_json(&record)["status"] == "done"
    });
    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("; started 1 re-review") || text.contains("; 1 re-review start soon"),
        "{text}"
    );
    let queued = text.find("starting the reviews you queued").expect(&text);
    assert!(
        text.find(" poll\n").is_none_or(|poll| queued < poll),
        "{text}"
    );
    assert_eq!(lines(&agents.join("order")).len(), 1, "{text}");
}
