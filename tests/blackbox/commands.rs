//! Black-box tests of the commands that read and change local state: status, show, pause, resume,
//! settings, draft, submit, rerun, park, remove, and select.

use std::fs;

use crate::common::*;
use serde_json::{Value, json};

#[test]
fn status_on_an_empty_state_folder_reports_no_reviews_and_no_round() {
    let w = Wooper::new();
    let status = w.status();
    assert_eq!(status["paused"], false);
    assert_eq!(status["reviews"], json!([]));
    assert!(status["next_round"].is_null());
}

#[test]
fn pause_and_resume_change_the_status() {
    let w = Wooper::new();
    w.ok(&["pause"]);
    assert_eq!(w.status()["paused"], true);
    w.ok(&["resume"]);
    assert_eq!(w.status()["paused"], false);
}

#[test]
fn a_config_whose_job_names_an_unknown_agent_fails() {
    let w = Wooper::new();
    w.set_config("poll = \"claude\"", "poll = \"gpt\"");
    let out = w.run(&["status"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[jobs] poll names 'gpt'"));
}

#[test]
fn settings_get_fills_in_defaults_and_set_changes_only_its_line() {
    let w = Wooper::new();
    let got: Value = serde_json::from_str(&w.ok(&["settings", "get"])).unwrap();
    assert_eq!(got["poll"]["timeout_minutes"], 10);
    w.set_config("timeout_minutes = 45", "timeout_minutes = 45 # the limit");
    w.ok(&["settings", "set", r#"{"review": {"timeout_minutes": 30}}"#]);
    let text = fs::read_to_string(&w.config).unwrap();
    assert!(text.contains("timeout_minutes = 30 # the limit"), "{text}");
    let out = w.run(&["settings", "set", r#"{"review": {"timeout_minutes": 0}}"#]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        fs::read_to_string(&w.config)
            .unwrap()
            .contains("timeout_minutes = 30")
    );
}

#[test]
fn show_prints_a_finished_review_and_refuses_an_unknown_run() {
    let w = Wooper::new();
    w.finished_run(
        "20310727T010246Z-12",
        "sample-org/plain-repo",
        12,
        findings(vec![], "approve_once_ci_passes"),
    );
    let shown: Value = serde_json::from_str(&w.ok(&["show", "20310727T010246Z-12"])).unwrap();
    assert_eq!(shown["outcome"], "reviewed");
    let out = w.run(&["show", "../x"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn show_lists_a_big_diffs_files_and_prints_the_parts_asked_for() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    let run = w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![], "approve_once_ci_passes"),
    );
    let small: Value = serde_json::from_str(&w.ok(&["show", id])).unwrap();
    assert!(
        small["diff"]
            .as_str()
            .unwrap()
            .starts_with("diff --git a/app.go")
    );
    assert_eq!(small["diff_files"], Value::Null);
    // Three files, the second over 256 KiB: show leaves the diff out and lists them.
    let big = format!("+{}\n", "x".repeat(300 * 1024));
    let parts = [
        "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -1 +1,2 @@\n one\n+two\n".to_string(),
        format!(
            "diff --git a/b.txt b/b.txt\nnew file mode 100644\n--- /dev/null\n+++ b/b.txt\n@@ -0,0 +1 @@\n{big}"
        ),
        "diff --git a/c.go b/c.go\n--- a/c.go\n+++ b/c.go\n@@ -1,2 +1 @@\n one\n-two\n".to_string(),
    ];
    fs::write(run.join("diff.patch"), parts.concat()).unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", id])).unwrap();
    assert_eq!(shown["diff"], Value::Null);
    let listed: Vec<Value> = shown["diff_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            json!([
                f["index"],
                f["path"],
                f["old_path"],
                f["bytes"],
                f["additions"],
                f["deletions"]
            ])
        })
        .collect();
    assert_eq!(
        listed,
        [
            json!([0, "a.go", "a.go", parts[0].len(), 1, 0]),
            json!([1, "b.txt", null, parts[1].len(), 1, 0]),
            json!([2, "c.go", "c.go", parts[2].len(), 0, 1]),
        ]
    );
    let read: Value = serde_json::from_str(&w.ok(&["show", id, "--diff", "0,2"])).unwrap();
    assert_eq!(read["diff_stamp"], shown["diff_stamp"]);
    let texts: Vec<&str> = read["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, [parts[0].as_str(), parts[2].as_str()]);
    let all: Value = serde_json::from_str(&w.ok(&["show", id, "--diff", "0-2"])).unwrap();
    let whole: String = all["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert_eq!(whole, parts.concat());
    for bad in ["3", "2-1", "x"] {
        let out = w.run(&["show", id, "--diff", bad]);
        assert_eq!(out.status.code(), Some(1), "{bad}");
    }
}

#[test]
fn show_cuts_a_files_diff_over_a_mib_into_parts_that_each_print_under_prompting_times_limit() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    let run = w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![], "approve_once_ci_passes"),
    );
    // A regenerated lockfile's 9 MiB diff, one line holding 1.5 MiB, between two small files.
    let mut lock = String::from(
        "diff --git a/yarn.lock b/yarn.lock\n--- a/yarn.lock\n+++ b/yarn.lock\n@@ -1 +1,9000 @@\n-old\n",
    );
    while lock.len() < 9 * 1024 * 1024 {
        lock.push_str(&format!("+\"pkg-{}@^1.0.0\":\u{1} \"é\"\n", lock.len()));
    }
    lock.push_str(&format!("+{}\n", "y".repeat(1536 * 1024)));
    let parts = [
        "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -1 +1,2 @@\n one\n+two\n".to_string(),
        lock.clone(),
        "diff --git a/c.go b/c.go\n--- a/c.go\n+++ b/c.go\n@@ -1,2 +1 @@\n one\n-two\n".to_string(),
    ];
    let patch = parts.concat();
    fs::write(run.join("diff.patch"), &patch).unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", id])).unwrap();
    let listed = shown["diff_files"].as_array().unwrap();
    let pieces: Vec<&Value> = listed.iter().filter(|f| f["path"] == "yarn.lock").collect();
    assert!(pieces.len() >= 10, "{}", pieces.len());
    let lines = |key: &str| {
        pieces
            .iter()
            .map(|f| f[key].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    // The file's lines count once, on its first part.
    assert_eq!(lines("deletions")[0], 1);
    assert!(
        lines("additions")[1..]
            .iter()
            .chain(&lines("deletions")[1..])
            .all(|&n| n == 0)
    );
    assert_eq!(listed.first().unwrap()["path"], "a.go");
    assert_eq!(listed.last().unwrap()["path"], "c.go");
    // Each part prints alone well under 8 MiB, and the parts make the patch again.
    let mut whole = String::new();
    for f in listed {
        let index = f["index"].to_string();
        let printed = w.ok(&["show", id, "--diff", &index]);
        assert!(
            printed.len() < 8 * 1024 * 1024,
            "part {index}: {} bytes",
            printed.len()
        );
        let read: Value = serde_json::from_str(&printed).unwrap();
        let text = read["parts"][0]["text"].as_str().unwrap();
        assert!(text.len() <= 1024 * 1024 && text.len() as u64 == f["bytes"].as_u64().unwrap());
        whole.push_str(text);
    }
    assert_eq!(whole, patch);
}

#[test]
fn draft_changes_are_recorded_and_submit_print_gives_a_fingerprint_expect_checks() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![finding("1", "**nit:** Rename it.")], "look_first"),
    );
    w.ok(&["draft", id, "include", "1"]);
    let drafts: Value = serde_json::from_str(&w.ok(&["draft", id])).unwrap();
    assert_eq!(drafts["findings"]["1"]["included"], true);
    w.fake("gh", &format!("echo {}", "a".repeat(40)));
    let printed = w.ok(&["submit", id, "--print"]);
    let fingerprint = printed
        .lines()
        .last()
        .unwrap()
        .strip_prefix("fingerprint: ")
        .unwrap()
        .to_string();
    let request = read_json(&w.state.join("runs").join(id).join("submit-request.json"));
    assert_eq!(
        request["comments"][0]["body"],
        "AI comment (vetted)\n\n**nit:** Rename it."
    );
    let out = w.run(&["submit", id, "--expect", "0000"]);
    assert_eq!(out.status.code(), Some(13));
    assert!(fingerprint.len() == 64);
}

#[test]
fn submit_refuses_a_mention_and_new_commits() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![finding("1", "**nit:** Ask @bob.")], "look_first"),
    );
    w.ok(&["draft", id, "include", "1"]);
    w.fake("gh", &format!("echo {}", "a".repeat(40)));
    assert_eq!(w.run(&["submit", id, "--print"]).status.code(), Some(12));
    w.fake("gh", &format!("echo {}", "c".repeat(40)));
    assert_eq!(
        w.run(&["submit", id, "--print", "--allow-mentions"])
            .status
            .code(),
        Some(10)
    );
    assert!(
        w.state
            .join("rechecks/sample-org-plain-repo-12.json")
            .exists()
    );
}

#[test]
fn park_done_and_remove_mark_a_pr_until_undone() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    let run = w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![], "look_first"),
    );
    w.ok(&["park", "--item", id]);
    assert_eq!(w.intent("sample-org/plain-repo", 12)["state"], "parked");
    w.ok(&["park", id, "--undo"]);
    assert!(w.intent("sample-org/plain-repo", 12).is_null());
    let head = read_json(&run.join("run.json"))["head_sha"].clone();
    for (command, state) in [("done", "done"), ("remove", "removed")] {
        w.ok(&[command, id]);
        let intent = w.intent("sample-org/plain-repo", 12);
        assert_eq!((&intent["state"], &intent["head"]), (&json!(state), &head));
        w.ok(&[command, id, "--undo"]);
        assert!(w.intent("sample-org/plain-repo", 12).is_null());
    }
}

fn poll_output(w: &Wooper, items: Vec<Value>) {
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(
        w.state.join("poll/20310727T010000Z.json"),
        json!({"items": items}).to_string(),
    )
    .unwrap();
}

fn selected(w: &Wooper) -> (Vec<Value>, String) {
    let out = w.run(&["select"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (work, String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn select_drops_handled_work_and_repos_without_a_table() {
    let w = Wooper::new();
    let done = work_item("sample-org/plain-repo", 1, &"1".repeat(40));
    let fresh = work_item("sample-org/plain-repo", 2, &"2".repeat(40));
    let unknown = work_item("other-org/repo", 3, &"3".repeat(40));
    let record = w.state.join("prs/sample-org-plain-repo-1");
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join(format!("{}.first_review.json", "1".repeat(40))),
        r#"{"status": "done", "failures": 0, "started_at": "2031-07-27T01:00:00+00:00"}"#,
    )
    .unwrap();
    poll_output(&w, vec![done, fresh.clone(), unknown]);
    let (work, err) = selected(&w);
    assert_eq!(work, vec![fresh]);
    assert!(
        err.contains("dropped sample-org/plain-repo#1 first_review: done at this head"),
        "{err}"
    );
    assert!(
        err.contains("the config has no [repos.\"other-org/repo\"] table"),
        "{err}"
    );
}

#[test]
fn select_fails_a_running_record_no_live_review_holds_and_retries_it() {
    let w = Wooper::new();
    let item = work_item("sample-org/plain-repo", 1, &"1".repeat(40));
    let record = w
        .state
        .join("prs/sample-org-plain-repo-1")
        .join(format!("{}.first_review.json", "1".repeat(40)));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        &record,
        r#"{"status": "running", "failures": 1, "started_at": "2031-07-27T01:00:00+00:00"}"#,
    )
    .unwrap();
    poll_output(&w, vec![item.clone()]);
    let (work, _) = selected(&w);
    assert_eq!(work, vec![item]);
    assert_eq!(read_json(&record)["status"], "failed");
    assert_eq!(read_json(&record)["failures"], 2);
}

#[test]
fn select_drops_a_listed_pr_github_reported_merged_and_takes_it_off_the_list() {
    let w = Wooper::new();
    poll_output(&w, vec![]);
    let listed = work_item("sample-org/plain-repo", 5, &"5".repeat(40));
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    fs::write(
        w.state.join("rechecks/sample-org-plain-repo-5.json"),
        listed.to_string(),
    )
    .unwrap();
    fs::write(
        w.state.join("poll/recheck-prs.json"),
        json!([{"url": "https://github.com/sample-org/plain-repo/pull/5", "state": "MERGED"}])
            .to_string(),
    )
    .unwrap();
    let (work, err) = selected(&w);
    assert!(work.is_empty());
    assert!(err.contains("merged on GitHub"), "{err}");
    assert!(
        !w.state
            .join("rechecks/sample-org-plain-repo-5.json")
            .exists()
    );
}

#[test]
fn rerun_queues_the_pr_at_its_head_now() {
    let w = Wooper::new();
    let id = "20310727T010246Z-12";
    w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![], "look_first"),
    );
    w.fake("gh", &format!("echo {}", "d".repeat(40)));
    w.ok(&["rerun", id]);
    let listed = read_json(&w.state.join("rechecks/sample-org-plain-repo-12.json"));
    assert_eq!(listed["head_sha"], "d".repeat(40));
    poll_output(&w, vec![]);
    let (work, _) = selected(&w);
    assert_eq!(work.len(), 1);
}

#[test]
fn the_manifest_names_only_bin_wooper_and_files_in_the_checkout() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = read_json(&root.join("prompting-time-plugin.json"));
    assert_eq!(manifest["start"], json!(["bin/wooper", "run"]));
    for action in manifest["actions"].as_array().unwrap() {
        assert_eq!(action["command"][0], "bin/wooper");
        // The actions that write to GitHub, and the answer to an approval a review's agent asks
        // for, which lets the agent run the call, and only they, ask the user to confirm first.
        let confirms = matches!(
            action["name"].as_str(),
            Some(
                "submit"
                    | "post-review"
                    | "edit-review-message"
                    | "comment-on-pr"
                    | "approve-review"
                    | "withdraw-approval"
                    | "answer-approval"
            )
        );
        assert_eq!(action["confirm"], confirms, "{}", action["name"]);
    }
    assert!(root.join(manifest["settings"].as_str().unwrap()).is_file());
    let commands: Vec<&str> = manifest["prerequisites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        commands,
        ["gh", "slackdump", "sqlite3", "claude", "devin", "codex"]
    );
}

#[test]
fn the_manifest_declares_the_groups_and_row_actions_wooper_status_uses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = read_json(&root.join("prompting-time-plugin.json"));
    let status = &manifest["status"];
    let mut groups: Vec<&Value> = status["groups"].as_array().unwrap().iter().collect();
    groups.sort_by_key(|g| g["order"].as_i64());
    let got: Vec<(&str, bool)> = groups
        .iter()
        .map(|g| (g["id"].as_str().unwrap(), g["needs_you"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("ready", true),
            ("look", true),
            ("failed", true),
            ("not-reviewed", false),
            ("reviewing", false),
            ("waiting", false),
            ("parked", false),
            ("done", false),
            ("local", false)
        ]
    );
    let actions = manifest["actions"].as_array().unwrap();
    let names: Vec<&str> = actions
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
    // Prompting Time runs a row action without its confirmation flow only when it needs none.
    for name in status["item_actions"].as_array().unwrap() {
        let action = actions.iter().find(|a| &a["name"] == name).unwrap();
        assert_eq!(action["confirm"], false, "{name}");
    }
    // Each blocker's action is one the manifest declares.
    assert!(names.contains(&"check"));
    // Each action's command is one bin/wooper takes.
    let w = Wooper::new();
    for action in actions {
        let command: Vec<&str> = action["command"].as_array().unwrap()[1..]
            .iter()
            .map(|a| a.as_str().unwrap())
            .take(1)
            .collect();
        let mut help = command.clone();
        help.push("--help");
        w.ok(&help);
    }
}

#[test]
fn each_agents_cli_is_needed_only_when_a_job_runs_on_it_and_the_page_speaks_the_manifests_protocol()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = read_json(&root.join("prompting-time-plugin.json"));
    let conditional: Vec<Value> = manifest["prerequisites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p.get("only_when").is_some())
        .map(|p| json!([p["command"], p["only_when"]]))
        .collect();
    let programs =
        ["slackdump", "sqlite3"].map(|p| json!([p, {"setting": "programs", "value": p}]));
    let agents =
        ["claude", "devin", "codex"].map(|a| json!([a, {"setting": "runs_on", "value": a}]));
    assert_eq!(conditional, [&programs[..], &agents[..]].concat());
    // settings get prints runs_on, the CLI each job runs on, and programs, the Slack poll's with
    // [slack], which the manifest's only_when reads.
    let w = Wooper::new();
    w.set_config("poll = \"claude\"", "poll = \"codex\"");
    let settings: Value = serde_json::from_str(&w.ok(&["settings", "get"])).unwrap();
    assert_eq!(
        settings["runs_on"],
        json!({"review": "claude", "ask": "claude", "poll": "codex", "rewrite_places": "claude", "swarm": "claude"})
    );
    assert_eq!(
        settings["programs"],
        json!({"slack_poll": "slackdump", "slack_search": "sqlite3"})
    );
    assert!(root.join("page/index.html").exists());
    // The page speaks to Prompting Time through solid-ditto/plugin-page's connectHost, whose protocol
    // version page/src/protocol.test.ts checks against the manifest's page.protocol.
    let store = fs::read_to_string(root.join("page/src/store.ts")).unwrap();
    assert!(store.contains("connectHost") && store.contains("from \"solid-ditto/plugin-page\""));
    let checked = fs::read_to_string(root.join("page/src/protocol.test.ts")).unwrap();
    assert!(checked.contains("expect(PROTOCOL_VERSION).toBe(manifest.page.protocol)"));
}

#[test]
fn select_starts_what_the_user_asked_for_then_github_requests_then_the_recheck_list_then_slack() {
    let w = Wooper::new();
    let head = |n: i64| format!("{n:0>40}");
    let item = |pr: i64, source: &str| {
        let mut item = work_item("sample-org/plain-repo", pr, &head(pr));
        item["source"] = json!(source);
        item
    };
    // The poll's items, in the poll's order: two Slack asks, two GitHub requests, and a Slack ask of a
    // PR the user reran, whose record says retry.
    let (ask1, request2, ask3, request4, rerun8) = (
        item(1, "slack_ask"),
        item(2, "github_request"),
        item(3, "slack_ask"),
        item(4, "github_request"),
        item(8, "slack_ask"),
    );
    poll_output(
        &w,
        vec![
            ask1.clone(),
            request2.clone(),
            ask3.clone(),
            rerun8.clone(),
            request4.clone(),
        ],
    );
    let record = w.state.join("prs/sample-org-plain-repo-8");
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join(format!("{}.first_review.json", head(8))),
        r#"{"status": "retry", "failures": 0, "started_at": "2031-07-27T01:00:00+00:00"}"#,
    )
    .unwrap();
    // The recheck list: a wooper request's stack of #6 then #5, which the list holds by number, and
    // a failed Slack ask's retry.
    let stack = json!({"size": 2, "prs": [{"repo": "sample-org/plain-repo", "pr": 6},
                                          {"repo": "sample-org/plain-repo", "pr": 5}]});
    let in_stack = |pr: i64, position: i64| {
        let mut item = item(pr, "request");
        item["stack"] = stack.clone();
        item["stack"]["position"] = json!(position);
        item
    };
    let (top5, bottom6, retry7) = (in_stack(5, 2), in_stack(6, 1), item(7, "slack_ask"));
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    for listed in [&top5, &bottom6, &retry7] {
        fs::write(
            w.state.join(format!(
                "rechecks/sample-org-plain-repo-{}.json",
                listed["pr"]
            )),
            listed.to_string(),
        )
        .unwrap();
    }
    let (work, _) = selected(&w);
    let prs: Vec<&Value> = work.iter().map(|i| &i["pr"]).collect();
    assert_eq!(prs, [8, 6, 5, 2, 4, 7, 1, 3]);
    assert_eq!(
        work,
        [
            rerun8, bottom6, top5, request2, request4, retry7, ask1, ask3
        ]
    );
}

#[test]
fn check_overview_prints_each_part_wooper_would_change_and_fails_until_none_is_left() {
    let w = Wooper::new();
    let run = w.root().join("run");
    fs::create_dir_all(&run).unwrap();
    // Two hunks of app.go: lines 1 to 3 and 10 to 12 in the head.
    fs::write(
        run.join("diff.patch"),
        "diff --git a/app.go b/app.go\n--- a/app.go\n+++ b/app.go\n@@ -1,2 +1,3 @@\n a\n+b\n c\n@@ -9,2 +10,3 @@\n x\n+y\n z\n",
    )
    .unwrap();
    let mut overview = json!({"verdict_reason": "v", "flow": null,
        "checked": [], "not_checked": [],
        "places": [{"id": "p1", "title": "The new lines", "does": "d", "risk": "r", "check": "c",
                    "evidence": {"kind": "read", "detail": "Read app.go."}, "path": "app.go", "start_line": 2, "end_line": 11}],
        "layers": [{"id": "l1", "title": "App", "intent": "i", "read_hint": "read",
                    "ranges": [{"path": "app.go", "start_line": 1, "end_line": 12}]}]});
    let write =
        |overview: &Value| fs::write(run.join("overview.json"), overview.to_string()).unwrap();
    let check = |path: &std::path::Path| w.run(&["check-overview", &path.to_string_lossy()]);
    write(&overview);
    let out = check(&run);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Wooper would change 2 parts of the overview. Fix each in the file, then run this again:\n\
         - places[0] (place “The new lines”): its lines 2–11 span 2 changes in the diff (1–3 and 10–12), so the walkthrough shows 2–3. Wooper trimmed it.\n\
         - layers[0].ranges[0] (layer range “App”): its lines 1–12 of app.go span 2 changes in the diff (1–3 and 10–12), so the walkthrough shows 1–3 and 10–12. Wooper split it.\n"
    );
    // With lines inside one hunk each, it passes, given the file or its run directory; it changes
    // nothing in the run directory.
    overview["places"][0]["end_line"] = json!(3);
    overview["layers"][0]["ranges"] = json!([{"path": "app.go", "start_line": 1, "end_line": 3},
                                             {"path": "app.go", "start_line": 10, "end_line": 12}]);
    write(&overview);
    for path in [run.clone(), run.join("overview.json")] {
        let out = check(&path);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "The overview keeps every rule.\n"
        );
    }
    let mut names: Vec<_> = fs::read_dir(&run)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["diff.patch", "overview.json"]);
    // An overview Wooper would drop whole says why.
    overview.as_object_mut().unwrap().remove("layers");
    write(&overview);
    let out = check(&run);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Wooper would drop the whole overview: overview lacks layers. Fix it, then run this again.\n"
    );
    fs::write(run.join("overview.json"), r#"{"summary": "s""#).unwrap();
    let out = check(&run);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .starts_with("Wooper would drop the whole overview: overview.json is not JSON: ")
    );
    // Without the overview, or without the diff beside it, it says what is missing.
    fs::remove_file(run.join("overview.json")).unwrap();
    let out = check(&run);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("wooper-check-overview: no "));
}
