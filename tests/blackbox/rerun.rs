//! Black-box tests of whooper rerun and remove, and of select after them, on review runs of
//! example-org/example-repo#12 and #13. gh is a fake that reports PR 12's head from the file head.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

struct Rerun {
    w: Whooper,
    run: PathBuf,
    work: Value,
    ask: Value,
    asked_again: Value,
}

fn failed() -> Value {
    json!({"status": "failed", "failures": 3, "started_at": "2031-07-27T01:02:46+00:00"})
}

impl Rerun {
    fn new() -> Rerun {
        let w = Whooper::new();
        w.fake(
            "gh",
            r#"case "$*" in
  "api repos/example-org/example-repo/pulls/12 --jq .head.sha") cat "${0%/*}/head" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
        );
        fs::write(w.fakes.join("head"), "h1\n").unwrap();
        let work = json!({"kind": "first_review", "repo": "example-org/example-repo", "pr": 12, "head_sha": "h1",
            "base_ref": "master", "source": "github_request", "slack": null,
            "reason": "A GitHub review request names sam-example, who has not reviewed this PR."});
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        let slack = json!({"ts": "1943194837.000100", "tagged_user": true,
            "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"});
        let mut ask = work.clone();
        ask["pr"] = json!(13);
        ask["head_sha"] = json!("h7");
        ask["source"] = json!("slack_ask");
        ask["slack"] = slack;
        ask["reason"] = json!("Alex asked for a review.");
        let mut asked_again = ask.clone();
        asked_again["slack"]["ts"] = json!("1943198437.000200");
        asked_again["slack"]["permalink"] =
            json!("https://example.slack.com/archives/C0000000001/p1943198437000200");
        let r = Rerun {
            w,
            run,
            work,
            ask,
            asked_again,
        };
        r.write_run(&r.work.clone());
        // The review of h1 failed at the setup script, its third failure at h1.
        fs::write(r.run.join("failure.txt"), "/config/setup.sh failed\n").unwrap();
        r.write_record("h1", &failed());
        // The newest poll lists the PR at h1, since its review request stands.
        r.poll(vec![r.work.clone()]);
        r
    }

    fn write_run(&self, work: &Value) {
        let mut ran = work.clone();
        ran["run_id"] = json!(RUN_ID);
        ran["merge_base"] = json!("m1");
        ran["agent"] = json!("claude");
        fs::write(self.run.join("run.json"), ran.to_string()).unwrap();
    }

    fn record(&self, head: &str) -> PathBuf {
        self.w.state.join(format!(
            "prs/example-org-example-repo-12/{head}.first_review.json"
        ))
    }

    fn write_record(&self, head: &str, record: &Value) {
        let path = self.record(head);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, record.to_string()).unwrap();
    }

    fn poll(&self, items: Vec<Value>) {
        fs::create_dir_all(self.w.state.join("poll")).unwrap();
        fs::write(
            self.w.state.join("poll/20310727T020000Z.json"),
            json!({"items": items}).to_string(),
        )
        .unwrap();
    }

    fn rerun(&self, args: &[&str]) -> Output {
        let mut all = vec!["rerun"];
        all.extend(args);
        self.w.run(&all)
    }

    fn remove(&self, args: &[&str]) -> Output {
        let mut all = vec!["remove"];
        all.extend(args);
        self.w.run(&all)
    }

    /// The items select prints, without their asked_at, which request and poll tests check.
    fn select(&self) -> Vec<Value> {
        self.w
            .ok(&["select"])
            .lines()
            .map(|l| without_asked(serde_json::from_str(l).unwrap()))
            .collect()
    }

    /// Leaves item waiting for the next round, as a round does after an earlier review could not reach
    /// Docker: a run with run.json and waiting.json, and the item on the recheck list.
    fn wait(&self, item: &Value, run_id: &str) -> PathBuf {
        let run = self.w.state.join("runs").join(run_id);
        fs::create_dir_all(&run).unwrap();
        let mut ran = item.clone();
        ran["run_id"] = json!(run_id);
        ran["agent"] = json!("claude");
        fs::write(run.join("run.json"), ran.to_string()).unwrap();
        fs::write(
            run.join("waiting.json"),
            r#"{"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"}"#,
        )
        .unwrap();
        let list = self.w.state.join("rechecks");
        fs::create_dir_all(&list).unwrap();
        let name = format!(
            "{}-{}.json",
            item["repo"].as_str().unwrap().replace('/', "-"),
            item["pr"]
        );
        fs::write(list.join(name), item.to_string()).unwrap();
        run
    }
}

fn text(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

// No whooper run runs in these tests, so the rerun waits for one.
const QUEUED: &str = "queued another review of example-org/example-repo#12 at h1; whooper run is not running, and starts it once it runs\n";

#[test]
fn a_review_that_failed_three_times_is_reviewed_again_in_the_next_round() {
    let r = Rerun::new();
    assert_eq!(r.select(), Vec::<Value>::new());
    let result = r.rerun(&[RUN_ID]);
    assert_eq!(
        (result.status.code(), text(&result).1),
        (Some(0), QUEUED.into())
    );
    let mut queued = failed();
    queued["status"] = json!("retry");
    // The record says the user asked for the review at this head, which its failures don't undo.
    queued["asked"] = json!(true);
    assert_eq!(read_json(&r.record("h1")), queued);
    // The poll lists the PR, so the round reviews the poll's item, and the list's item is done.
    assert_eq!(r.select(), std::slice::from_ref(&r.work));
    assert!(
        !r.w.state
            .join("rechecks/example-org-example-repo-12.json")
            .exists()
    );
    assert_eq!(r.select(), std::slice::from_ref(&r.work));
}

#[test]
fn a_rows_menu_reruns_a_review_with_item() {
    let r = Rerun::new();
    let result = r.rerun(&["--item", RUN_ID]);
    assert_eq!(
        (result.status.code(), text(&result).1),
        (Some(0), QUEUED.into())
    );
    assert_eq!(read_json(&r.record("h1"))["status"], "retry");
}

#[test]
fn retry_the_old_name_of_rerun_still_queues_a_review() {
    let r = Rerun::new();
    let result = r.w.run(&["retry", "--item", RUN_ID]);
    assert_eq!(
        (result.status.code(), text(&result).1),
        (Some(0), QUEUED.into())
    );
    assert_eq!(read_json(&r.record("h1"))["status"], "retry");
    for args in [vec!["retry"], vec!["retry", "--undo"]] {
        assert_eq!(
            text(&r.w.run(&args)),
            (
                Some(1),
                String::new(),
                "usage: whooper rerun (<ref> | --item <ref>...) [--full], a ref being a run ID or owner/repo#123\n".into()
            ),
            "{args:?}"
        );
    }
}

#[test]
fn a_review_that_left_its_record_running_is_reviewed_again_once_no_live_review_holds_its_lock() {
    let r = Rerun::new();
    let mut running = failed();
    running["status"] = json!("running");
    running["failures"] = json!(1);
    r.write_record("h1", &running);
    let lock = r.w.state.join("locks/example-org-example-repo-12");
    let mut holder = r.w.holder("whooper-review");
    r.w.hold(&lock, holder.id());
    assert_eq!(r.select(), Vec::<Value>::new());
    assert_eq!(read_json(&r.record("h1")), running);
    holder.kill().unwrap();
    holder.wait().unwrap();
    let mut gone = std::process::Command::new("true").spawn_locked().unwrap();
    gone.wait().unwrap();
    r.w.hold(&lock, gone.id());
    assert_eq!(r.select(), std::slice::from_ref(&r.work));
    running["status"] = json!("failed");
    running["failures"] = json!(2);
    assert_eq!(read_json(&r.record("h1")), running);
}

#[test]
fn a_rerun_reviews_the_head_the_pr_has_now_whatever_brought_it_in() {
    let r = Rerun::new();
    let mut work = r.work.clone();
    work["source"] = json!("slack_ask");
    work["slack"] = r.ask["slack"].clone();
    work["reason"] = json!("Alex asked for a review.");
    r.write_run(&work);
    fs::remove_file(r.run.join("failure.txt")).unwrap();
    r.write_record(
        "h1",
        &json!({"status": "done", "failures": 0, "started_at": "2031-07-27T01:02:46+00:00"}),
    );
    r.poll(vec![]);
    assert_eq!(r.select(), Vec::<Value>::new());
    assert_eq!(r.rerun(&[RUN_ID]).status.code(), Some(0));
    assert_eq!(r.select(), [work.clone()]);
    fs::write(r.w.fakes.join("head"), "h2\n").unwrap();
    let result = r.rerun(&[RUN_ID]);
    assert_eq!(result.status.code(), Some(0));
    assert!(
        text(&result)
            .1
            .contains("example-org/example-repo#12 at h2")
    );
    let mut moved = work.clone();
    moved["head_sha"] = json!("h2");
    assert_eq!(r.select(), [moved]);
    assert_eq!(read_json(&r.record("h2"))["status"], "retry");
}

#[test]
fn a_rerun_of_a_requested_stack_pr_keeps_the_parents_head_as_its_base_only_at_the_same_head() {
    let r = Rerun::new();
    let mut work = r.work.clone();
    work["source"] = json!("request");
    work["base_sha"] = json!("p1");
    work["stack"] = json!({"position": 2, "size": 2, "prs": []});
    r.write_run(&work);
    r.poll(vec![]);
    // At the head it was requested at, the rerun reviews against the parent's head, p1.
    assert_eq!(r.rerun(&[RUN_ID]).status.code(), Some(0));
    assert_eq!(r.select(), [work.clone()]);
    // After a restack the PR's new head may not descend from p1, so the review diffs against
    // base_ref, keeping its place in the stack.
    fs::write(r.w.fakes.join("head"), "h2\n").unwrap();
    assert_eq!(r.rerun(&[RUN_ID]).status.code(), Some(0));
    let mut moved = work.clone();
    moved["head_sha"] = json!("h2");
    moved.as_object_mut().unwrap().remove("base_sha");
    assert_eq!(r.select(), [moved]);
}

#[test]
fn rerun_refuses_an_unknown_run_a_review_still_running_and_a_run_without_run_json() {
    let r = Rerun::new();
    let runs = r.w.state.join("runs");
    for bad in [
        "20310101T000000Z-1".to_string(),
        "../whooper".into(),
        format!("../runs/{RUN_ID}"),
    ] {
        assert_eq!(
            text(&r.rerun(&[&bad])),
            (
                Some(1),
                String::new(),
                format!("whooper-rerun: no run {bad} in {}\n", runs.display())
            )
        );
    }
    let lock = r.w.state.join("locks/example-org-example-repo-12");
    let mut holder = r.w.holder("whooper-review");
    r.w.hold(&lock, holder.id());
    fs::write(lock.join("run_id"), format!("{RUN_ID}\n")).unwrap();
    assert_eq!(
        text(&r.rerun(&[RUN_ID])),
        (
            Some(1),
            String::new(),
            "whooper-rerun: the review is still running; rerun it once it ends\n".into()
        )
    );
    holder.kill().unwrap();
    holder.wait().unwrap();
    let stopped = runs.join("20310727T000000Z-13");
    fs::create_dir_all(&stopped).unwrap();
    fs::write(
        stopped.join("failure.txt"),
        "the review stopped at an unexpected error\n",
    )
    .unwrap();
    assert_eq!(
        text(&r.rerun(&["20310727T000000Z-13"])),
        (
            Some(1),
            String::new(),
            format!(
                "whooper-rerun: {} has no run.json, which names the PR, and no other run of PR 13 has one\n",
                stopped.display()
            )
        )
    );
    for args in [
        vec![],
        vec![RUN_ID, "20310727T000000Z-13"],
        vec!["--item"],
        vec!["--item", "--item"],
        vec!["--item", RUN_ID, "20310727T000000Z-13"],
        vec![RUN_ID, "--item"],
    ] {
        assert_eq!(
            text(&r.rerun(&args)),
            (
                Some(1),
                String::new(),
                "usage: whooper rerun (<ref> | --item <ref>...) [--full], a ref being a run ID or owner/repo#123\n".into()
            ),
            "{args:?}"
        );
    }
    assert!(!r.w.state.join("rechecks").exists());
    assert_eq!(read_json(&r.record("h1")), failed());
}

#[test]
fn a_removed_review_that_failed_or_waits_is_not_reviewed_again_at_its_head() {
    let r = Rerun::new();
    let mut once = failed();
    once["failures"] = json!(1);
    r.write_record("h1", &once);
    let waits = r.wait(&r.ask, "20310727T030000Z-13");
    assert_eq!(r.select(), [r.work.clone(), r.ask.clone()]);
    for id in [RUN_ID, "20310727T030000Z-13"] {
        assert_eq!(r.remove(&[id]).status.code(), Some(0));
    }
    assert_eq!(text(&r.w.run(&["select"])), (Some(0), String::new(),
        "whooper-select: dropped example-org/example-repo#12 first_review: taken off the list by you at this head\n\
         whooper-select: dropped example-org/example-repo#13 first_review: taken off the list by you at this head\n".into()));
    assert!(
        !r.w.state
            .join("rechecks/example-org-example-repo-13.json")
            .exists()
    );
    assert!(r.run.join("failure.txt").exists() && waits.join("waiting.json").exists());
    assert_eq!(r.select(), Vec::<Value>::new());
    // A new Slack post at PR 13's head is held back too; once PR 12 and PR 13 get new commits, the next
    // round reviews both.
    r.poll(vec![r.asked_again.clone()]);
    assert_eq!(r.select(), Vec::<Value>::new());
    let mut moved = r.work.clone();
    moved["head_sha"] = json!("h2");
    let mut asked_later = r.asked_again.clone();
    asked_later["head_sha"] = json!("h8");
    r.poll(vec![moved.clone(), asked_later.clone()]);
    assert_eq!(r.select(), [moved, asked_later]);
}

#[test]
fn rerunning_a_removed_review_puts_it_back_on_the_list() {
    let r = Rerun::new();
    assert_eq!(r.remove(&[RUN_ID]).status.code(), Some(0));
    let result = r.rerun(&[RUN_ID]);
    assert_eq!(
        (result.status.code(), text(&result).1),
        (
            Some(0),
            format!("put example-org/example-repo#12 back on the list, and {QUEUED}")
        )
    );
    assert!(r.w.intent("example-org/example-repo", 12).is_null());
    assert_eq!(r.select(), std::slice::from_ref(&r.work));
}

#[test]
fn undoing_the_removal_of_a_review_that_waits_puts_it_back_on_the_recheck_list() {
    let r = Rerun::new();
    r.poll(vec![]);
    let id = "20310727T030000Z-13";
    r.wait(&r.ask, id);
    let listed = r.w.state.join("rechecks/example-org-example-repo-13.json");
    assert_eq!(r.remove(&[id]).status.code(), Some(0));
    assert_eq!(
        text(&r.remove(&[id, "--undo"])).1,
        "put example-org/example-repo#13 back on the list\n"
    );
    assert_eq!(without_asked(read_json(&listed)), r.ask);
    assert_eq!(r.remove(&[id]).status.code(), Some(0));
    assert_eq!(r.select(), Vec::<Value>::new());
    assert!(!listed.exists());
    assert_eq!(
        text(&r.remove(&[id, "--undo"])).1,
        "put example-org/example-repo#13 back on the list, and its waiting review back on the recheck list for the next round\n"
    );
    assert_eq!(r.select(), std::slice::from_ref(&r.ask));
}

#[test]
fn rerun_queues_each_item_given_and_reports_what_gh_said_for_one_it_could_not_read() {
    let r = Rerun::new();
    let other = r.w.state.join("runs/20310727T000000Z-13");
    fs::create_dir_all(&other).unwrap();
    let mut ran = r.ask.clone();
    ran["run_id"] = json!("20310727T000000Z-13");
    fs::write(other.join("run.json"), ran.to_string()).unwrap();
    let out = r.rerun(&["--item", RUN_ID, "--item", "20310727T000000Z-13"]);
    assert_eq!(out.status.code(), Some(0));
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        printed,
        json!({"format": 1, "results": [
            {"item": RUN_ID, "result": QUEUED.trim_end()},
            {"item": "20310727T000000Z-13", "error": "fake gh: unexpected call: gh api repos/example-org/example-repo/pulls/13 --jq .head.sha"},
        ]})
    );
    assert_eq!(read_json(&r.record("h1"))["status"], "retry");
    assert!(
        !r.w.state
            .join("rechecks/example-org-example-repo-13.json")
            .exists()
    );
    // One run fails with gh's words, as before.
    assert_eq!(
        text(&r.rerun(&["20310727T000000Z-13"])),
        (
            Some(1),
            String::new(),
            "fake gh: unexpected call: gh api repos/example-org/example-repo/pulls/13 --jq .head.sha\n".into()
        )
    );
}

/// What whooper reviews lists: PR 12's newest run, with its item.
fn listed(w: &Whooper) -> Vec<Value> {
    let printed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    printed["reviews"].as_array().unwrap().clone()
}

#[test]
fn reviews_and_status_show_a_queued_rerun_until_its_review_starts() {
    let r = Rerun::new();
    // A review of PR 12 that started an hour ago and failed at the setup script, the newest run of PR
    // 12 once the 2031 one Rerun::new makes is gone.
    fs::remove_dir_all(&r.run).unwrap();
    let ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
    let id = format!("{}-12", ago.strftime("%Y%m%dT%H%M%SZ"));
    let run = r.w.state.join("runs").join(&id);
    fs::create_dir_all(&run).unwrap();
    let mut ran = r.work.clone();
    ran["run_id"] = json!(id);
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    fs::write(run.join("failure.txt"), "/config/setup.sh failed\n").unwrap();
    fs::write(
        run.join("failure.json"),
        r#"{"id": "setup_failed", "summary": "The repo's setup script failed", "scope": "all"}"#,
    )
    .unwrap();
    let list = r.w.state.join("rechecks");
    fs::create_dir_all(&list).unwrap();
    // The recheck list holds PR 12 without a rerun, as after whooper-submit found new commits: no
    // record at the listed head says retry, so nothing shows a rerun.
    fs::write(
        list.join("example-org-example-repo-12.json"),
        r.work.to_string(),
    )
    .unwrap();
    let before = &listed(&r.w)[0];
    assert_eq!(
        (
            &before["rerun_queued_at"],
            &before["rerun_runs_now"],
            &before["needs_you"],
            &before["item"]["group"],
            &before["item"]["detail"],
        ),
        (
            &Value::Null,
            &json!(false),
            &json!(true),
            &json!("waiting"),
            &json!("example-repo#12 · The repo's setup script failed"),
        )
    );

    assert_eq!(r.rerun(&[&id]).status.code(), Some(0));
    let after = listed(&r.w);
    let queued = &after[0];
    let at = queued["rerun_queued_at"].as_str().expect("a time");
    let at: jiff::Timestamp = at.parse().unwrap();
    assert!(at > ago && at <= jiff::Timestamp::now(), "{at}");
    assert_eq!(
        (
            &queued["rerun_runs_now"],
            &queued["needs_you"],
            &queued["cause"]["id"],
            &queued["item"]["group"],
            &queued["item"]["dot"],
            &queued["item"]["detail"],
        ),
        (
            &json!(false),
            &json!(false),
            &json!("setup_failed"),
            &json!("reviewing"),
            &json!("idle"),
            &json!("example-repo#12 · Rerun queued · Whooper isn't running"),
        )
    );
    // whooper status gives the review and its item the same way.
    let status: Value = serde_json::from_str(&r.w.ok(&["status"])).unwrap();
    assert_eq!(
        status["reviews"][0]["rerun_queued_at"],
        queued["rerun_queued_at"]
    );
    assert_eq!(status["items"][0]["detail"], queued["item"]["detail"]);

    // A round runs and PR 12 waits in its queue for a free slot, behind the PRs before it; once it is
    // not in the round's queue, a pause holds it back.
    let round = r.w.state.join("round.lock");
    let holder = r.w.holder("whooper-round");
    r.w.hold(&round, holder.id());
    for (queued, paused, words) in [
        (vec!["example-org/example-repo#12"], false, "starts next"),
        (
            vec!["example-org/example-repo#13", "example-org/example-repo#12"],
            false,
            "1 ahead",
        ),
        (vec![], true, "Whooper is paused"),
    ] {
        fs::write(
            round.join("round.json"),
            json!({"started_at": 0, "selected": 1, "reviewing": ["example-org/example-repo#14"],
                   "queued": queued, "reviews": []})
            .to_string(),
        )
        .unwrap();
        if paused {
            r.w.ok(&["pause"]);
        }
        let review = &listed(&r.w)[0];
        assert_eq!(
            review["item"]["detail"],
            json!(format!("example-repo#12 · Rerun queued · {words}")),
            "{queued:?}"
        );
    }
    r.w.ok(&["resume"]);
    drop(holder);

    // The rerun's review starts: the record at h1 says running and a newer run of PR 12 runs, which
    // supersedes the run it reruns.
    let mut running = failed();
    running["status"] = json!("running");
    r.write_record("h1", &running);
    let new_id = format!("{}-12", jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ"));
    let new_run = r.w.state.join("runs").join(&new_id);
    fs::create_dir_all(&new_run).unwrap();
    ran["run_id"] = json!(new_id);
    fs::write(new_run.join("run.json"), ran.to_string()).unwrap();
    let lock = r.w.state.join("locks/example-org-example-repo-12");
    let reviewer = r.w.holder("whooper-review");
    r.w.hold(&lock, reviewer.id());
    fs::write(lock.join("run_id"), format!("{new_id}\n")).unwrap();
    // whooper reviews lists the PR's newest run alone; whooper status still lists the one it reruns.
    let started = listed(&r.w);
    assert_eq!(started.len(), 1);
    let new = &started[0];
    let status: Value = serde_json::from_str(&r.w.ok(&["status"])).unwrap();
    let old = &status["reviews"][1];
    assert_eq!(old["run_id"], json!(id));
    assert_eq!(
        (
            &new["outcome"],
            &new["rerun_queued_at"],
            &new["item"]["group"]
        ),
        (&json!("running"), &Value::Null, &json!("reviewing"))
    );
    assert!(
        new["item"]["detail"]
            .as_str()
            .unwrap()
            .starts_with("example-repo#12 · reviewing since "),
        "{}",
        new["item"]["detail"]
    );
    assert_eq!(old["rerun_queued_at"], Value::Null);
    assert!(
        !status["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == json!(id))
    );
    drop(reviewer);
}

#[test]
fn a_rerun_of_a_review_that_waits_shows_until_a_round_leaves_it_waiting_again() {
    let r = Rerun::new();
    fs::remove_dir_all(&r.run).unwrap();
    let ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
    let id = format!("{}-12", ago.strftime("%Y%m%dT%H%M%SZ"));
    let run = r.wait(&r.work, &id);
    let detail = |w: &Whooper| listed(w)[0]["item"]["detail"].clone();
    assert_eq!(
        detail(&r.w),
        json!("example-repo#12 · waiting · Docker isn't running")
    );
    assert_eq!(r.rerun(&[&id]).status.code(), Some(0));
    assert_eq!(
        detail(&r.w),
        json!("example-repo#12 · Rerun queued · Whooper isn't running")
    );
    // The next round stops at the same cause before it starts the review, and leaves the run waiting.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        run.join("waiting.json"),
        r#"{"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"}"#,
    )
    .unwrap();
    assert_eq!(
        detail(&r.w),
        json!("example-repo#12 · waiting · Docker isn't running")
    );
}

#[test]
fn a_review_that_stops_before_it_prepares_still_names_its_pr_and_offers_rerun() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let work = read_json(&item);
    // Without its clone the review stops at its first step, before it prepares anything.
    fs::remove_dir_all(w.root().join("cache/whooper/repos/sample-org-plain-repo")).unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert_ne!(out.status.code(), Some(0));
    let run = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let ran = read_json(&run.join("run.json"));
    for key in ["repo", "pr", "head_sha", "kind"] {
        assert_eq!(ran[key], work[key], "{key}: {ran}");
    }
    let run_id = run.file_name().unwrap().to_str().unwrap().to_string();
    let status = w.status();
    let row = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == run_id.as_str())
        .unwrap();
    assert!(
        row["actions"].as_array().unwrap().contains(&json!("retry")),
        "{row}"
    );
}

#[test]
fn a_run_that_stopped_before_it_wrote_run_json_reruns_its_pr_from_another_run_of_it() {
    let r = Rerun::new();
    // PR 12's later run stopped before it wrote run.json, so only its run ID names the PR's number.
    let cut = r.w.state.join("runs/20310727T020000Z-12");
    fs::create_dir_all(&cut).unwrap();
    fs::write(cut.join("failure.txt"), "the review was interrupted\n").unwrap();
    fs::write(r.w.fakes.join("head"), "h2\n").unwrap();
    let status = r.w.status();
    let row = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "20310727T020000Z-12")
        .unwrap();
    assert!(
        row["actions"].as_array().unwrap().contains(&json!("retry")),
        "{row}"
    );
    let (code, _, stderr) = text(&r.rerun(&["20310727T020000Z-12"]));
    assert_eq!(code, Some(0), "{stderr}");
    let listed = read_json(&r.w.state.join("rechecks/example-org-example-repo-12.json"));
    assert_eq!(
        (&listed["repo"], &listed["pr"], &listed["head_sha"]),
        (&json!("example-org/example-repo"), &json!(12), &json!("h2"))
    );
    assert_eq!(read_json(&r.record("h2"))["status"], "retry");
}
