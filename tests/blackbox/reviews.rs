//! Black-box tests of the reviews wooper status lists and wooper show prints, read from review runs
//! of example-org/example-repo in a throwaway state folder, with times in Los Angeles, and of park and
//! remove, which mark them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime};

use crate::common::*;
use eevee_os::spawn::Spawn;
use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Value, json};

const TITLE: &str = "Return 422 for bad order JSON";
const DIFF: &str = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -3 +3 @@\n-fast\n+quick\n";
const HOUR: i64 = 3600;
const MIN: i64 = 60;

fn cause(id: &str) -> Value {
    let (summary, scope) = match id {
        "docker_unavailable" => ("Docker isn't running", "all"),
        "setup_failed" => ("The repo's setup script failed", "all"),
        "agent_no_findings" => ("The review agent left no usable findings", "pr"),
        "time_limit" => ("The review ran past its time limit", "pr"),
        _ => ("The review stopped unexpectedly", "pr"),
    };
    json!({"id": id, "summary": summary, "scope": scope})
}

fn finding_of(id: &str, kind: &str) -> Value {
    json!({"id": id, "path": "README.md", "line": 3, "side": "RIGHT", "title": "Old flag name",
           "draft": "**nit:** This line still names the old --fast flag.", "kind": kind})
}

fn nit() -> Value {
    finding_of("2", "nit")
}

fn bug() -> Value {
    finding_of("1", "caller_visible_bug")
}

/// finding as wooper-show prints it, which adds whether its line is in the diff.
fn shown_finding(mut finding: Value, in_diff: bool) -> Value {
    finding["in_diff"] = json!(in_diff);
    finding
}

fn findings_json(verdict: &str, findings: Vec<Value>, skip_reason: &str) -> Value {
    json!({"status": if skip_reason.is_empty() { "reviewed" } else { "skipped" }, "skip_reason": skip_reason,
           "approval": {"verdict": verdict, "reason": "Ran the orders tests."}, "findings": findings})
}

struct Reviews {
    w: Wooper,
    now: i64,
    holders: std::cell::RefCell<Vec<Holder>>,
}

fn run_id_at(t: i64, pr: i64) -> String {
    let ts = Timestamp::from_second(t).unwrap();
    format!("{}-{pr}", ts.strftime("%Y%m%dT%H%M%SZ"))
}

fn started(run: &Path) -> i64 {
    let name = run.file_name().unwrap().to_string_lossy().into_owned();
    let stamp = name.split('-').next().unwrap();
    let dt = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", stamp).unwrap();
    dt.to_zoned(TimeZone::UTC).unwrap().timestamp().as_second()
}

fn local(t: i64) -> String {
    let zone = TimeZone::get("America/Los_Angeles").unwrap();
    Timestamp::from_second(t)
        .unwrap()
        .to_zoned(zone)
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

fn pr_of(run: &Path) -> i64 {
    let name = run.file_name().unwrap().to_string_lossy().into_owned();
    name.rsplit('-').next().unwrap().parse().unwrap()
}

impl Reviews {
    fn new() -> Reviews {
        Reviews {
            w: Wooper::new(),
            now: Timestamp::now().as_second(),
            holders: Default::default(),
        }
    }

    fn command(&self, args: &[&str]) -> Output {
        self.w
            .command(args)
            .env("TZ", "America/Los_Angeles")
            .output_locked()
            .unwrap()
    }

    fn make_run(&self, ago: i64, pr: i64, run_json: bool, repo: &str) -> PathBuf {
        let run = self
            .w
            .state
            .join("runs")
            .join(run_id_at(self.now - ago, pr));
        fs::create_dir_all(&run).unwrap();
        if run_json {
            let name = run.file_name().unwrap().to_string_lossy().into_owned();
            fs::write(run.join("run.json"), json!({"kind": "first_review", "repo": repo, "pr": pr, "head_sha": "h1",
                "base_ref": "master", "source": "github_request", "slack": null, "reason": "r", "run_id": name,
                "merge_base": "m1", "as_of": null, "agent": "claude", "skills": {}}).to_string()).unwrap();
        }
        run
    }

    fn run(&self, ago: i64, pr: i64) -> PathBuf {
        self.make_run(ago, pr, true, "example-org/example-repo")
    }

    /// Writes the run's file name, as written minutes after the run started.
    fn write(&self, run: &Path, name: &str, content: &str, minutes: i64) {
        let path = run.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let when =
            SystemTime::UNIX_EPOCH + Duration::from_secs((started(run) + minutes * MIN) as u64);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    fn fetched(&self, run: &Path) {
        let pr = pr_of(run);
        self.write(run, "diff.patch", DIFF, 1);
        self.write(run, "github.json", &json!({"pr": {"url": format!("https://github.com/example-org/example-repo/pull/{pr}"),
            "number": pr, "title": TITLE, "author": "alice", "body": ""}, "as_of": null, "reviews": [], "comments": []}).to_string(), 1);
    }

    fn finish(&self, run: &Path, verdict: &str, findings: Vec<Value>, skip_reason: &str) {
        self.fetched(run);
        self.write(
            run,
            "findings.json",
            &findings_json(verdict, findings, skip_reason).to_string(),
            20,
        );
    }

    fn hold(&self, run: &Path, pid: Option<u32>) {
        let pid = pid.unwrap_or_else(|| {
            let h = self.w.holder("wooper-review");
            let id = h.id();
            self.holders.borrow_mut().push(h);
            id
        });
        let lock = self
            .w
            .state
            .join(format!("locks/example-org-example-repo-{}", pr_of(run)));
        self.w.hold(&lock, pid);
        fs::write(
            lock.join("run_id"),
            format!("{}\n", run.file_name().unwrap().to_string_lossy()),
        )
        .unwrap();
    }

    fn stopped(&self, ago: i64, pr: i64, id: &str) -> PathBuf {
        let run = self.run(ago, pr);
        self.fetched(&run);
        self.write(&run, "failure.txt", "the reason wooper review gave\n", 2);
        self.write(&run, "failure.json", &cause(id).to_string(), 2);
        run
    }

    fn waiting(&self, ago: i64, pr: i64, id: &str) -> PathBuf {
        let run = self.make_run(ago, pr, false, "");
        let name = run.file_name().unwrap().to_string_lossy().into_owned();
        fs::write(run.join("run.json"), json!({"kind": "first_review", "repo": "example-org/example-repo", "pr": pr,
            "head_sha": "h1", "base_ref": "master", "source": "github_request", "slack": null, "reason": "r",
            "run_id": name, "agent": "claude"}).to_string()).unwrap();
        fs::write(run.join("waiting.json"), cause(id).to_string()).unwrap();
        run
    }

    fn status(&self) -> Value {
        let out = self.command(&["status", "--reviews"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn reviews(&self) -> Value {
        self.status()["reviews"].clone()
    }

    /// What status lists for the run, given the fields that differ from a review that ended with a
    /// look_first verdict and no findings 20 minutes after it started and waits for the user.
    fn review(&self, run: &Path, fields: Value) -> Value {
        let (start, pr) = (started(run), pr_of(run));
        let mut r = json!({"run_id": run.file_name().unwrap().to_string_lossy(), "repo": "example-org/example-repo",
            "pr": pr, "title": TITLE, "author": "alice", "additions": 1, "deletions": 1, "changed_files": 1,
            "url": format!("https://github.com/example-org/example-repo/pull/{pr}"), "started_at": local(start),
            "ended_at": local(start + 20 * MIN), "outcome": "reviewed", "verdict": "look_first", "skipped": false,
            "findings": 0, "carried_drafts": 0, "safe_to_approve": false, "submitted": null, "needs_you": true, "cause": null,
            "head_sha": "h1", "pr_head_sha": null, "hold": null,
            "removed_by_user": false, "pr_state": null, "new_commits": null, "rebased": null, "follow_up": null,
            "rerun_queued_at": null, "rerun_runs_now": false, "rerun_requested": false, "rerun_forced": false,
            "rerun_start": null, "rerun_ahead": null, "rerun_words": null,
            "stack_words": null, "retry": null, "next_review": null, "not_reviewed_reason": null,
            "stack": null});
        // Past json!'s limit of keys in one object.
        r["nothing_to_review"] = Value::Null;
        r["provider"] = Value::Null;
        r["unposted"] = json!(false);
        r["progress"] = Value::Null;
        for (k, v) in fields.as_object().unwrap() {
            r[k] = v.clone();
        }
        // A review with findings, which give it a verdict, gives their approval reason, which
        // findings_json writes.
        if fields.get("verdict_reason").is_none() {
            r["verdict_reason"] = if r["verdict"].is_null() {
                Value::Null
            } else {
                json!("Ran the orders tests.")
            };
        }
        // A failed review with a run.json says whether a later round retries it; with no record and
        // nothing that lists the PR again, none does.
        if r["outcome"] == "failed" && r["head_sha"].is_string() && fields.get("retry").is_none() {
            r["retry"] = json!({"next_round": false, "head_sha": r["head_sha"], "failures": 0, "max_failures": 3});
        }
        r
    }

    fn shown(&self, run: &Path) -> Value {
        let out = self.command(&["show", &run.file_name().unwrap().to_string_lossy()]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut shown: Value = serde_json::from_slice(&out.stdout).unwrap();
        // These diffs are small, so show prints them whole and lists no files; commands.rs checks a
        // big one's. The stamp is the file's, which no test here fixes.
        let shown_object = shown.as_object_mut().unwrap();
        assert_eq!(shown_object.remove("diff_files"), Some(Value::Null));
        assert!(shown_object.remove("diff_stamp").is_some());
        shown
    }

    fn name(run: &Path) -> String {
        run.file_name().unwrap().to_string_lossy().into_owned()
    }
}

fn text(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn keys(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .map(|k| (k.to_string(), v[*k].clone()))
            .collect(),
    )
}

const REQUEST: &str = r#"{"commit_id": "h1", "event": "APPROVE", "body": "", "comments": []}"#;

#[test]
fn status_lists_the_reviews_of_the_last_30_days_newest_first() {
    let r = Reviews::new();
    let reviewed = r.run(HOUR, 12);
    r.finish(&reviewed, "look_first", vec![bug(), nit()], "");
    let submitted = r.run(3 * HOUR, 13);
    r.finish(&submitted, "approve_once_ci_passes", vec![nit()], "");
    r.write(
        &submitted,
        "submit.json",
        &format!(r#"{{"status": "posted", "request": {REQUEST}, "response": {{"id": 7001}}}}"#),
        30,
    );
    // A submit stopped while gh posted is not submitted.
    let posting = r.run(4 * HOUR, 19);
    r.finish(&posting, "approve_once_ci_passes", vec![nit()], "");
    r.write(
        &posting,
        "submit.json",
        &format!(r#"{{"status": "posting", "request": {REQUEST}}}"#),
        30,
    );
    let skipped = r.run(5 * HOUR, 14);
    r.finish(&skipped, "look_first", vec![], "Not small or mechanical.");
    let failed = r.run(7 * HOUR, 15);
    r.fetched(&failed);
    r.write(
        &failed,
        "findings.invalid.json",
        &json!({"findings": [bug()]}).to_string(),
        20,
    );
    r.write(
        &failed,
        "failure.txt",
        "the review run's findings.json does not fit the schema\n",
        21,
    );
    r.write(
        &failed,
        "failure.json",
        &cause("agent_no_findings").to_string(),
        21,
    );
    // A Devin review can pass its time limit after writing findings that fit.
    let timed_out = r.run(9 * HOUR, 18);
    r.finish(&timed_out, "look_first", vec![bug()], "");
    r.write(
        &timed_out,
        "failure.txt",
        "the review run passed its 45-minute limit\n",
        45,
    );
    r.write(
        &timed_out,
        "failure.json",
        &cause("time_limit").to_string(),
        45,
    );
    let month = r.run(29 * 24 * HOUR, 16);
    r.finish(&month, "look_first", vec![], "");
    r.finish(&r.run(31 * 24 * HOUR, 17), "look_first", vec![], "");
    assert_eq!(
        r.reviews(),
        json!([
            r.review(&reviewed, json!({"findings": 2})),
            r.review(&submitted, json!({"verdict": "approve_once_ci_passes", "findings": 1, "safe_to_approve": true,
                "needs_you": false, "submitted": {"event": "APPROVE", "at": local(started(&submitted) + 30 * MIN)}})),
            r.review(&posting, json!({"verdict": "approve_once_ci_passes", "findings": 1, "safe_to_approve": true})),
            r.review(&skipped, json!({"skipped": true, "needs_you": false, "not_reviewed_reason": "Not small or mechanical."})),
            r.review(&failed, json!({"outcome": "failed", "verdict": null, "cause": cause("agent_no_findings"),
                "ended_at": local(started(&failed) + 21 * MIN)})),
            r.review(&timed_out, json!({"outcome": "failed", "findings": 1, "cause": cause("time_limit"),
                "ended_at": local(started(&timed_out) + 45 * MIN)})),
            r.review(&month, json!({})),
        ])
    );
}

#[test]
fn status_leaves_its_reviews_to_show_versions_and_names_the_reviews_a_cause_holds_back() {
    let r = Reviews::new();
    let name = |run: &Path| run.file_name().unwrap().to_string_lossy().into_owned();
    // PR 12's reviews: one older than status's 30 days, which show --versions still numbers, and two
    // since.
    let old = r.run(40 * 24 * HOUR, 12);
    r.finish(&old, "look_first", vec![], "");
    let earlier = r.run(5 * HOUR, 12);
    r.finish(&earlier, "look_first", vec![bug()], "");
    let newest = r.run(HOUR, 12);
    r.finish(&newest, "approve_once_ci_passes", vec![], "");
    // PR 13 waits at a cause that stops every review; PR 14 failed at it, but the user removed it.
    let waits = r.waiting(2 * HOUR, 13, "docker_unavailable");
    let removed = r.stopped(3 * HOUR, 14, "docker_unavailable");
    remove(&removed);
    // Through r.command, as r.status() runs, which sets the time zone its times are in.
    let plain: Value = serde_json::from_slice(&r.command(&["status"]).stdout).unwrap();
    let mut full = r.status();
    let reviews = full.as_object_mut().unwrap().remove("reviews").unwrap();
    // Without --reviews the status is the same but for the reviews, which the page reads elsewhere.
    assert_eq!(plain, full);
    let at_cause: Vec<&Value> = plain["cause_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|review| &review["run_id"])
        .collect();
    assert_eq!(at_cause, [&json!(name(&waits))]);
    // Every review of the PR, newest first, each as status --reviews gives it but with no stack.
    let shown: Value =
        serde_json::from_slice(&r.command(&["show", &name(&earlier), "--versions"]).stdout)
            .unwrap();
    let ids: Vec<&Value> = shown["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|review| &review["run_id"])
        .collect();
    assert_eq!(
        ids,
        [
            &json!(name(&newest)),
            &json!(name(&earlier)),
            &json!(name(&old))
        ]
    );
    for version in shown["versions"].as_array().unwrap() {
        let listed = reviews
            .as_array()
            .unwrap()
            .iter()
            .find(|review| review["run_id"] == version["run_id"]);
        match listed {
            Some(listed) => {
                let mut listed = listed.clone();
                listed["stack"] = Value::Null;
                assert_eq!(*version, listed);
            }
            None => assert_eq!(version["run_id"], json!(name(&old))),
        }
    }
}

#[test]
fn status_lists_each_prs_newest_review_as_an_item_of_status_format_2() {
    let r = Reviews::new();
    let ready = r.run(HOUR, 12);
    r.finish(&ready, "approve_once_ci_passes", vec![nit()], "");
    // An older run of the same PR, which the newer one supersedes, lists as no item.
    r.finish(&r.run(5 * HOUR, 12), "look_first", vec![bug()], "");
    let look = r.run(2 * HOUR, 13);
    r.finish(&look, "look_first", vec![], "");
    let failed = r.stopped(3 * HOUR, 14, "time_limit");
    let submitted = r.run(4 * HOUR, 17);
    r.finish(&submitted, "approve_once_ci_passes", vec![nit()], "");
    r.write(
        &submitted,
        "submit.json",
        &format!(r#"{{"status": "posted", "request": {REQUEST}, "response": {{"id": 7001}}}}"#),
        30,
    );
    let removed = r.run(6 * HOUR, 18);
    r.finish(&removed, "look_first", vec![], "");
    remove(&removed);
    let reviewing = r.run(10 * MIN, 15);
    r.fetched(&reviewing);
    r.hold(&reviewing, None);
    // A review that waits read no github.json yet, so its title is its PR.
    let waits = r.waiting(30 * MIN, 16, "docker_unavailable");
    let status = r.status();
    let ids: Vec<(Value, Value, Value)> = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["id"].clone(), i["group"].clone(), i["dot"].clone()))
        .collect();
    let want: Vec<(Value, Value, Value)> = [
        (&reviewing, "reviewing", "running"),
        (&waits, "waiting", "idle"),
        (&ready, "ready", "success"),
        (&look, "look", "attention"),
        (&failed, "failed", "error"),
        // Finished items come after the current ones.
        (&submitted, "done", "idle"),
    ]
    .iter()
    .map(|(run, g, d)| (json!(Reviews::name(run)), json!(g), json!(d)))
    .collect();
    assert_eq!(ids, want);
    let items = status["items"].as_array().unwrap();
    assert_eq!(items[0]["actions"], json!(["park"]));
    assert_eq!(items[1]["title"], "example-org/example-repo#16");
    assert_eq!(
        items[1]["detail"],
        "example-repo#16 · waiting · Docker isn't running"
    );
    assert_eq!(items[2]["detail"], "example-repo#12 · @alice · 1 finding");
    assert_eq!(
        items[2]["actions"],
        json!(["rerun", "park", "done", "remove"])
    );
    assert_eq!(
        items[2]["route"],
        format!("/reviews/{}", Reviews::name(&ready))
    );
    assert_eq!(items[2]["updated_at"], local(started(&ready) + 20 * MIN));
    assert_eq!(items[3]["detail"], "example-repo#13 · @alice · no findings");
    assert_eq!(
        items[4]["detail"],
        "example-repo#14 · @alice · The review ran past its time limit · won't retry on its own"
    );
    assert_eq!(items[4]["updated_at"], local(started(&failed) + 2 * MIN));
    assert_eq!(items[5]["actions"], json!(["rerun", "remove"]));
    assert!(
        items[5]["detail"]
            .as_str()
            .unwrap()
            .starts_with("example-repo#17 · @alice · approved ")
    );
    assert_eq!(status["truncated"], false);
    assert_eq!(
        status["blockers"],
        json!([{"id": "docker_unavailable", "title": "Docker isn't running", "dot": "error",
                "route": "/causes/docker_unavailable", "action": "check"}])
    );
    assert_eq!(
        status["agent"],
        json!({"words": "Can't review · Docker isn't running", "dot": "error"})
    );
}

#[test]
fn a_review_runs_while_a_live_review_holds_its_prs_lock_for_it() {
    let r = Reviews::new();
    let earlier = r.run(2 * HOUR, 12);
    r.finish(&earlier, "look_first", vec![], "");
    // A Devin review writes findings.json itself, so its findings do not count yet.
    let current = r.run(30 * MIN, 12);
    r.fetched(&current);
    r.write(
        &current,
        "findings.json",
        &findings_json("look_first", vec![bug()], "").to_string(),
        25,
    );
    r.hold(&current, None);
    // review takes the lock before it makes the run directory, and writes run.json after it fetches.
    let fetching = r.make_run(MIN, 20, false, "");
    r.hold(&fetching, None);
    // A review killed with kill -9 leaves its lock, whose process is gone, and no failure.txt.
    let mut gone = std::process::Command::new("true").spawn_locked().unwrap();
    gone.wait().unwrap();
    let killed = r.run(3 * HOUR, 21);
    r.fetched(&killed);
    r.hold(&killed, Some(gone.id()));
    let running =
        json!({"outcome": "running", "ended_at": null, "verdict": null, "needs_you": false});
    let mut fetching_fields = running.clone();
    for k in [
        "repo",
        "url",
        "title",
        "author",
        "head_sha",
        "additions",
        "deletions",
        "changed_files",
    ] {
        fetching_fields[k] = Value::Null;
    }
    assert_eq!(
        r.reviews(),
        json!([
            r.review(&fetching, fetching_fields),
            r.review(&current, running),
            // The run the lock names is newer, so the earlier run of its PR no longer needs the user.
            r.review(&earlier, json!({"needs_you": false})),
            r.review(&killed, json!({"outcome": "failed", "verdict": null, "ended_at": null, "cause": cause("unknown")})),
        ])
    );
}

#[test]
fn a_lock_whose_process_is_now_another_program_is_stale() {
    let r = Reviews::new();
    let reused = r.run(3 * HOUR, 12);
    r.fetched(&reused);
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn_locked()
        .unwrap();
    r.hold(&reused, Some(other.id()));
    let reviews = r.reviews();
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(
        reviews,
        json!([r.review(&reused, json!({"outcome": "failed", "verdict": null, "ended_at": null, "cause": cause("unknown")}))])
    );
}

#[test]
fn a_newer_run_of_a_pr_supersedes_its_older_runs() {
    let r = Reviews::new();
    let older = r.run(5 * HOUR, 12);
    r.finish(&older, "look_first", vec![bug()], "");
    let newer = r.run(HOUR, 12);
    r.finish(&newer, "look_first", vec![], "");
    // The same number in another repo is another PR.
    let elsewhere = r.make_run(3 * HOUR, 12, true, "sample-org/plain-repo");
    r.finish(&elsewhere, "look_first", vec![], "");
    // A newer run supersedes a failed one too, from the time it starts.
    let failed = r.run(6 * HOUR, 13);
    r.fetched(&failed);
    r.write(
        &failed,
        "failure.txt",
        "the review run passed its 45-minute limit\n",
        45,
    );
    r.write(
        &failed,
        "failure.json",
        &cause("time_limit").to_string(),
        45,
    );
    let running = r.run(10 * MIN, 13);
    r.fetched(&running);
    r.hold(&running, None);
    assert_eq!(
        r.reviews(),
        json!([
            r.review(&running, json!({"outcome": "running", "ended_at": null, "verdict": null, "needs_you": false})),
            r.review(&newer, json!({})),
            r.review(&elsewhere, json!({"repo": "sample-org/plain-repo", "url": "https://github.com/sample-org/plain-repo/pull/12"})),
            r.review(&older, json!({"findings": 1, "needs_you": false})),
            r.review(&failed, json!({"outcome": "failed", "verdict": null, "needs_you": false, "cause": cause("time_limit"),
                "ended_at": local(started(&failed) + 45 * MIN)})),
        ])
    );
}

#[test]
fn a_run_directory_wooper_cannot_read_lists_as_a_failed_review() {
    let r = Reviews::new();
    let mut unreadable = vec![];
    for (hours, run_json) in [
        (1, None),
        (2, Some("")),
        (3, Some(r#"{"repo": "example-org/exa"#)),
    ] {
        let run = r.make_run(hours * HOUR, 30 + hours, false, "");
        if let Some(text) = run_json {
            fs::write(run.join("run.json"), text).unwrap();
        }
        r.write(
            &run,
            "failure.txt",
            "the review stopped at an unexpected error\n",
            1,
        );
        unreadable.push(run);
    }
    let empty = r.run(4 * HOUR, 40);
    r.fetched(&empty);
    r.write(&empty, "findings.json", "", 20);
    r.write(
        &empty,
        "failure.txt",
        "the review run exited 0 without findings; see its stderr.log\n",
        21,
    );
    r.write(
        &empty,
        "failure.json",
        &cause("agent_no_findings").to_string(),
        21,
    );
    // A Devin review killed while it wrote findings.json left one that does not fit.
    let unfit = r.run(5 * HOUR, 41);
    r.fetched(&unfit);
    r.write(
        &unfit,
        "findings.json",
        &json!({"findings": [bug()]}).to_string(),
        20,
    );
    // Finder's .DS_Store, and a folder not named as review names runs, are not runs.
    fs::write(r.w.state.join("runs/.DS_Store"), "").unwrap();
    fs::create_dir(r.w.state.join("runs/notes")).unwrap();
    let mut want: Vec<Value> = unreadable
        .iter()
        .map(|run| {
            r.review(run, json!({"outcome": "failed", "verdict": null, "repo": null, "url": null, "title": null,
                "author": null, "cause": cause("unknown"), "head_sha": null, "ended_at": local(started(run) + MIN),
                "additions": null, "deletions": null, "changed_files": null}))
        })
        .collect();
    want.push(r.review(
        &empty,
        json!({"outcome": "failed", "verdict": null, "cause": cause("agent_no_findings"),
        "ended_at": local(started(&empty) + 21 * MIN)}),
    ));
    want.push(r.review(
        &unfit,
        json!({"outcome": "failed", "verdict": null, "cause": cause("unknown")}),
    ));
    assert_eq!(r.reviews(), Value::Array(want));
}

/// A submit that pushed its fixes and then failed to post the review leaves submit.json saying
/// posting, with the fixes, so no second submit pushes them again. The review still waits on the
/// user, who posts it on GitHub by hand and marks it done, but it can't be approved from Wooper, so
/// it is in Needs a look whatever its verdict, and its row says why.
#[test]
fn a_review_whose_fixes_pushed_but_whose_post_failed_waits_in_needs_a_look_and_says_so() {
    let r = Reviews::new();
    let stuck = r.run(HOUR, 12);
    r.finish(&stuck, "approve_once_ci_passes", vec![nit()], "");
    r.write(
        &stuck,
        "submit.json",
        &format!(
            r#"{{"status": "posting", "request": {REQUEST}, "fixes": {{"head": "h2", "commits": []}}, "error": "gh: Unprocessable Entity (HTTP 422)"}}"#
        ),
        30,
    );
    let status = r.status();
    let record = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["run_id"] == json!(Reviews::name(&stuck)))
        .cloned()
        .unwrap();
    assert_eq!(
        record,
        r.review(&stuck, json!({"verdict": "approve_once_ci_passes", "findings": 1, "safe_to_approve": true, "unposted": true}))
    );
    let item = item_of(&status, &stuck).unwrap();
    assert_eq!(
        (&item["group"], &item["dot"], &item["detail"]),
        (
            &json!("look"),
            &json!("attention"),
            &json!("example-repo#12 · @alice · fixes pushed, review not posted")
        )
    );
    assert_eq!(item["actions"], json!(["rerun", "park", "done", "remove"]));
    let listed = r.listed(&[]);
    assert_eq!(
        listed_groups(&listed),
        [json!([Reviews::name(&stuck), "look"])]
    );
    // Marking it done, once the user posted it by hand, finishes it as a posted review is.
    let out = r.command(&["done", &Reviews::name(&stuck)]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let item = item_of(&r.status(), &stuck).unwrap();
    assert_eq!(item["group"], "done");
    assert_eq!(item["detail"], "example-repo#12 · @alice · not submitted");
}

#[test]
fn status_and_show_take_the_title_and_author_from_github_json() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![], "");
    let mut unread = vec![];
    for (hours, github) in [
        (2, None),
        (3, Some(r#"{"pr": {"title": "Return 4"#.to_string())),
        (4, Some(json!({"reviews": [], "comments": []}).to_string())),
        (5, Some(json!({"pr": TITLE}).to_string())),
        (
            6,
            Some(json!({"pr": {"title": 422, "author": {"login": "alice"}}}).to_string()),
        ),
    ] {
        let other = r.run(hours * HOUR, 20 + hours);
        if let Some(github) = github {
            r.write(&other, "github.json", &github, 1);
        }
        r.write(
            &other,
            "findings.json",
            &findings_json("look_first", vec![], "").to_string(),
            20,
        );
        unread.push(other);
    }
    let mut want = vec![r.review(&run, json!({}))];
    want.extend(
        unread
            .iter()
            .map(|o| r.review(o, json!({"title": null, "author": null, "additions": null, "deletions": null, "changed_files": null}))),
    );
    assert_eq!(r.reviews(), Value::Array(want));
    let shown = r.shown(&run);
    assert_eq!(
        (shown["title"].clone(), shown["author"].clone()),
        (json!(TITLE), json!("alice"))
    );
    for other in &unread {
        let shown = r.shown(other);
        assert_eq!(
            (shown["title"].clone(), shown["author"].clone()),
            (Value::Null, Value::Null)
        );
    }
}

#[test]
fn status_and_reviews_give_each_reviews_size_as_its_diff_patch_counts_it() {
    let r = Reviews::new();
    // Two files with lines, one in two hunks, a "no newline" marker, and a binary file.
    let patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@\n keep\n-old\n+new\n+more\n keep\n@@ -10 +11 @@\n-x\n+y\n\\ No newline at end of file\n\
        diff --git a/b.md b/b.md\nnew file mode 100644\n--- /dev/null\n+++ b/b.md\n@@ -0,0 +1,2 @@\n+one\n++two\n\
        diff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n";
    let sized = r.run(HOUR, 12);
    r.finish(&sized, "look_first", vec![], "");
    r.write(&sized, "diff.patch", patch, 1);
    // A run that stopped before it fetched has no size.
    let unfetched = r.run(2 * HOUR, 13);
    r.write(&unfetched, "failure.txt", "fetch failed\n", 1);
    let size = |v: &Value| {
        (
            v["additions"].clone(),
            v["deletions"].clone(),
            v["changed_files"].clone(),
        )
    };
    let status = r.reviews();
    assert_eq!(size(&status[0]), (json!(5), json!(2), json!(3)));
    assert_eq!(size(&status[1]), (Value::Null, Value::Null, Value::Null));
    let listed: Value = serde_json::from_slice(&r.command(&["reviews"]).stdout).unwrap();
    let of = |pr: i64| {
        listed["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["pr"] == pr)
            .cloned()
            .unwrap()
    };
    assert_eq!(size(&of(12)), (json!(5), json!(2), json!(3)));
    assert_eq!(size(&of(13)), (Value::Null, Value::Null, Value::Null));
}

#[test]
fn status_and_show_name_what_stopped_each_failed_review_and_why_one_waits() {
    let r = Reviews::new();
    let saved = r.stopped(HOUR, 12, "docker_unavailable");
    // A review without failure.json, as after a kill -9, or with one cut short, is unknown.
    let older = r.run(2 * HOUR, 22);
    r.fetched(&older);
    r.write(
        &older,
        "failure.txt",
        "/Users/sam/.config/wooper/setup.sh failed\n",
        2,
    );
    let cut = r.run(10 * HOUR, 30);
    r.fetched(&cut);
    r.write(&cut, "failure.txt", "/config/setup.sh failed\n", 2);
    r.write(&cut, "failure.json", r#"{"id": "docker_unav"#, 2);
    let waits = r.waiting(30 * MIN, 13, "docker_unavailable");
    let causes: Vec<(Value, Value)> = r
        .reviews()
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["run_id"].clone(), v["cause"].clone()))
        .collect();
    assert!(causes.contains(&(json!(Reviews::name(&saved)), cause("docker_unavailable"))));
    assert!(causes.contains(&(json!(Reviews::name(&older)), cause("unknown"))));
    assert!(causes.contains(&(json!(Reviews::name(&cut)), cause("unknown"))));
    assert!(causes.contains(&(json!(Reviews::name(&waits)), cause("docker_unavailable"))));
    assert_eq!(r.shown(&saved)["cause"], cause("docker_unavailable"));
    // It has no findings, drafts, or diff yet, since its review has not fetched the merge base.
    let shown = r.shown(&waits);
    assert_eq!(
        keys(
            &shown,
            &[
                "outcome",
                "findings",
                "drafts",
                "diff",
                "failure",
                "cause",
                "head_sha",
                "co_change"
            ]
        ),
        json!({"outcome": "waiting", "findings": null, "drafts": null, "diff": null, "failure": null,
               "cause": cause("docker_unavailable"), "head_sha": "h1", "co_change": []})
    );
    let waiting_review = r
        .reviews()
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["run_id"] == json!(Reviews::name(&waits)))
        .cloned()
        .unwrap();
    assert_eq!(waiting_review["outcome"], "waiting");
    assert_eq!(waiting_review["needs_you"], false);
}

#[test]
fn wooper_is_blocked_by_a_failure_that_stops_every_review_until_a_review_does_not_stop_there() {
    let r = Reviews::new();
    assert!(r.status()["blocked"].is_null());
    r.finish(&r.run(9 * HOUR, 11), "look_first", vec![], "");
    assert!(r.status()["blocked"].is_null());
    let first = r.stopped(8 * HOUR, 12, "docker_unavailable");
    let since = local(started(&first) + 2 * MIN);
    let blocked = |id: &str, since: &str, waiting: i64| {
        let mut b = cause(id);
        b["since"] = json!(since);
        b["waiting"] = json!(waiting);
        b
    };
    assert_eq!(
        r.status()["blocked"],
        blocked("docker_unavailable", &since, 0)
    );
    // The rest of its round waits, the next round's review stops there again, and a review runs now.
    let waits = [
        r.waiting(8 * HOUR - 3 * MIN, 13, "docker_unavailable"),
        r.waiting(8 * HOUR - 4 * MIN, 14, "docker_unavailable"),
    ];
    r.stopped(7 * HOUR, 12, "docker_unavailable");
    r.hold(&r.run(5 * MIN, 15), None);
    assert_eq!(
        r.status()["blocked"],
        blocked("docker_unavailable", &since, 2)
    );
    // A removed or parked review no longer counts as waiting.
    let _ = &waits;
    // A review that stops at a cause of its PR's own got past the setup script.
    r.stopped(6 * HOUR, 16, "time_limit");
    assert!(r.status()["blocked"].is_null());
    let setup = r.stopped(5 * HOUR, 17, "setup_failed");
    assert_eq!(
        r.status()["blocked"],
        blocked("setup_failed", &local(started(&setup) + 2 * MIN), 2)
    );
    r.finish(&r.run(4 * HOUR, 18), "look_first", vec![], "");
    assert!(r.status()["blocked"].is_null());
}

#[test]
fn a_removed_or_parked_review_that_waits_no_longer_counts_as_waiting() {
    let r = Reviews::new();
    let failed = r.stopped(2 * HOUR, 12, "docker_unavailable");
    let waits = [
        r.waiting(2 * HOUR - 3 * MIN, 13, "docker_unavailable"),
        r.waiting(2 * HOUR - 4 * MIN, 14, "docker_unavailable"),
    ];
    let mut blocked = cause("docker_unavailable");
    blocked["since"] = json!(local(started(&failed) + 2 * MIN));
    blocked["waiting"] = json!(2);
    assert_eq!(r.status()["blocked"], blocked);
    assert!(
        r.command(&["remove", &Reviews::name(&waits[0])])
            .status
            .success()
    );
    blocked["waiting"] = json!(1);
    assert_eq!(r.status()["blocked"], blocked);
    assert!(
        r.command(&["park", &Reviews::name(&waits[1])])
            .status
            .success()
    );
    blocked["waiting"] = json!(0);
    assert_eq!(r.status()["blocked"], blocked);
}

#[test]
fn status_gives_the_head_each_review_read_and_the_newest_head_wooper_knows_of_its_pr() {
    let r = Reviews::new();
    let record = |pr: i64, head: &str, at: i64, status: &str| {
        let path = r.w.state.join(format!(
            "prs/example-org-example-repo-{pr}/{head}.first_review.json"
        ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let started_at = Timestamp::from_second(at).unwrap().to_string();
        fs::write(
            path,
            json!({"status": status, "failures": 0, "started_at": started_at}).to_string(),
        )
        .unwrap();
    };
    let mut runs = std::collections::BTreeMap::new();
    for pr in [11, 12, 13, 14, 15] {
        let run = r.run((pr - 10) * HOUR, pr);
        r.finish(&run, "look_first", vec![], "");
        if pr != 15 {
            record(pr, "h1", started(&run), "done");
        }
        runs.insert(pr, run);
    }
    let stopped = r.make_run(6 * HOUR, 16, false, "");
    r.write(
        &stopped,
        "failure.txt",
        "the review stopped at an unexpected error\n",
        1,
    );
    // Half an hour ago the latest poll saw PR 11 at h2 and PR 13 still at h1, and listed a Slack ask for
    // PR 14 at h4; then rerun queued PR 13 at h3, and submit found PR 12 at h5.
    let poll = r.w.state.join("poll");
    fs::create_dir_all(&poll).unwrap();
    fs::write(poll.join("github.json"), json!([
        {"repository": {"nameWithOwner": "example-org/example-repo"}, "number": 11, "headRefOid": "h2"},
        {"repository": {"nameWithOwner": "example-org/example-repo"}, "number": 13, "headRefOid": "h1"}]).to_string()).unwrap();
    fs::write(
        poll.join("20310727T020000Z.json"),
        json!({"items": [
        {"repo": "example-org/example-repo", "pr": 14, "head_sha": "h4", "kind": "first_review"}]})
        .to_string(),
    )
    .unwrap();
    let half_hour_ago = SystemTime::UNIX_EPOCH + Duration::from_secs((r.now - 30 * MIN) as u64);
    for name in ["github.json", "20310727T020000Z.json"] {
        fs::File::options()
            .write(true)
            .open(poll.join(name))
            .unwrap()
            .set_modified(half_hour_ago)
            .unwrap();
    }
    record(13, "h3", r.now - 10 * MIN, "retry");
    fs::create_dir_all(r.w.state.join("rechecks")).unwrap();
    fs::write(r.w.state.join("rechecks/example-org-example-repo-12.json"),
        json!({"repo": "example-org/example-repo", "pr": 12, "head_sha": "h5", "kind": "first_review"}).to_string()).unwrap();
    let got: Vec<Value> = r
        .reviews()
        .as_array()
        .unwrap()
        .iter()
        .map(|v| json!([v["pr"], v["head_sha"], v["pr_head_sha"]]))
        .collect();
    assert_eq!(
        got,
        vec![
            json!([11, "h1", "h2"]),
            json!([12, "h1", "h5"]),
            json!([13, "h1", "h3"]),
            json!([14, "h1", "h4"]),
            json!([15, "h1", null]),
            json!([16, null, null])
        ]
    );
    assert_eq!(r.shown(&runs[&11])["head_sha"], "h1");
    assert!(r.shown(&stopped)["head_sha"].is_null());
}

#[test]
fn status_and_show_call_a_review_safe_to_approve_only_once_it_is_reviewed() {
    let r = Reviews::new();
    let safe = r.run(HOUR, 12);
    r.finish(&safe, "approve_once_ci_passes", vec![nit()], "");
    let look_first = r.run(2 * HOUR, 13);
    r.finish(&look_first, "look_first", vec![nit()], "");
    let running = r.run(10 * MIN, 14);
    r.finish(&running, "approve_once_ci_passes", vec![nit()], "");
    r.hold(&running, None);
    let timed_out = r.run(3 * HOUR, 15);
    r.finish(&timed_out, "approve_once_ci_passes", vec![nit()], "");
    r.write(
        &timed_out,
        "failure.txt",
        "the review run passed its 45-minute limit\n",
        45,
    );
    let waits = r.waiting(4 * HOUR, 16, "docker_unavailable");
    let unreadable = r.make_run(5 * HOUR, 17, false, "");
    r.write(
        &unreadable,
        "failure.txt",
        "the review stopped at an unexpected error\n",
        1,
    );
    let expected: Vec<(String, bool)> = [
        (&safe, true),
        (&look_first, false),
        (&running, false),
        (&timed_out, false),
        (&waits, false),
        (&unreadable, false),
    ]
    .iter()
    .map(|(run, s)| (Reviews::name(run), *s))
    .collect();
    let listed = r.reviews();
    for (id, safe) in &expected {
        let review = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["run_id"] == json!(id))
            .unwrap();
        assert_eq!(review["safe_to_approve"], json!(safe), "{id}");
        assert_eq!(
            r.shown(&r.w.state.join("runs").join(id))["safe_to_approve"],
            json!(safe),
            "{id}"
        );
    }
}

#[test]
fn show_prints_a_finished_review() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    // The nit sits on line 9 of README.md, which the diff leaves alone, so its drafts leave it out.
    let mut far = nit();
    far["line"] = json!(9);
    r.finish(&run, "look_first", vec![bug(), far.clone()], "");
    let shown = r.shown(&run);
    let findings = vec![shown_finding(bug(), true), shown_finding(far, false)];
    // Past json!'s limit of keys in one object, as in wooper show itself.
    let mut rest = shown.clone();
    assert_eq!(
        rest.as_object_mut().unwrap().remove("captures"),
        Some(json!([]))
    );
    assert_eq!(
        rest.as_object_mut().unwrap().remove("fixes"),
        Some(json!({"jobs": [], "comments": {}}))
    );
    // Past json!'s limit of keys in one object.
    for (key, value) in [
        ("own_pr", json!(false)),
        ("unposted", Value::Null),
        ("chats", json!([])),
        // A new Ask conversation starts on [jobs] ask's AI, Claude Code, at its ask model.
        (
            "next_choice",
            json!({"ai": "claude", "model": "review-model", "effort": "medium"}),
        ),
        (
            "ask_models",
            json!({"claude": "review-model", "devin": "devin-review-model"}),
        ),
    ] {
        assert_eq!(rest.as_object_mut().unwrap().remove(key), Some(value));
    }
    assert_eq!(
        rest,
        json!({"run_id": Reviews::name(&run), "run": read_json(&run.join("run.json")), "title": TITLE, "author": "alice",
            "outcome": "reviewed", "nothing_to_review": null, "findings": findings_json("look_first", findings, ""),
            "safe_to_approve": false, "drafts": {"event": "COMMENT", "message": "", "findings": {"1": {"included": true}}},
            "diff": DIFF, "failure": null, "failure_log": null, "submitted": null, "cause": null, "head_sha": "h1",
            "rebased": null, "hold": null, "removed_by_user": false, "overview": null, "overview_problems": [],
            "overview_dropped": null, "dropped_problems": [], "commits_since_review": null, "since_impact": null, "co_change": [], "connections": null, "test_gaps": null, "examples": null, "places_patch": null, "code_explains": [],
            "description": "", "description_html": null, "description_images": [], "pr_details": null, "stack": null, "follow_up": null, "sessions": null})
    );
    let drafts: Value =
        serde_json::from_slice(&r.command(&["draft", &Reviews::name(&run)]).stdout).unwrap();
    assert_eq!(drafts, shown["drafts"]);
}

#[test]
fn show_prints_a_review_that_failed_stopped_early_or_still_runs() {
    let r = Reviews::new();
    let mut nothing = json!({"nothing_to_review": null, "findings": null, "safe_to_approve": false, "drafts": null, "failure_log": null, "captures": [], "fixes": {"jobs": [], "comments": {}}, "submitted": null, "rebased": null,
        "overview": null, "overview_problems": [], "overview_dropped": null, "dropped_problems": [], "commits_since_review": null, "since_impact": null, "co_change": [], "connections": null,
        "test_gaps": null, "examples": null, "places_patch": null, "code_explains": [], "description": "", "description_html": null, "description_images": [], "pr_details": null, "stack": null, "follow_up": null, "sessions": null, "activity": [], "setup_tail": null});
    // Past json!'s limit of keys in one object.
    nothing["own_pr"] = json!(false);
    nothing["unposted"] = Value::Null;
    nothing["chats"] = json!([]);
    nothing["next_choice"] = json!({"ai": "claude", "model": "review-model", "effort": "medium"});
    nothing["ask_models"] = json!({"claude": "review-model", "devin": "devin-review-model"});
    let with = |extra: Value| {
        let mut v = nothing.clone();
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let failed = r.run(HOUR, 12);
    r.fetched(&failed);
    let reason = format!(
        "the review run passed its 45-minute limit; see {}/stderr.log\n",
        failed.display()
    );
    r.write(&failed, "failure.txt", &reason, 45);
    r.write(
        &failed,
        "failure.json",
        &cause("time_limit").to_string(),
        45,
    );
    assert_eq!(
        r.shown(&failed),
        with(
            json!({"run_id": Reviews::name(&failed), "run": read_json(&failed.join("run.json")),
        "title": TITLE, "author": "alice", "outcome": "failed", "diff": DIFF, "failure": reason,
        "cause": cause("time_limit"), "head_sha": "h1", "hold": null, "removed_by_user": false})
        )
    );
    // A Devin review that wrote findings that fit before its time limit has them and drafts, though it failed.
    r.write(
        &failed,
        "findings.json",
        &findings_json("look_first", vec![bug()], "").to_string(),
        40,
    );
    assert_eq!(
        keys(
            &r.shown(&failed),
            &["outcome", "findings", "drafts", "failure"]
        ),
        json!({"outcome": "failed", "findings": findings_json("look_first", vec![shown_finding(bug(), true)], ""),
               "drafts": {"event": "COMMENT", "message": "", "findings": {"1": {"included": true}}}, "failure": reason})
    );
    let stopped = r.make_run(2 * HOUR, 13, false, "");
    r.write(
        &stopped,
        "failure.txt",
        "the review stopped at an unexpected error\n",
        1,
    );
    assert_eq!(
        r.shown(&stopped),
        with(
            json!({"run_id": Reviews::name(&stopped), "run": null, "title": null,
        "author": null, "outcome": "failed", "diff": null, "failure": "the review stopped at an unexpected error\n",
        "cause": cause("unknown"), "head_sha": null, "hold": null, "removed_by_user": false,
        "description": null})
        )
    );
    // A Devin review that is still running may still change its findings.json, so it shows none yet.
    let running = r.run(5 * MIN, 14);
    r.fetched(&running);
    r.write(
        &running,
        "findings.json",
        &findings_json("look_first", vec![bug()], "").to_string(),
        4,
    );
    r.hold(&running, None);
    assert_eq!(
        r.shown(&running),
        with(
            json!({"run_id": Reviews::name(&running), "run": read_json(&running.join("run.json")),
        "title": TITLE, "author": "alice", "outcome": "running", "diff": DIFF, "failure": null, "cause": null,
        "head_sha": "h1", "hold": null, "removed_by_user": false})
        )
    );
}

#[test]
fn show_gives_the_overview_connections_test_gaps_examples_and_places_patch_once_the_review_ended() {
    let r = Reviews::new();
    let kept = json!({"verdict_reason": "Only a word changes.",
        "places": [], "flow": null, "checked": ["Read the diff."], "not_checked": [],
        "layers": [{"id": "l1", "title": "README", "intent": "The flag's new name.", "read_hint": "read",
                    "ranges": [{"path": "README.md", "start_line": 3, "end_line": 3}]}]});
    let graph = json!({"nodes": [], "edges": [], "limits": ["one level"]});
    let gaps = json!({"measured": true, "lines": []});
    let examples = json!({"functions": [], "rows": []});
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![], "");
    r.write(&run, "overview.json", &kept.to_string(), 19);
    r.write(&run, "connections.json", &graph.to_string(), 19);
    r.write(&run, "test_gaps.json", &gaps.to_string(), 1);
    r.write(&run, "examples.json", &examples.to_string(), 19);
    r.write(&run, "places.patch", DIFF, 19);
    assert_eq!(
        keys(
            &r.shown(&run),
            &[
                "overview",
                "connections",
                "test_gaps",
                "examples",
                "places_patch"
            ]
        ),
        json!({"overview": kept, "connections": graph, "test_gaps": gaps, "examples": examples, "places_patch": DIFF})
    );
    // A connections.json that is not JSON shows none.
    r.write(&run, "connections.json", r#"{"nodes": ["#, 19);
    assert!(r.shown(&run)["connections"].is_null());
    // An overview.json with a bad part, as an interrupted review can leave, comes without that part,
    // with what Wooper left out or trimmed and why; one without a top-level field or that is not JSON
    // is no overview, with why; one that keeps every rule still comes, though the review failed.
    let interrupted = r.stopped(2 * HOUR, 13, "unknown");
    let mut bad_place = kept.clone();
    bad_place["places"] = json!([{"id": "p1", "title": "The old name", "does": "d", "risk": "r", "check": "c",
        "evidence": {"kind": "read", "detail": "Read the README."}, "path": "README.md", "start_line": 7, "end_line": 9}]);
    let mut no_layers = kept.clone();
    no_layers.as_object_mut().unwrap().remove("layers");
    for (content, shown, problems, dropped) in [
        (
            bad_place.to_string(),
            kept.clone(),
            json!([{"action": "left out", "item": "place", "at": "places[0]", "title": "The old name",
                    "reason": "its lines 7–9 of README.md are outside every change the diff shows in that file"}]),
            Value::Null,
        ),
        (
            no_layers.to_string(),
            Value::Null,
            json!([]),
            json!("overview lacks layers"),
        ),
        (kept.to_string(), kept.clone(), json!([]), Value::Null),
    ] {
        r.write(&interrupted, "overview.json", &content, 1);
        assert_eq!(
            keys(
                &r.shown(&interrupted),
                &[
                    "outcome",
                    "overview",
                    "overview_problems",
                    "overview_dropped"
                ]
            ),
            json!({"outcome": "failed", "overview": shown, "overview_problems": problems, "overview_dropped": dropped})
        );
    }
    r.write(&interrupted, "overview.json", r#"{"summary": "Renames"#, 1);
    assert!(
        r.shown(&interrupted)["overview_dropped"]
            .as_str()
            .unwrap()
            .starts_with("overview.json is not JSON: ")
    );
    // A review from before Wooper kept the rest of an overview moved one with a bad place aside
    // whole; Wooper checks it again by today's rules and shows the rest.
    let older = r.stopped(3 * HOUR, 15, "unknown");
    r.write(
        &older,
        "overview.invalid.json",
        &json!({"reason": "overview.places[0], lines 7 to 9 of README.md, is not inside one hunk of the diff",
                "overview": bad_place}).to_string(),
        1,
    );
    assert_eq!(
        keys(&r.shown(&older), &["overview", "overview_dropped"]),
        json!({"overview": kept, "overview_dropped": null})
    );
    assert_eq!(
        r.shown(&older)["overview_problems"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // While the review runs, the run may still change each file.
    let running = r.run(5 * MIN, 14);
    r.fetched(&running);
    for name in [
        "overview.json",
        "connections.json",
        "test_gaps.json",
        "examples.json",
        "places.patch",
    ] {
        r.write(&running, name, &kept.to_string(), 4);
    }
    r.hold(&running, None);
    assert_eq!(
        keys(
            &r.shown(&running),
            &[
                "outcome",
                "overview",
                "connections",
                "test_gaps",
                "examples",
                "places_patch"
            ]
        ),
        json!({"outcome": "running", "overview": null, "connections": null, "test_gaps": null, "examples": null,
            "places_patch": null})
    );
}

#[test]
fn status_gives_the_verdict_reason_the_review_page_shows() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![], "");
    let reason = || r.reviews()[0]["verdict_reason"].clone();
    // Without an overview, findings.json's approval reason.
    assert_eq!(reason(), json!("Ran the orders tests."));
    // A kept overview's reason comes first, as the verdict banner shows it.
    let mut kept = json!({"verdict_reason": "Only a word changes.",
        "places": [], "flow": null, "checked": ["Read the diff."], "not_checked": [],
        "layers": [{"id": "l1", "title": "README", "intent": "The flag's new name.", "read_hint": "read",
                    "ranges": [{"path": "README.md", "start_line": 3, "end_line": 3}]}]});
    r.write(&run, "overview.json", &kept.to_string(), 21);
    assert_eq!(reason(), json!("Only a word changes."));
    // An overview Wooper drops, as one without layers, gives the approval reason again.
    kept.as_object_mut().unwrap().remove("layers");
    r.write(&run, "overview.json", &kept.to_string(), 22);
    assert_eq!(reason(), json!("Ran the orders tests."));
    // A review that runs has none yet.
    let running = r.run(5 * MIN, 14);
    r.fetched(&running);
    r.hold(&running, None);
    assert_eq!(r.reviews()[0]["verdict_reason"], Value::Null);
}

#[test]
fn show_prints_the_drafts_and_the_review_submit_posted() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "approve_once_ci_passes", vec![nit()], "");
    let drafts = json!({"event": "APPROVE", "message": "Thanks!", "findings": {"2": {"included": true, "text": "**nit:** --quick"}}});
    r.write(&run, "drafts.json", &drafts.to_string(), 25);
    r.write(
        &run,
        "submit.json",
        &format!(r#"{{"status": "posting", "request": {REQUEST}}}"#),
        30,
    );
    assert_eq!(
        keys(&r.shown(&run), &["outcome", "drafts", "submitted"]),
        json!({"outcome": "reviewed", "drafts": drafts, "submitted": null})
    );
    let posted = json!({"status": "posted", "request": serde_json::from_str::<Value>(REQUEST).unwrap(),
        "response": {"id": 7001, "html_url": "https://github.com/example-org/example-repo/pull/12#pullrequestreview-7001"}});
    r.write(&run, "submit.json", &posted.to_string(), 31);
    assert_eq!(
        keys(&r.shown(&run), &["outcome", "drafts", "submitted"]),
        json!({"outcome": "reviewed", "drafts": drafts, "submitted": posted})
    );
}

#[test]
fn parking_a_review_moves_its_pr_to_parked_without_submitting_it_until_unparked() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![bug()], "");
    let id = Reviews::name(&run);
    let pr = "example-org/example-repo#12";
    let undo = format!("Wooper starts no review of it until bin/wooper park {id} --undo");
    assert_eq!(
        text(&r.command(&["park", &id])),
        (Some(0), format!("parked {pr}; {undo}\n"), String::new())
    );
    assert_eq!(
        r.reviews(),
        json!([r.review(
            &run,
            json!({"findings": 1, "hold": "parked", "needs_you": false})
        )])
    );
    assert_eq!(r.shown(&run)["hold"], "parked");
    assert!(!run.join("submit.json").exists() && !run.join("drafts.json").exists());
    assert_eq!(
        text(&r.command(&["park", &id])).1,
        format!("{pr} is already parked\n")
    );
    let unparked = format!("unparked {pr}; the next round reviews it when there is work\n");
    assert_eq!(
        text(&r.command(&["park", &id, "--undo"])),
        (Some(0), unparked.clone(), String::new())
    );
    assert_eq!(r.reviews(), json!([r.review(&run, json!({"findings": 1}))]));
    assert_eq!(
        text(&r.command(&["park", "--undo", &id])).1,
        format!("{pr} is not parked\n")
    );
    assert_eq!(
        text(&r.command(&["park", "--item", &id])).1,
        format!("parked {pr}; {undo}\n")
    );
    assert_eq!(
        text(&r.command(&["park", "--item", &id, "--undo"])).1,
        unparked
    );
    // A review stopped before it wrote run.json, which names the PR, has no PR to park.
    let stopped = r.make_run(2 * HOUR, 13, false, "");
    r.write(
        &stopped,
        "failure.txt",
        "the review stopped at an unexpected error\n",
        1,
    );
    let sid = Reviews::name(&stopped);
    let out = text(&r.command(&["park", &sid]));
    assert_eq!(out.0, Some(1));
    assert!(
        out.2.contains("has no run.json, which names the PR,"),
        "{}",
        out.2
    );
    let actions: Vec<Value> = r.status()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| json!([i["id"], i["actions"]]))
        .collect();
    assert_eq!(
        actions,
        vec![
            json!([id, ["rerun", "park", "done", "remove"]]),
            json!([sid, ["remove"]])
        ]
    );
}

#[test]
fn parking_a_review_still_running_stops_its_review() {
    let r = Reviews::new();
    let run = r.run(5 * MIN, 12);
    r.fetched(&run);
    let id = Reviews::name(&run);
    let root = r.w.root();
    let term = root.join("term");
    let stand_in = root.join("review/wooper");
    script(
        &stand_in,
        &format!(
            "trap 'echo TERM > {}; exit 130' TERM\ntouch {}\nwhile :; do sleep 0.1; done",
            term.display(),
            root.join("ready").display()
        ),
    );
    let mut review = std::process::Command::new(&stand_in)
        .arg("review")
        .spawn_locked()
        .unwrap();
    for _ in 0..200 {
        if root.join("ready").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    r.hold(&run, Some(review.id()));
    assert_eq!(
        text(&r.command(&["park", &id])),
        (
            Some(0),
            format!(
                "parked example-org/example-repo#12, and stopped its review; Wooper starts no review of it until bin/wooper park {id} --undo\n"
            ),
            String::new()
        )
    );
    assert_eq!(review.wait().unwrap().code(), Some(130));
    assert_eq!(fs::read_to_string(term).unwrap(), "TERM\n");
    assert_eq!(
        r.w.intent("example-org/example-repo", 12)["state"],
        "parked"
    );
}

#[test]
fn park_refuses_an_unknown_run_and_signals_no_other_program() {
    let r = Reviews::new();
    let run = r.run(5 * MIN, 12);
    r.fetched(&run);
    let id = Reviews::name(&run);
    let runs = r.w.state.join("runs");
    for bad in [
        "20310101T000000Z-1".to_string(),
        "..".into(),
        "../wooper".into(),
        format!("../runs/{id}"),
    ] {
        assert_eq!(
            text(&r.command(&["park", &bad])),
            (
                Some(1),
                String::new(),
                format!("wooper-park: no run {bad} in {}\n", runs.display())
            )
        );
    }
    // The lock names the run and a process that is no wooper review: the PR is parked, and the process
    // gets no signal.
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn_locked()
        .unwrap();
    r.hold(&run, Some(other.id()));
    let pr = "example-org/example-repo#12";
    assert_eq!(
        text(&r.command(&["park", &id])),
        (
            Some(0),
            format!(
                "parked {pr}; Wooper starts no review of it until bin/wooper park {id} --undo\n"
            ),
            String::new()
        )
    );
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(
        text(&r.command(&["park", &id, "--undo"])).1,
        format!("unparked {pr}; the next round reviews it when there is work\n")
    );
    for args in [
        vec![],
        vec!["--undo"],
        vec![&id, &id],
        vec!["--item"],
        vec!["--item", &id, &id],
        vec![&id, "--item", &id],
    ] {
        let mut all = vec!["park"];
        all.extend(args.iter().map(|s| -> &str { s }));
        assert_eq!(
            text(&r.command(&all)),
            (
                Some(1),
                String::new(),
                "usage: wooper park (<ref> | --item <ref>...) [--undo], a ref being a run ID or owner/repo#123\n".into()
            ),
            "{all:?}"
        );
    }
    assert!(r.w.intent("example-org/example-repo", 12).is_null());
}

#[test]
fn removing_a_review_takes_it_out_of_the_lists_until_undone() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![bug()], "");
    let id = Reviews::name(&run);
    let name = "example-org/example-repo#12";
    let marked = format!(
        "removed {name} from the list at h1; its files stay, and bin/wooper remove {id} --undo puts it back\n"
    );
    assert_eq!(
        text(&r.command(&["remove", &id])),
        (Some(0), marked.clone(), String::new())
    );
    assert_eq!(
        r.reviews(),
        json!([r.review(
            &run,
            json!({"findings": 1, "hold": "removed", "removed_by_user": true, "needs_you": false})
        )])
    );
    assert_eq!(r.shown(&run)["removed_by_user"], true);
    let intent = r.w.intent("example-org/example-repo", 12);
    assert_eq!(
        (&intent["state"], &intent["head"]),
        (&json!("removed"), &json!("h1"))
    );
    assert_eq!(
        text(&r.command(&["remove", &id])).1,
        format!("{name} is already marked as removed at h1\n")
    );
    assert_eq!(
        text(&r.command(&["remove", &id, "--undo"])),
        (
            Some(0),
            format!("put {name} back on the list\n"),
            String::new()
        )
    );
    assert_eq!(r.reviews(), json!([r.review(&run, json!({"findings": 1}))]));
    assert_eq!(
        text(&r.command(&["remove", "--undo", &id])).1,
        format!("{name} is not marked as removed\n")
    );
    assert_eq!(text(&r.command(&["remove", "--item", &id])).1, marked);
    assert_eq!(
        text(&r.command(&["remove", "--undo", "--item", &id])).1,
        format!("put {name} back on the list\n")
    );
    // A PR's ref, owner/repo#12, takes it off at its newest run's head, as the run ID does.
    assert_eq!(
        text(&r.command(&["remove", name])).1,
        format!(
            "removed {name} from the list at h1; its files stay, and bin/wooper remove {name} --undo puts it back\n"
        )
    );
}

#[test]
fn remove_refuses_an_unknown_run_and_a_review_still_running() {
    let r = Reviews::new();
    let run = r.run(5 * MIN, 12);
    r.fetched(&run);
    let id = Reviews::name(&run);
    let runs = r.w.state.join("runs");
    for bad in [
        "20310101T000000Z-1".to_string(),
        "..".into(),
        "../wooper".into(),
        format!("../runs/{id}"),
    ] {
        assert_eq!(
            text(&r.command(&["remove", &bad])),
            (
                Some(1),
                String::new(),
                format!("wooper-remove: no run {bad} in {}\n", runs.display())
            )
        );
    }
    r.hold(&run, None);
    for args in [vec![id.as_str()], vec![id.as_str(), "--undo"]] {
        let mut all = vec!["remove"];
        all.extend(args);
        assert_eq!(
            text(&r.command(&all)),
            (
                Some(1),
                String::new(),
                "wooper-remove: the review is still running; remove it once it ends\n".into()
            )
        );
    }
    for args in [
        vec![],
        vec!["--undo"],
        vec![&id, &id],
        vec!["--item"],
        vec!["--item", &id, &id],
    ] {
        let mut all = vec!["remove"];
        all.extend(args.iter().map(|s| -> &str { s }));
        assert_eq!(
            text(&r.command(&all)),
            (
                Some(1),
                String::new(),
                "usage: wooper remove (<ref> | --item <ref>...) [--undo], a ref being a run ID or owner/repo#123\n".into()
            ),
            "{all:?}"
        );
    }
    assert!(r.w.intent("example-org/example-repo", 12).is_null());
}

#[test]
fn show_refuses_an_unknown_run() {
    let r = Reviews::new();
    let run = r.run(HOUR, 12);
    r.finish(&run, "look_first", vec![], "");
    let id = Reviews::name(&run);
    let runs = r.w.state.join("runs");
    for bad in [
        "20310101T000000Z-1".to_string(),
        "..".into(),
        "../wooper".into(),
        format!("../runs/{id}"),
    ] {
        for args in [vec!["show", &bad], vec!["show", &bad, "--asks"]] {
            assert_eq!(
                text(&r.command(&args)),
                (
                    Some(1),
                    String::new(),
                    format!("wooper-show: no run {bad} in {}\n", runs.display())
                )
            );
        }
    }
    for args in [vec![], vec![id.as_str(), id.as_str()]] {
        let mut all = vec!["show"];
        all.extend(args);
        assert_eq!(
            text(&r.command(&all)),
            (
                Some(1),
                String::new(),
                "usage: wooper show <run-id> [--asks [--chat <id> [--before <seq>]] [--limit <n>] | --activity | --versions | --diff <parts> | --image <n> | --capture <n> <frame> base|head | --file <path> [--side head|base] [--lines <first>-<last>]]\n".into()
            )
        );
    }
}

impl Reviews {
    /// What wooper reviews prints given args, which must succeed.
    fn listed(&self, args: &[&str]) -> Value {
        let mut all = vec!["reviews"];
        all.extend(args);
        let out = self.command(&all);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

/// Each listed review's run ID and its item's group, or null when it has no item.
fn listed_groups(listed: &Value) -> Vec<Value> {
    listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["run_id"], r["item"]["group"]]))
        .collect()
}

#[test]
fn reviews_past_pages_the_removed_reviews_newest_first_and_searches_them() {
    let r = Reviews::new();
    let runs: Vec<PathBuf> = (6..=8)
        .map(|pr| {
            let run = r.run((pr - 5) * HOUR, pr);
            r.finish(&run, "look_first", vec![], "");
            assert!(
                r.command(&["remove", &Reviews::name(&run)])
                    .status
                    .success()
            );
            run
        })
        .collect();
    let names: Vec<Value> = runs
        .iter()
        .map(|run| json!([Reviews::name(run), null]))
        .collect();
    assert_eq!(r.listed(&[])["removed"], 3);
    // Two at a time, newest first, then the rest after the first page's cursor.
    let first = r.listed(&["--past", "--limit", "2"]);
    assert_eq!(listed_groups(&first), names[..2]);
    assert_eq!(first["total"], 3);
    assert_eq!(first["next_cursor"], Reviews::name(&runs[1]));
    let cursor = first["next_cursor"].as_str().unwrap().to_string();
    let second = r.listed(&["--past", "--limit", "2", "--cursor", &cursor]);
    assert_eq!(listed_groups(&second), names[2..]);
    assert!(second["next_cursor"].is_null());
    // The search finds a PR by its repo and number, ignoring case, and every word must match.
    for (query, found) in [
        ("Example-Repo#7", &names[1..2]),
        ("#8 alice", &names[2..]),
        ("#8 bob", &[][..]),
    ] {
        let page = r.listed(&["--past", "--query", query]);
        assert_eq!(listed_groups(&page), found, "{query}");
        assert_eq!(page["total"], found.len(), "{query}");
        assert_eq!(page["query"], query);
    }
    let bad = r.command(&["reviews", "--past", "--cursor", "not-a-run"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--cursor takes the next_cursor"));
    assert!(!r.command(&["reviews", "--query", "x"]).status.success());
}

#[test]
fn reviews_lists_each_prs_newest_review_since_a_time_and_each_older_one_that_still_waits_on_you() {
    let r = Reviews::new();
    // In the window, the day before now: PR 3's newest review and the one it replaced, which is no
    // row, and PR 4's, which the user removed.
    let removed = r.run(HOUR, 4);
    r.finish(&removed, "look_first", vec![], "");
    let newest = r.run(2 * HOUR, 3);
    r.finish(&newest, "look_first", vec![], "");
    let replaced = r.run(3 * HOUR, 3);
    r.finish(&replaced, "look_first", vec![], "");
    // Before it: PR 1's review, which waits on the user; PR 2's, which the user parked; and PR 5's
    // newest, which waits, over an earlier one that would wait too had nothing replaced it.
    let waits = r.run(26 * HOUR, 1);
    r.finish(&waits, "look_first", vec![bug()], "");
    let skipped = r.run(28 * HOUR, 2);
    r.finish(&skipped, "look_first", vec![], "");
    let waits_too = r.stopped(30 * HOUR, 5, "time_limit");
    let older = r.run(40 * HOUR, 5);
    r.finish(&older, "approve_once_ci_passes", vec![], "");
    for (args, run) in [(["remove"], &removed), (["park"], &skipped)] {
        let out = r.command(&[args[0], &Reviews::name(run)]);
        assert!(out.status.success());
    }
    let since = r.now - 24 * HOUR;
    let listed = r.listed(&["--since", &local(since)]);
    assert_eq!(listed["since"], local(since));
    // The removed review is no row of the Reviews tab's, which counts it; a page of --past holds it.
    assert_eq!(
        listed_groups(&listed),
        [
            json!([Reviews::name(&newest), "look"]),
            json!([Reviews::name(&waits), "look"]),
            json!([Reviews::name(&waits_too), "failed"]),
        ]
    );
    assert_eq!(listed["removed"], 1);
    let past = r.listed(&["--since", &local(since), "--past"]);
    assert_eq!(
        listed_groups(&past),
        [json!([Reviews::name(&removed), null])]
    );
    assert_eq!(
        (&past["total"], &past["next_cursor"]),
        (&json!(1), &Value::Null)
    );
    // Each review has the fields wooper status gives it, and its item is the one status lists.
    let status = r.status();
    let first = &listed["reviews"][0];
    let mut fields = first.clone();
    fields.as_object_mut().unwrap().remove("item");
    let in_status = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["run_id"] == first["run_id"])
        .unwrap();
    assert_eq!(&fields, in_status);
    let item = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == first["run_id"])
        .unwrap();
    assert_eq!(&first["item"], item);
    // Without --since, each PR's newest review: the parked review is parked, and replaced runs stay out.
    let all = r.listed(&[]);
    assert!(all["since"].is_null());
    assert_eq!(
        listed_groups(&all),
        [
            json!([Reviews::name(&newest), "look"]),
            json!([Reviews::name(&waits), "look"]),
            json!([Reviews::name(&skipped), "parked"]),
            json!([Reviews::name(&waits_too), "failed"]),
        ]
    );
    assert!(replaced.is_dir() && older.is_dir());
    // A date starts at midnight in the system's zone; a UTC time works as well as a local one.
    let zone = TimeZone::get("America/Los_Angeles").unwrap();
    let today = Timestamp::from_second(r.now)
        .unwrap()
        .to_zoned(zone.clone())
        .date();
    let midnight = today.to_zoned(zone).unwrap().timestamp().as_second();
    let by_date = r.listed(&["--since", &today.to_string()]);
    assert_eq!(by_date["since"], local(midnight));
    let utc = Timestamp::from_second(since).unwrap().to_string();
    assert_eq!(
        listed_groups(&r.listed(&["--since", &utc])),
        listed_groups(&listed)
    );
    // A time without its offset is refused, not read as its day's midnight.
    for bad in [
        "yesterday",
        "2031-13-01",
        "2031-07-30T09:00:00",
        "2031-07-30 garbage",
    ] {
        assert_eq!(
            text(&r.command(&["reviews", "--since", bad])),
            (
                Some(1),
                String::new(),
                format!(
                    "wooper-reviews: --since takes a time with its offset, such as 2031-07-30T00:00:00-07:00, or a date, such as 2031-07-30, not {bad}\n"
                )
            )
        );
    }
    assert_eq!(
        text(&r.command(&["reviews", "--since"])),
        (
            Some(1),
            String::new(),
            "usage: wooper reviews [--since <time>] [--past [--query <text>] [--limit <n>] [--cursor <next_cursor>]]\n".into()
        )
    );
}

/// The status format 2 item wooper status lists for run, or None.
fn item_of(status: &Value, run: &Path) -> Option<Value> {
    status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(Reviews::name(run)))
        .cloned()
}

#[test]
fn a_pr_lists_as_one_review_its_newest_run_and_its_earlier_failed_attempts_are_no_rows() {
    let r = Reviews::new();
    // PR 20 failed at its setup, then was interrupted while it fetched, before it wrote run.json, and
    // its newest review ended with a bug to look at.
    let setup = r.stopped(3 * HOUR, 20, "agent_no_findings");
    let interrupted = r.make_run(2 * HOUR, 20, false, "");
    r.write(
        &interrupted,
        "failure.txt",
        "the review was interrupted\n",
        1,
    );
    r.write(
        &interrupted,
        "failure.json",
        &cause("unknown").to_string(),
        1,
    );
    let newest = r.run(HOUR, 20);
    r.finish(&newest, "look_first", vec![bug()], "");
    // PR 21's newest run is one interrupted before it wrote run.json, after a review that ended.
    let reviewed = r.run(5 * HOUR, 21);
    r.finish(&reviewed, "look_first", vec![], "");
    let cut = r.make_run(4 * HOUR, 21, false, "");
    r.write(&cut, "failure.txt", "the review was interrupted\n", 1);
    r.write(&cut, "failure.json", &cause("unknown").to_string(), 1);

    let listed = r.listed(&["--since", &local(r.now - 6 * HOUR)]);
    assert_eq!(
        listed_groups(&listed),
        [
            json!([Reviews::name(&newest), "look"]),
            json!([Reviews::name(&cut), "failed"]),
        ]
    );
    assert_eq!(listed_groups(&r.listed(&[])), listed_groups(&listed));
    // wooper status lists every run, the interrupted ones as runs of their PR in its repo, which the
    // review's versions show, and one item per PR.
    let status = r.status();
    let runs: Vec<Value> = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| json!([v["run_id"], v["repo"]]))
        .collect();
    let repo = "example-org/example-repo";
    assert_eq!(
        runs,
        [&newest, &interrupted, &setup, &cut, &reviewed]
            .iter()
            .map(|run| json!([Reviews::name(run), repo]))
            .collect::<Vec<_>>()
    );
    for run in [&setup, &interrupted, &reviewed] {
        assert_eq!(item_of(&status, run), None, "{}", Reviews::name(run));
    }
    assert_eq!(status["items"].as_array().unwrap().len(), 2);
    // The run without run.json offers Rerun review, which reruns its PR from the run that names it,
    // and its line, without the head it reviewed, says nothing of retries.
    let item = item_of(&status, &cut).unwrap();
    assert_eq!(item["actions"], json!(["rerun", "park", "done", "remove"]));
    assert_eq!(
        item["detail"],
        "example-repo#21 · The review stopped unexpectedly"
    );
    assert_eq!(listed["reviews"][1]["retry"], Value::Null);
}

#[test]
fn removing_a_review_that_stopped_before_it_wrote_run_json_takes_it_off_the_lists() {
    let r = Reviews::new();
    let repo = "example-org/example-repo";
    // Each PR's newest run was interrupted before it wrote run.json, which names the head, after a
    // review that ended, which names the PR's repo.
    let cut = |pr: i64| {
        let reviewed = r.run(5 * HOUR, pr);
        r.finish(&reviewed, "look_first", vec![], "");
        let cut = r.make_run(4 * HOUR, pr, false, "");
        r.write(&cut, "failure.txt", "the review was interrupted\n", 1);
        r.write(&cut, "failure.json", &cause("unknown").to_string(), 1);
        cut
    };
    // PR 21's record names h2, the newest head Wooper knows of it.
    let known = cut(21);
    let folder = r.w.state.join("prs/example-org-example-repo-21");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("h2.first_review.json"),
        json!({"status": "failed", "failures": 1, "started_at": local(r.now - 4 * HOUR)})
            .to_string(),
    )
    .unwrap();
    // Wooper knows no head of PR 22.
    let headless = cut(22);
    let status = r.status();
    for run in [&known, &headless] {
        assert!(item_of(&status, run).is_some(), "{}", Reviews::name(run));
    }

    for (run, pr, at) in [(&known, 21, " at h2"), (&headless, 22, "")] {
        let id = Reviews::name(run);
        let name = format!("{repo}#{pr}");
        assert_eq!(
            text(&r.command(&["remove", &id])),
            (
                Some(0),
                format!(
                    "removed {name} from the list{at}; its files stay, and bin/wooper remove {id} --undo puts it back\n"
                ),
                String::new()
            )
        );
        assert_eq!(
            text(&r.command(&["remove", &id])).1,
            format!("{name} is already marked as removed{at}\n")
        );
    }
    let status = r.status();
    for run in [&known, &headless] {
        assert_eq!(item_of(&status, run), None, "{}", Reviews::name(run));
        let review = status["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["run_id"] == json!(Reviews::name(run)))
            .unwrap();
        assert_eq!(
            (&review["hold"], &review["removed_by_user"]),
            (&json!("removed"), &json!(true)),
            "{}",
            Reviews::name(run)
        );
        // wooper show reads its hold the same way, so the review's page offers no Remove.
        let shown: Value = serde_json::from_str(&r.w.ok(&["show", &Reviews::name(run)])).unwrap();
        assert_eq!(
            (&shown["hold"], &shown["removed_by_user"]),
            (&json!("removed"), &json!(true)),
            "{}",
            Reviews::name(run)
        );
    }
    assert_eq!(r.w.intent(repo, 21)["head"], "h2");
    assert_eq!(r.w.intent(repo, 22)["head"], "");
    // Undo puts it back.
    let id = Reviews::name(&known);
    assert_eq!(
        text(&r.command(&["remove", &id, "--undo"])).1,
        format!("put {repo}#21 back on the list\n")
    );
    assert!(item_of(&r.status(), &known).is_some());
}

#[test]
fn a_failed_reviews_line_says_whether_a_later_round_retries_it() {
    let r = Reviews::new();
    let state = &r.w.state;
    let record = |pr: i64, head: &str, status: &str, failures: i64| {
        let folder = state.join(format!("prs/example-org-example-repo-{pr}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join(format!("{head}.first_review.json")),
            json!({"status": status, "failures": failures, "started_at": "2031-07-27T00:00:00+00:00"})
                .to_string(),
        )
        .unwrap();
    };
    let recheck = |pr: i64, head: &str| {
        fs::create_dir_all(state.join("rechecks")).unwrap();
        fs::write(
            state.join(format!("rechecks/example-org-example-repo-{pr}.json")),
            json!({"kind": "first_review", "repo": "example-org/example-repo", "pr": pr, "head_sha": head,
                "base_ref": "master", "source": "github_request", "slack": null, "reason": "r"})
            .to_string(),
        )
        .unwrap();
    };
    // On the recheck list after one failure at its head: the next round retries it.
    let once = r.stopped(HOUR, 30, "agent_no_findings");
    record(30, "h1", "failed", 1);
    recheck(30, "h1");
    // Listed too, but failed 3 times at its head, so select drops it.
    let thrice = r.stopped(2 * HOUR, 31, "agent_no_findings");
    record(31, "h1", "failed", 3);
    recheck(31, "h1");
    // A Slack ask's review: the one poll that read the post listed it, and nothing lists it again.
    let asked = r.stopped(3 * HOUR, 32, "agent_no_findings");
    record(32, "h1", "failed", 1);
    // A GitHub review request names the user at a new head, which the next poll lists.
    let moved = r.stopped(4 * HOUR, 33, "agent_no_findings");
    record(33, "h1", "failed", 3);
    // A record still says running after its review ended without writing how, which select counts as
    // one more failure; the review request at its head lists it again.
    let killed = r.stopped(5 * HOUR, 34, "agent_no_findings");
    record(34, "h1", "running", 1);
    let requests = json!([
        {"repository": {"nameWithOwner": "example-org/example-repo"}, "number": 33, "headRefOid": "h2"},
        {"repository": {"nameWithOwner": "example-org/example-repo"}, "number": 34, "headRefOid": "h1"},
    ]);
    fs::create_dir_all(state.join("poll")).unwrap();
    fs::write(state.join("poll/github.json"), requests.to_string()).unwrap();

    let status = r.status();
    let line = |run: &Path| {
        let detail = item_of(&status, run).unwrap()["detail"].clone();
        let detail = detail.as_str().unwrap().to_string();
        detail
            .strip_prefix(&format!(
                "example-repo#{} · @alice · The review agent left no usable findings · ",
                pr_of(run)
            ))
            .unwrap_or(&detail)
            .to_string()
    };
    assert_eq!(line(&once), "retries next round (1 of 3)");
    assert_eq!(line(&thrice), "failed 3 times at this head");
    assert_eq!(line(&asked), "won't retry on its own");
    assert_eq!(line(&moved), "retries next round at the new head");
    assert_eq!(line(&killed), "retries next round (2 of 3)");
    let retry = |run: &Path| {
        status["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["run_id"] == json!(Reviews::name(run)))
            .unwrap()["retry"]
            .clone()
    };
    assert_eq!(
        retry(&once),
        json!({"next_round": true, "head_sha": "h1", "failures": 1, "max_failures": 3})
    );
    assert_eq!(
        retry(&moved),
        json!({"next_round": true, "head_sha": "h2", "failures": 0, "max_failures": 3})
    );
    // Each still offers Rerun review, which the user asks for whatever the count.
    for run in [&once, &thrice, &asked, &moved, &killed] {
        assert_eq!(
            item_of(&status, run).unwrap()["actions"],
            json!(["rerun", "park", "done", "remove"])
        );
    }
}

#[test]
fn reviews_lists_every_review_of_the_window_where_status_stops_at_50() {
    let r = Reviews::new();
    for pr in 1..=60 {
        let run = r.run(pr * MIN, pr);
        r.finish(&run, "look_first", vec![], "");
    }
    let status = r.status();
    assert_eq!(status["items"].as_array().unwrap().len(), 50);
    assert_eq!(status["truncated"], true);
    let listed = r.listed(&["--since", &local(r.now - 2 * HOUR)]);
    let reviews = listed["reviews"].as_array().unwrap();
    assert_eq!(reviews.len(), 60);
    assert!(reviews.iter().all(|v| v["item"]["group"] == "look"));
    // A window that holds only the newest 10 still lists the 50 older ones that wait on you.
    let listed = r.listed(&["--since", &local(r.now - 10 * MIN - 30)]);
    assert_eq!(listed["reviews"].as_array().unwrap().len(), 60);
}

#[test]
fn park_and_remove_act_on_each_item_given_and_report_each_run() {
    let r = Reviews::new();
    let first = r.run(HOUR, 12);
    r.finish(&first, "look_first", vec![bug()], "");
    let second = r.run(2 * HOUR, 13);
    r.finish(&second, "look_first", vec![], "");
    let running = r.run(5 * MIN, 14);
    r.fetched(&running);
    r.hold(&running, None);
    let (a, b, c) = (
        Reviews::name(&first),
        Reviews::name(&second),
        Reviews::name(&running),
    );
    let runs = r.w.state.join("runs");
    let out = r.command(&[
        "remove", "--item", &a, "--item", &b, "--item", &c, "--item", "../x", "--item", &a,
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        printed,
        json!({"format": 1, "results": [
            {"item": a, "result": format!("removed example-org/example-repo#12 from the list at h1; its files stay, and bin/wooper remove {a} --undo puts it back")},
            {"item": b, "result": format!("removed example-org/example-repo#13 from the list at h1; its files stay, and bin/wooper remove {b} --undo puts it back")},
            {"item": c, "error": "wooper-remove: the review is still running; remove it once it ends"},
            {"item": "../x", "error": format!("wooper-remove: no run ../x in {}", runs.display())},
        ]})
    );
    for pr in [12, 13] {
        assert_eq!(
            r.w.intent("example-org/example-repo", pr)["state"],
            "removed"
        );
    }
    assert!(r.w.intent("example-org/example-repo", 14).is_null());
    // Undo in one call; one --item prints its line, as the run ID alone does.
    let undone: Value =
        serde_json::from_str(&r.w.ok(&["remove", "--undo", "--item", &a, "--item", &b])).unwrap();
    assert_eq!(
        undone["results"],
        json!([
            {"item": a, "result": "put example-org/example-repo#12 back on the list"},
            {"item": b, "result": "put example-org/example-repo#13 back on the list"},
        ])
    );
    assert_eq!(
        text(&r.command(&["park", "--item", &a])),
        (
            Some(0),
            format!(
                "parked example-org/example-repo#12; Wooper starts no review of it until bin/wooper park {a} --undo\n"
            ),
            String::new()
        )
    );
    let unparked: Value =
        serde_json::from_str(&r.w.ok(&["park", "--undo", "--item", &a, "--item", &b])).unwrap();
    assert_eq!(
        unparked["results"],
        json!([
            {"item": a, "result": "unparked example-org/example-repo#12; the next round reviews it when there is work"},
            {"item": b, "result": "example-org/example-repo#13 is not parked"},
        ])
    );
    // Even when every run refuses, the results say why, and the command succeeds.
    let refused: Value =
        serde_json::from_str(&r.w.ok(&["remove", "--item", &c, "--item", "../x"])).unwrap();
    assert_eq!(refused["results"].as_array().unwrap().len(), 2);
    assert!(
        refused["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v.get("error").is_some())
    );
}
