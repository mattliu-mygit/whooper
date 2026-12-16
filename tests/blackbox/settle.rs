//! Black-box tests of the settle wait ([sync] settle_minutes, src/settle.rs): a re-review or follow-up a
//! sync queued starts only once its PR had no activity from anyone but the user and bots for
//! settle_minutes, by the look at GitHub right before its review would start; activity during the
//! wait sets a later start, and whooper run starts the review once the PR stayed quiet, with one
//! review for all of it. Poll now's round waits as well; Start now and Rerun start at once, and 0
//! minutes never waits. The rows say how long it waits.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use crate::parallel::{lines, started_reviews};
use crate::run_now::{detail, history};
use crate::sync_start::{queued_rereview, start_words, started_or_soon, waiting_run};
use serde_json::{Value, json};

const LIST: &str = "rechecks/sample-org-plain-repo-12.json";

/// The time seconds ago, as GitHub writes times.
fn ago(seconds: i64) -> String {
    (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(seconds))
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Has gh answer the look right before a review starts, a read of the PR's state, head, and base, with
/// PR 12 open at the head in the file head, its head commit made 10 minutes ago, and the conversation
/// comments in the file comments, a JSON array; any other call goes to the gh the test made before.
/// Each look adds a line to looks: activity when it asked for the PR's activity, else plain.
fn fake_look(w: &Whooper) -> PathBuf {
    fs::rename(w.fakes.join("gh"), w.fakes.join("gh-before")).unwrap();
    fs::write(w.fakes.join("comments"), "[]").unwrap();
    fs::write(w.fakes.join("committed-at"), ago(600)).unwrap();
    w.fake(
        "gh",
        r#"dir="${0%/*}"
case "$*" in
  "api graphql -f query="*"defaultBranchRef { name } pullRequest"*)
    case "$*" in *headCommit*) echo activity >> "$dir/looks" ;; *) echo plain >> "$dir/looks" ;; esac
    printf '{"data":{"p0":{"defaultBranchRef":{"name":"main"},"pullRequest":{"state":"OPEN","headRefOid":"%s","baseRefName":"main","headRefName":"pr-12","isCrossRepository":false,"commits":{"nodes":[]},"headCommit":{"nodes":[{"commit":{"committedDate":"%s"}}]},"reviewThreads":{"nodes":[]},"comments":{"nodes":%s}}}}}\n' \
      "$(tr -d '\n' < "$dir/head")" "$(cat "$dir/committed-at")" "$(cat "$dir/comments")" ;;
  *) exec "$dir/gh-before" "$@" ;;
esac"#,
    );
    w.fakes.join("looks")
}

/// Has the PR's conversation hold one comment by login, written seconds ago.
fn comment(w: &Whooper, login: &str, seconds: i64) {
    let node =
        json!([{"createdAt": ago(seconds), "author": {"__typename": "User", "login": login}}]);
    fs::write(w.fakes.join("comments"), node.to_string()).unwrap();
}

/// queued_rereview's re-review, as a sync queues it: with queued_by sync, so it waits for its PR to
/// settle. Returns the run ID and the PR's head.
fn sync_queued(w: &Whooper) -> (String, String) {
    let (id, head) = queued_rereview(w);
    let path = w.state.join(LIST);
    let mut item = read_json(&path);
    item["queued_by"] = json!("sync");
    fs::write(&path, item.to_string()).unwrap();
    (id, head)
}

fn sync(w: &Whooper) -> Value {
    serde_json::from_str(&w.ok(&["sync"])).unwrap()
}

fn settles_at(w: &Whooper) -> i64 {
    read_json(&w.state.join(LIST))["settles_at"]
        .as_i64()
        .unwrap()
}

#[test]
fn a_sync_queued_review_starts_once_the_pr_stayed_quiet_and_activity_during_the_wait_restarts_it() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, head) = sync_queued(&w);
    let looks = fake_look(&w);
    let (_run, log) = waiting_run(&w);
    // The author pushed 10 minutes ago and commented 4 minutes 50 seconds ago, so the PR settles in 10
    // seconds.
    comment(&w, "alice", 290);
    let synced = sync(&w);
    assert_eq!(
        synced["start"],
        json!({"reviews": [{"repo": "sample-org/plain-repo", "pr": 12, "kind": "first_review",
                            "head_sha": head, "start": "settles"}],
               "words": "1 re-review queued until activity on the PR settles"}),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let first = settles_at(&w);
    let now = jiff::Timestamp::now().as_second();
    assert!((now + 1..=now + 10).contains(&first), "{first} {now}");
    assert_eq!(lines(&looks), ["activity"]);
    let row = w.status()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(id))
        .cloned()
        .unwrap();
    let words = row["detail"].as_str().unwrap();
    assert!(
        words.contains("· re-review queued · PR active · starts after "),
        "{words}"
    );
    // The queued re-review is of the new commits, so the row doesn't say them again.
    assert!(!words.contains("new commit"), "{words}");
    assert!(
        row["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("start-now")),
        "{row}"
    );
    let queued = &w.status()["queued"][0];
    assert_eq!(queued["start"], "settles", "{queued}");
    assert!(
        queued["words"]
            .as_str()
            .unwrap()
            .starts_with("re-review · PR active · starts after "),
        "{queued}"
    );

    // The author comments again during the wait: the look as it comes due finds it, and waits on.
    comment(&w, "alice", 288);
    let again = jiff::Timestamp::now().as_second() + 12;
    wait_for("the second wait", || {
        fs::read_to_string(&log)
            .unwrap()
            .matches("waits for activity on the PR to settle")
            .count()
            == 2
    });
    assert!(!agents.join("order").exists());
    let second = settles_at(&w);
    assert!(
        second > first && second <= again,
        "{first} {second} {again}"
    );

    // Once the PR stayed quiet, whooper run starts the one review.
    wait_for("the review to start", || agents.join("order").exists());
    assert!(jiff::Timestamp::now().as_second() >= second);
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        started_reviews(&text),
        ["sample-org/plain-repo#12"],
        "{text}"
    );
    assert_eq!(lines(&agents.join("order")).len(), 1);
    assert!(
        text.contains("--- sample-org/plain-repo#12 first_review waits for activity on the PR to settle: starts after "),
        "{text}"
    );
}

#[test]
fn poll_nows_round_waits_for_the_pr_to_settle_and_settle_minutes_0_never_waits() {
    let w = Whooper::new();
    let (id, _) = sync_queued(&w);
    let looks = fake_look(&w);
    comment(&w, "alice", 60);
    // The author pushed again since the sync queued the review: the review moves to the new head, so
    // the one review covers it.
    let newer = "b".repeat(40);
    fs::write(w.fakes.join("head"), format!("{newer}\n")).unwrap();
    let out = w.run(&["round"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("--- sample-org/plain-repo#12 first_review waits for activity on the PR to settle: starts after "),
        "{text}"
    );
    assert_eq!(started_reviews(&text), Vec::<String>::new(), "{text}");
    assert_eq!(lines(&looks), ["activity"]);
    assert_eq!(read_json(&w.state.join(LIST))["head_sha"], json!(newer));
    // The next round waits on without a look, as the time is still to come.
    let out = w.run(&["round"]);
    assert!(out.status.success());
    assert_eq!(lines(&looks), ["activity"]);
    assert!(detail(&w, &id).contains("re-review queued · PR active · starts after "));

    // With [sync] settle_minutes = 0, a sync the user runs starts it at once, and the look reads no
    // activity.
    let w = Whooper::new();
    let agents = w.root().join("agents");
    sync_queued(&w);
    let looks = fake_look(&w);
    comment(&w, "alice", 10);
    let (_run, log) = waiting_run(&w);
    w.set_config("[sync]\n", "[sync]\nsettle_minutes = 0\n");
    let synced = sync(&w);
    let start = &synced["start"]["reviews"][0]["start"];
    assert_eq!(synced["start"]["words"], start_words(start), "{synced}");
    wait_for("the review to start", || agents.join("order").exists());
    wait_for("the round to end", || !history(&w).is_empty());
    assert_eq!(
        lines(&looks),
        ["plain"],
        "{}",
        fs::read_to_string(&log).unwrap()
    );
}

#[test]
fn start_now_and_rerun_start_a_settling_review_at_once() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, head) = sync_queued(&w);
    fake_look(&w);
    comment(&w, "alice", 10);
    let (_run, log) = waiting_run(&w);
    // The sync says the review waits for the PR, or, when the round had not looked at the PR within the
    // 3 seconds start_now waits, as on a loaded Mac, that it starts soon; either way the round's look
    // then holds it.
    let start = sync(&w)["start"]["reviews"][0]["start"].clone();
    assert!(start == "settles" || start == "pending", "{start}");
    wait_for("the round to hold the review", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("waits for activity on the PR to settle")
    });
    // It starts within moments, or on a busy Mac a little later, but never waits for the PR.
    started_or_soon(&w.ok(&["start", &id]), &head, &log);
    wait_for("the review to start", || agents.join("order").exists());
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(text.matches("waits for activity").count(), 1, "{text}");

    // Rerun of a review a sync queued, whose run.json says so too.
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (id, _) = sync_queued(&w);
    let run_json = w.state.join("runs").join(&id).join("run.json");
    let mut ran = read_json(&run_json);
    ran["queued_by"] = json!("sync");
    fs::write(&run_json, ran.to_string()).unwrap();
    fake_look(&w);
    comment(&w, "alice", 10);
    let (_run, log) = waiting_run(&w);
    let said = w.ok(&["rerun", &id]);
    assert!(
        said.starts_with("started another review of sample-org/plain-repo#12 at ")
            || said.contains("it starts as a slot frees"),
        "{said}"
    );
    wait_for("the review to start", || agents.join("order").exists());
    wait_for("the round to end", || !history(&w).is_empty());
    let text = fs::read_to_string(&log).unwrap();
    assert!(!text.contains("waits for activity"), "{text}");
}
