//! Black-box tests of the commands that run agents and git: review, ask, fetch, poll, round, and run,
//! with fake gh, slackdump, and claude, and a local origin for the PR.

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

fn review(w: &Whooper, item: &std::path::Path) -> (std::process::Output, PathBuf) {
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (out, run)
}

fn err(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// [[review.skill_sets]] picks skills by the files the PR changes: a PR with a file under the rule
/// and one outside it loads both lists, run.json records them for the asks, and the prompt says
/// which list goes with which files.
#[test]
fn a_review_loads_the_skills_its_changed_files_take_and_records_them() {
    let w = Whooper::new();
    w.set_config(
        "[schedule]",
        "[[review.skill_sets]]\npaths = [\"web/**\"]\nskills = [\"frontend-review\"]\n\n[schedule]",
    );
    let (item, _) = w.pull_request(
        &[("app.py", "x = 1\n"), ("web/a.ts", "export const a = 1;\n")],
        &[("app.py", "x = 2\n"), ("web/a.ts", "export const a = 2;\n")],
    );
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert_eq!(
        read_json(&run.join("run.json"))["review_skills"],
        json!(["frontend-review", "review-skill", "language-skill"])
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains("Use `frontend-review` for the files matching `web/**`, and `review-skill`, `language-skill` for the other files."),
        "{prompt}"
    );
}

#[test]
fn a_review_keeps_its_diff_findings_and_connections_and_cleans_up() {
    let w = Whooper::new();
    let (item, merge_base) = w.pull_request(
        &[(
            "app.py",
            "def total(cart):\n    return 1\n\n\ndef caller():\n    return total(None)\n",
        )],
        &[(
            "app.py",
            "def total(cart):\n    return 2\n\n\ndef caller():\n    return total(None)\n",
        )],
    );
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\"; [ -z \"$GH_TOKEN\" ] && [ \"$GIT_SSH_COMMAND\" = false ] && pwd > \"$WHOOPER_RUN/cwd.txt\";");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(
        fs::read_to_string(run.join("diff.patch"))
            .unwrap()
            .contains("+    return 2")
    );
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (
            ran["merge_base"].as_str().unwrap(),
            ran["agent"].as_str().unwrap()
        ),
        (merge_base.as_str(), "claude")
    );
    assert_eq!(read_json(&run.join("findings.json"))["status"], "reviewed");
    assert!(
        fs::read_to_string(run.join("cwd.txt"))
            .unwrap()
            .trim()
            .ends_with("/head")
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(
            "- Pull request: https://github.com/sample-org/plain-repo/pull/12, base main."
        )
    );
    let connections = read_json(&run.join("connections.json"));
    let edges = connections["edges"].as_array().unwrap();
    assert_eq!(edges[0]["from"], "app.py:caller");
    assert_eq!(edges[0]["to"], "app.py:total");
    assert_eq!(edges[0]["found_by"], "name_search");
    assert!(!run.join("head").exists() && !run.join("base").exists() && !run.join("tmp").exists());
    assert!(!w.state.join("locks/sample-org-plain-repo-12").exists());
    let record = fs::read_dir(w.state.join("prs/sample-org-plain-repo-12"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(read_json(&record)["status"], "done");
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["outcome"], "reviewed");
}

#[test]
fn a_review_saves_the_files_its_places_name_with_6_lines_around_each_change_as_places_patch() {
    let w = Whooper::new();
    let lines = |changed: usize, to: &str| {
        (1..=30)
            .map(|n| {
                if n == changed {
                    format!("{to}\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>()
    };
    let (item, _) = w.pull_request(
        &[("a.txt", &lines(0, "")), ("b.txt", "1\n")],
        &[("a.txt", &lines(15, "fifteen")), ("b.txt", "2\n")],
    );
    let place = |id: &str, path: &str, start: i64, end: i64| {
        json!({"id": id, "title": id, "reason": "r", "evidence": {"kind": "read", "detail": "d"},
            "path": path, "start_line": start, "end_line": end})
    };
    let range = |path: &str, start: i64, end: i64| json!({"path": path, "start_line": start, "end_line": end});
    let overview = json!({"summary": "s", "verdict_reason": "v", "before_after": [], "flow": null,
        "checked": [], "not_checked": [],
        "places": [place("p1", "a.txt", 12, 15)],
        "layers": [{"id": "l1", "title": "All", "intent": "i", "read_hint": "read",
                    "ranges": [range("a.txt", 12, 18), range("b.txt", 1, 1)]}]});
    fs::write(w.fakes.join("overview.json"), overview.to_string()).unwrap();
    w.fake_claude("cp \"${0%/*}/overview.json\" \"$WHOOPER_RUN/overview.json\";");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(run.join("overview.json").exists(), "{}", err(&out));
    let patch = fs::read_to_string(run.join("places.patch")).unwrap();
    // a.txt's change at line 15 shows lines 9 to 21, where diff.patch shows 12 to 18; b.txt, which no
    // place names, is left out.
    assert!(patch.starts_with("diff --git a/a.txt b/a.txt\n"), "{patch}");
    assert!(
        patch.contains("@@ -9,13 +9,13 @@ line 8\n line 9\n"),
        "{patch}"
    );
    assert!(
        patch.ends_with(
            "-line 15\n+fifteen\n line 16\n line 17\n line 18\n line 19\n line 20\n line 21\n"
        ),
        "{patch}"
    );
    assert!(!patch.contains("b.txt"), "{patch}");
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["places_patch"], json!(patch));
}

#[test]
fn a_setup_script_that_cannot_reach_docker_stops_the_review_names_the_cause_and_the_teardown_runs()
{
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        "echo 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock' >&2\nexit 1",
    );
    let torn = w.root().join("torn");
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        &format!("echo \"$WHOOPER_RUN_ID\" > '{}'", torn.display()),
    );
    let (out, run) = review(&w, &item);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        fs::read_to_string(run.join("failure.txt"))
            .unwrap()
            .contains("setup.sh failed: Cannot connect to the Docker daemon")
    );
    assert_eq!(
        read_json(&run.join("failure.json"))["id"],
        "docker_unavailable"
    );
    assert_eq!(
        fs::read_to_string(&torn).unwrap().trim(),
        run.file_name().unwrap().to_str().unwrap()
    );
    let status = w.status();
    assert_eq!(status["blocked"]["id"], "docker_unavailable");
}

#[test]
fn the_run_keeps_what_the_setup_and_teardown_scripts_print_and_a_failed_setup_shows_its_last_lines()
{
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let setup = w.config.parent().unwrap().join("setup.sh");
    script(
        &setup,
        "echo 'Databases: starting'\nfor i in $(seq 25); do echo \"step $i\" >&2; done\nexit 1",
    );
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        "echo 'removed the containers'\necho 'no such container' >&2",
    );
    let (out, run) = review(&w, &item);
    assert_eq!(out.status.code(), Some(1));
    let steps = |from: usize| {
        (from..=25)
            .map(|i| format!("step {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        fs::read_to_string(run.join("setup.log")).unwrap(),
        format!(
            "--- stdout ---\nDatabases: starting\n--- stderr ---\n{}\n",
            steps(1)
        )
    );
    let log = run.join("setup.log");
    assert_eq!(
        fs::read_to_string(run.join("failure.txt")).unwrap(),
        format!(
            "{} failed: step 25\n\nThe last lines of {}, which holds all it printed:\n{}\n",
            setup.display(),
            log.display(),
            steps(6)
        )
    );
    let failure = read_json(&run.join("failure.json"));
    assert_eq!(
        (&failure["id"], &failure["log"], &failure["detail"]),
        (
            &json!("setup_failed"),
            &json!("setup.log"),
            &json!(steps(6))
        )
    );
    assert_eq!(
        fs::read_to_string(run.join("teardown.log")).unwrap(),
        "--- stdout ---\nremoved the containers\n--- stderr ---\nno such container\n"
    );
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["failure_log"], json!(log.display().to_string()));
    assert!(shown["failure"].as_str().unwrap().ends_with("step 25\n"));
    assert_eq!(w.status()["blocked"]["id"], "setup_failed");

    // A setup script that succeeds leaves its log too, and its stdout goes into the prompt. Run IDs go
    // by the second, so the next review may get the same run directory.
    fs::remove_dir_all(&run).unwrap();
    script(
        &setup,
        "echo 'checking the tools' >&2\necho 'Databases: none.'",
    );
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert_eq!(
        fs::read_to_string(run.join("setup.log")).unwrap(),
        "--- stdout ---\nDatabases: none.\n--- stderr ---\nchecking the tools\n"
    );
    assert!(
        fs::read_to_string(run.join("prompt.md"))
            .unwrap()
            .contains("- Repository setup: Databases: none.\n")
    );
    assert!(
        !run.join("failure.txt").exists(),
        "{:?}",
        fs::read_to_string(run.join("failure.txt"))
    );
    assert!(run.join("teardown.log").is_file());
}

#[test]
fn a_review_of_a_repo_without_a_clone_or_table_fails_with_its_cause() {
    let w = Whooper::new();
    let item = w.root().join("item.json");
    fs::write(
        &item,
        work_item("sample-org/plain-repo", 12, &"a".repeat(40)).to_string(),
    )
    .unwrap();
    let (out, run) = review(&w, &item);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        read_json(&run.join("failure.json"))["id"],
        "repo_not_configured"
    );
    fs::write(
        &item,
        work_item("other-org/repo", 12, &"a".repeat(40)).to_string(),
    )
    .unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(err(&out).contains("other-org/repo has no [repos.\"other-org/repo\"] table"));
    assert!(out.stdout.is_empty());
}

#[test]
fn findings_that_do_not_fit_move_aside_and_an_overview_in_findings_moves_to_overview_json() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    fs::write(
        w.fakes.join("result.json"),
        json!({"type": "result", "subtype": "success",
        "structured_output": {"status": "nope", "overview": {"summary": "x"}}})
        .to_string(),
    )
    .unwrap();
    let (out, run) = review(&w, &item);
    assert_eq!(out.status.code(), Some(1));
    assert!(run.join("findings.invalid.json").exists());
    assert!(err(&out).contains("moved the overview in the run's findings.json to overview.json"));
    assert_eq!(
        read_json(&run.join("failure.json"))["id"],
        "agent_no_findings"
    );
    assert!(run.join("overview.invalid.json").exists());
}

/// A left-out candidate that breaks the schema is skipped on its own and never fails the run, as
/// one bad part of an overview never drops the rest.
#[test]
fn a_bad_left_out_candidate_is_skipped_and_the_review_still_finishes() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    let good = json!({"id": "d1", "path": "a.txt", "line": 1, "side": "RIGHT", "title": "Maybe rename",
        "body": "**nit:** The name could be clearer.", "reason": "The README already explains it."});
    let no_reason = json!({"id": "d2", "path": "a.txt", "side": "RIGHT", "title": "No reason",
        "body": "**question:** Why?"});
    fs::write(
        w.fakes.join("result.json"),
        json!({"type": "result", "subtype": "success", "structured_output": {
            "status": "reviewed", "skip_reason": "", "findings": [], "dropped": [good, no_reason],
            "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}})
        .to_string(),
    )
    .unwrap();
    let (out, run) = review(&w, &item);
    assert_eq!(out.status.code(), Some(0), "{}", err(&out));
    assert!(
        err(&out).contains("skipped the left-out comment at dropped[1]: dropped[1] lacks reason"),
        "{}",
        err(&out)
    );
    assert!(!run.join("findings.invalid.json").exists());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
    assert_eq!(shown["outcome"], "reviewed");
    assert_eq!(shown["findings"]["dropped"][0]["id"], "d1");
    assert_eq!(shown["findings"]["dropped"].as_array().unwrap().len(), 1);
    assert_eq!(shown["dropped_problems"][0]["at"], "dropped[1]");
}

#[test]
fn a_review_refuses_a_pr_a_live_review_holds_and_takes_over_a_stale_lock() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let lock = w.state.join("locks/sample-org-plain-repo-12");
    let mut holder = w.holder("whooper-review");
    w.hold(&lock, holder.id());
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(err(&out).contains(&format!(
        "process {} is already reviewing sample-org/plain-repo#12",
        holder.id()
    )));
    assert_eq!(
        fs::read_to_string(lock.join("pid")).unwrap(),
        format!("{}\n", holder.id())
    );
    holder.kill().unwrap();
    holder.wait().unwrap();
    let mut other = w.holder("sleeper");
    fs::write(lock.join("pid"), format!("{}\n", other.id())).unwrap();
    w.fake_claude("");
    let (out, _) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(!lock.exists());
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn a_review_of_a_repo_with_no_clone_says_so_and_no_wait_for_the_clones_lock() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    fs::remove_dir_all(w.root().join("cache/whooper/repos/sample-org-plain-repo")).unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("no clone of sample-org/plain-repo"), "{err}");
    assert!(!err.contains("held the lock"), "{err}");
}

#[test]
fn a_review_counts_as_reviewed_once_its_findings_are_written_while_its_teardown_runs() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    let (tearing, gate) = (w.root().join("tearing"), w.root().join("gate"));
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nteardown = \"teardown.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        &format!(
            "touch '{}'\nfor i in $(seq 1200); do [ -e '{}' ] && exit 0; sleep 0.05; done",
            tearing.display(),
            gate.display()
        ),
    );
    let mut review = w
        .command(&["review", item.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn_locked()
        .unwrap();
    wait_for("the teardown script", || tearing.exists());
    let run_id = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", &run_id])).unwrap();
    assert_eq!(shown["outcome"], "reviewed", "{shown}");
    let records = w.state.join("prs/sample-org-plain-repo-12");
    let record = fs::read_dir(&records)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(read_json(&record)["status"], "done");
    // The lock stays until the cleanup ends, so no other review of the PR starts meanwhile.
    let lock = w.state.join("locks/sample-org-plain-repo-12");
    assert!(lock.join("pid").exists());
    fs::write(&gate, "").unwrap();
    assert_eq!(ends(&mut review, 30), Some(0));
    assert!(!lock.exists());
}

/// A PR that adds a branch to a Go function whose test runs only the other one.
fn go_pr_with_an_untested_line(w: &Whooper) -> PathBuf {
    let base = [
        ("go.mod", "module example.com/p\n\ngo 1.21\n"),
        (
            "p/p.go",
            "package p\n\nfunc Clamp(n int) int {\n\treturn n\n}\n",
        ),
        (
            "p/p_test.go",
            "package p\n\nimport \"testing\"\n\nfunc TestClamp(t *testing.T) { Clamp(1) }\n",
        ),
    ];
    let head = [(
        "p/p.go",
        "package p\n\nfunc Clamp(n int) int {\n\tif n > 100 {\n\t\treturn 100\n\t}\n\treturn n\n}\n",
    )];
    w.pull_request(&base, &head).0
}

#[test]
fn a_pr_review_leaves_out_test_gaps_and_mutation_unless_review_skip_says_otherwise() {
    let w = Whooper::new();
    let item = go_pr_with_an_untested_line(&w);
    w.fake_claude("");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    // Mutation writes its lines into test_gaps.json, so neither step ran.
    assert!(!run.join("test_gaps.json").exists());
    // The facts name no test_gaps.json, which the prompt's places rule reads only when they do.
    assert!(
        !fs::read_to_string(run.join("prompt.md"))
            .unwrap()
            .contains("\n- test_gaps.json:")
    );
}

#[test]
fn a_go_review_starts_its_run_at_once_and_the_run_reads_test_gaps_json_once_it_appears() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    // The PR's test waits until the run started, so the test-gaps step can't end before it.
    let started = w.root().join("run-started");
    let base = [
        ("go.mod", "module example.com/p\n\ngo 1.21\n"),
        (
            "p/p.go",
            "package p\n\nfunc Clamp(n int) int {\n\treturn n\n}\n",
        ),
    ];
    let test = format!(
        "package p\n\nimport (\n\t\"os\"\n\t\"testing\"\n\t\"time\"\n)\n\nfunc TestClamp(t *testing.T) {{\n\tfor i := 0; i < 600; i++ {{\n\t\tif _, err := os.Stat({:?}); err == nil {{\n\t\t\tbreak\n\t\t}}\n\t\ttime.Sleep(100 * time.Millisecond)\n\t}}\n\tClamp(1)\n}}\n",
        started.display().to_string()
    );
    let head = [
        (
            "p/p.go",
            "package p\n\nfunc Clamp(n int) int {\n\tif n > 100 {\n\t\treturn 100\n\t}\n\treturn n\n}\n",
        ),
        ("p/p_test.go", test.as_str()),
    ];
    let item = w.pull_request(&base, &head).0;
    // The run notes whether test_gaps.json was there as it started, waits for it as the prompt says
    // to look again, keeps what it read, and changes it.
    w.fake_claude(&format!(
        "[ -e \"$WHOOPER_RUN/test_gaps.json\" ] && touch \"$WHOOPER_RUN/early\"; touch '{}'; i=0; while [ ! -e \"$WHOOPER_RUN/test_gaps.json\" ] && [ $i -lt 6000 ]; do sleep 0.1; i=$((i+1)); done; cp \"$WHOOPER_RUN/test_gaps.json\" \"$WHOOPER_RUN/seen.json\"; echo changed > \"$WHOOPER_RUN/test_gaps.json\";",
        started.display()
    ));
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(!run.join("early").exists());
    let gaps = read_json(&run.join("seen.json"));
    assert_eq!(
        read_json(&run.join("test_gaps.json"))["lines"],
        gaps["lines"]
    );
    assert_eq!(gaps["measured"], true, "{gaps}");
    assert_eq!(
        gaps["lines"],
        json!([{"path": "p/p.go", "line": 5, "status": "not_run"}])
    );
    assert_eq!(
        gaps["summary"],
        json!({"changed_lines": 2, "run": 1, "not_run": 1})
    );
    // The facts say the file will be there, and, as the step runs the tests in the head's worktree
    // here, to leave that worktree alone until it is.
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!(
            "\n- test_gaps.json: {}, the changed Go, JavaScript, and TypeScript lines no test ran. Whooper measures them while you review, within its 10-minute limit, and the file appears there once it is done. Read it before you write your final findings: if it isn't there yet, go on with the review and look again just before you finish; if it still isn't there, finish without it rather than wait for it. Whooper runs the tests in the head worktree, so until the file is there, don't edit or add files in the head worktree.\n",
            run.join("test_gaps.json").display()
        )),
        "{prompt}"
    );
}

#[test]
fn a_review_of_a_diff_test_gaps_measures_nothing_of_names_no_test_gaps_json() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    let item = w
        .pull_request(
            &[("tool.py", "def f():\n    return 1\n")],
            &[("tool.py", "def f():\n    return 2\n")],
        )
        .0;
    w.fake_claude("");
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(!run.join("test_gaps.json").exists());
    // No file would appear, so the facts promise none, nor ask the run to leave the head alone.
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(!prompt.contains("\n- test_gaps.json:"), "{prompt}");
}

#[test]
fn a_reviews_test_gaps_step_stops_at_review_test_gaps_minutes() {
    let w = Whooper::new();
    // 3 seconds, which the PR's test, sleeping a minute, runs past.
    w.set_config(
        "sessions = 1\n",
        "sessions = 1\nskip = []\ntest_gaps_minutes = 0.05\n",
    );
    let base = [
        ("go.mod", "module example.com/p\n\ngo 1.21\n"),
        (
            "p/p.go",
            "package p\n\nfunc Clamp(n int) int {\n\treturn n\n}\n",
        ),
        (
            "p/p_test.go",
            "package p\n\nimport (\n\t\"testing\"\n\t\"time\"\n)\n\nfunc TestClamp(t *testing.T) { time.Sleep(time.Minute); Clamp(1) }\n",
        ),
    ];
    let head = [(
        "p/p.go",
        "package p\n\nfunc Clamp(n int) int {\n\tif n > 100 {\n\t\treturn 100\n\t}\n\treturn n\n}\n",
    )];
    let item = w.pull_request(&base, &head).0;
    w.fake_claude("");
    let started = Instant::now();
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(started.elapsed() < Duration::from_secs(50));
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(
        (&gaps["measured"], &gaps["reason"]),
        (
            &json!(false),
            &json!("The tests ran past Whooper's 3-second limit.")
        ),
        "{gaps}"
    );
}

#[test]
fn an_ask_starts_a_conversation_and_refuses_what_it_cannot_ask_about() {
    let w = Whooper::new();
    let id = "20310727T010246Z-12";
    w.finished_run(
        id,
        "sample-org/plain-repo",
        12,
        findings(vec![finding("1", "**nit:** x")], "look_first"),
    );
    // A question about a review that ran on this Mac starts an Ask conversation, which whooper run's
    // host answers (tests/blackbox/ask_chat.rs, which also has the time limit of each turn); each is
    // listed with what it is about.
    w.ok(&["ask", id, "Why?"]);
    w.ok(&["ask", id, "And {this}?", "--finding", "1"]);
    let chats = || -> Vec<Value> {
        let shown: Value = serde_json::from_str(&w.ok(&["show", id, "--asks"])).unwrap();
        shown["chats"].as_array().unwrap().clone()
    };
    assert_eq!(chats().len(), 2);
    assert_eq!(
        (
            &chats()[1]["finding"],
            &chats()[1]["chat"]["items"][0]["text"]
        ),
        (&json!("1"), &json!("And {this}?"))
    );
    let out = w.run(&["ask", id, "Q", "--finding", "9"]);
    assert!(err(&out).contains("the run has no finding 9; its findings are 1"));
    let mut holder = w.holder("whooper-review");
    let lock = w.state.join("locks/sample-org-plain-repo-12");
    w.hold(&lock, holder.id());
    fs::write(lock.join("run_id"), id).unwrap();
    assert!(err(&w.run(&["ask", id, "Q"])).contains("the review is still running"));
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(chats().len(), 2);
}

pub(crate) fn fake_github_and_slack(w: &Whooper, prs: &[Value], posts: Value, answer: Value) {
    for p in prs {
        let name = p["url"]
            .as_str()
            .unwrap()
            .trim_start_matches("https://github.com/")
            .replace('/', "-");
        fs::write(w.fakes.join(format!("{name}.json")), p.to_string()).unwrap();
    }
    let requested: Vec<&str> = prs
        .iter()
        .filter(|p| p["reviewRequests"]["totalCount"] != 0)
        .map(|p| p["url"].as_str().unwrap())
        .collect();
    fs::write(w.fakes.join("requested"), requested.join("\n") + "\n").unwrap();
    w.fake("gh", &format!("case \"$*\" in\n  \"search prs user-review-requested:sam-example --owner example-org\"*) cat \"${{0%/*}}/requested\" ;;\n  \"search prs \"*) ;;\n{GH_PULL_REQUESTS}  *) exit 1 ;;\nesac"));
    fs::write(
        w.fakes.join("dump.json"),
        json!({"messages": posts}).to_string(),
    )
    .unwrap();
    w.fake("slackdump", FAKE_SLACKDUMP);
    fs::write(
        w.fakes.join("answer.json"),
        json!({"type": "result", "subtype": "success", "structured_output": answer}).to_string(),
    )
    .unwrap();
    w.fake("claude", "cat \"${0%/*}/answer.json\"");
}

#[test]
fn fetch_and_poll_list_review_requests_and_slack_asks() {
    let w = Whooper::new();
    let ts = format!("{}.000100", jiff::Timestamp::now().as_second());
    let posts = json!([{"ts": ts, "user": "U1", "text": "<@U0000000000> please look at https://github.com/example-org/example-repo/pull/7"}]);
    let answer = json!({"asks": [{"ts": ts, "pr_urls": ["https://github.com/example-org/example-repo/pull/7"], "reason": "asked"}], "not_asks": []});
    fake_github_and_slack(
        &w,
        &[pr(3, &[LOGIN], vec![]), pr(7, &[], vec![])],
        posts,
        answer,
    );
    w.ok(&["fetch"]);
    assert_eq!(
        read_json(&w.state.join("poll/github.json"))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let path = w.ok(&["poll"]);
    let items = read_json(std::path::Path::new(path.trim()));
    let found: Vec<(i64, &str)> = items["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["pr"].as_i64().unwrap(), i["source"].as_str().unwrap()))
        .collect();
    assert_eq!(found, [(7, "slack_ask"), (3, "github_request")]);
    assert!(w.state.join("poll/cursor").exists());
    let prompt = fs::read_dir(w.state.join("poll"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".prompt.md"))
        .unwrap();
    assert!(
        fs::read_to_string(prompt)
            .unwrap()
            .contains("user_id: U0000000000")
    );
}

#[test]
fn a_config_without_slack_polls_github_requests_alone_and_needs_no_slackdump() {
    let w = Whooper::new();
    fake_github_and_slack(
        &w,
        &[pr(3, &[LOGIN], vec![]), pr(7, &[], vec![])],
        json!([]),
        json!({"asks": [], "not_asks": []}),
    );
    // A poll that ran either would fail.
    w.fake("slackdump", "exit 1");
    w.fake("claude", "exit 1");
    let slack = &CONFIG[CONFIG.find("[slack]").unwrap()..CONFIG.find("[jobs]").unwrap()];
    w.set_config(slack, "");
    let settings: Value = serde_json::from_str(&w.ok(&["settings", "get"])).unwrap();
    assert_eq!(settings["programs"], json!({}));
    w.ok(&["fetch"]);
    let path = w.ok(&["poll"]);
    let items = read_json(std::path::Path::new(path.trim()));
    let found: Vec<(i64, &str)> = items["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["pr"].as_i64().unwrap(), i["source"].as_str().unwrap()))
        .collect();
    assert_eq!(found, [(3, "github_request")]);
    assert!(!w.state.join("poll/cursor").exists());
}

#[test]
fn a_codex_poll_reads_only_its_prompt_in_the_read_only_sandbox_and_answers_with_its_last_message() {
    let w = Whooper::new();
    w.set_config("poll = \"claude\"", "poll = \"codex\"");
    let ts = format!("{}.000100", jiff::Timestamp::now().as_second());
    let posts = json!([{"ts": ts, "user": "U1", "text": "<@U0000000000> please look at https://github.com/example-org/example-repo/pull/7"}]);
    let answer = json!({"asks": [{"ts": ts, "pr_urls": ["https://github.com/example-org/example-repo/pull/7"], "reason": "asked"}], "not_asks": []});
    fake_github_and_slack(&w, &[pr(7, &[], vec![])], posts, answer.clone());
    fs::write(w.fakes.join("last-message"), answer.to_string()).unwrap();
    // The answer is the run's last message, which -o writes to a file.
    w.fake(
        "codex",
        r#"f="${0%/*}"
printf '%s\n' "$@" > "$f/codex-args"
cat > "$f/codex-stdin"
prev=
for arg in "$@"; do [ "$prev" = -o ] && cp "$f/last-message" "$arg"; prev="$arg"; done
echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}'"#,
    );
    w.ok(&["fetch"]);
    let path = w.ok(&["poll"]);
    let items = read_json(std::path::Path::new(path.trim()));
    assert_eq!(items["items"][0]["pr"], 7);
    let args = fs::read_to_string(w.fakes.join("codex-args")).unwrap();
    assert!(
        args.starts_with("exec\n--json\n-c\nmodel_reasoning_effort=\"medium\"\n--ignore-user-config\n--ignore-rules\n--ephemeral\n--skip-git-repo-check\n--sandbox\nread-only\n-c\napproval_policy=\"never\"\n-c\nweb_search=\"disabled\"\n-o\n"),
        "{args}"
    );
    // The prompt goes on stdin.
    let stdin = fs::read_to_string(w.fakes.join("codex-stdin")).unwrap();
    assert!(stdin.contains("Reply with only the JSON"), "{stdin}");
}

#[test]
fn a_codex_poll_thinks_at_minimal_or_ultra_effort_when_its_effort_says_so() {
    // Codex's lowest and highest, which only Codex takes.
    for effort in ["minimal", "ultra"] {
        let w = Whooper::new();
        w.set_config("poll = \"claude\"", "poll = \"codex\"");
        w.set_config(
            "[agents.devin]",
            &format!("[agents.codex]\neffort = \"{effort}\"\n\n[agents.devin]"),
        );
        let ts = format!("{}.000100", jiff::Timestamp::now().as_second());
        let posts = json!([{"ts": ts, "user": "U1", "text": "<@U0000000000> please look at https://github.com/example-org/example-repo/pull/7"}]);
        let answer = json!({"asks": [{"ts": ts, "pr_urls": ["https://github.com/example-org/example-repo/pull/7"], "reason": "asked"}], "not_asks": []});
        fake_github_and_slack(&w, &[pr(7, &[], vec![])], posts, answer.clone());
        fs::write(w.fakes.join("last-message"), answer.to_string()).unwrap();
        w.fake(
            "codex",
            r#"f="${0%/*}"
printf '%s\n' "$@" > "$f/codex-args"
prev=
for arg in "$@"; do [ "$prev" = -o ] && cp "$f/last-message" "$arg"; prev="$arg"; done
echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}'"#,
        );
        w.ok(&["fetch"]);
        w.ok(&["poll"]);
        let args = fs::read_to_string(w.fakes.join("codex-args")).unwrap();
        assert!(
            args.starts_with(&format!(
                "exec\n--json\n-c\nmodel_reasoning_effort=\"{effort}\"\n"
            )),
            "{args}"
        );
    }
}

#[test]
fn a_poll_answer_that_leaves_out_a_post_asking_the_user_fails() {
    let w = Whooper::new();
    let ts = format!("{}.000100", jiff::Timestamp::now().as_second());
    let posts = json!([{"ts": ts, "user": "U1", "text": "<@U0000000000> https://github.com/example-org/example-repo/pull/7"}]);
    fake_github_and_slack(&w, &[], posts, json!({"asks": [], "not_asks": []}));
    w.ok(&["fetch"]);
    let out = w.run(&["poll"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(err(&out).contains(
        "the poll run left out posts that mention U0000000000 or came in a DM and link a PR, a stack, or a message"
    ));
    assert!(!w.state.join("poll/cursor").exists());
}

#[test]
fn a_round_reviews_each_selected_item_waits_after_a_cause_that_stops_every_review_and_reports() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let head = read_json(&item)["head_sha"].clone();
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        "echo 'Cannot connect to the Docker daemon' >&2; exit 1",
    );
    // One review at a time, so the second waits; tests/blackbox/parallel.rs has reviews at once.
    w.set_config(
        "timeout_minutes = 45\n",
        "timeout_minutes = 45\nlocal_parallel = 1\n",
    );
    let mut first = pr(12, &[LOGIN], vec![]);
    first["url"] = json!("https://github.com/sample-org/plain-repo/pull/12");
    first["repository"]["nameWithOwner"] = json!("sample-org/plain-repo");
    let mut second = pr(13, &[LOGIN], vec![]);
    second["url"] = json!("https://github.com/sample-org/plain-repo/pull/13");
    second["repository"]["nameWithOwner"] = json!("sample-org/plain-repo");
    first["headRefOid"] = head.clone();
    second["headRefOid"] = head;
    fake_github_and_slack(&w, &[], json!([]), json!({"asks": [], "not_asks": []}));
    for p in [&first, &second] {
        let name = p["url"]
            .as_str()
            .unwrap()
            .trim_start_matches("https://github.com/")
            .replace('/', "-");
        fs::write(w.fakes.join(format!("{name}.json")), p.to_string()).unwrap();
    }
    fs::write(w.fakes.join("requested"), "").unwrap();
    w.fake("gh", &format!("case \"$*\" in\n  \"search prs user-review-requested:sam-example --owner sample-org\"*) printf 'https://github.com/sample-org/plain-repo/pull/12\\nhttps://github.com/sample-org/plain-repo/pull/13\\n' ;;\n  \"search prs \"*) ;;\n{GH_PULL_REQUESTS}  *) exit 1 ;;\nesac"));
    let out = w.run(&["round"]);
    assert!(out.status.success(), "{}", err(&out));
    let last = read_json(&w.state.join("last-round.json"));
    assert_eq!(last["result"], "done");
    assert_eq!(
        last["reviews"],
        json!([{"pr": "sample-org/plain-repo#12", "outcome": "failed"}, {"pr": "sample-org/plain-repo#13", "outcome": "waiting"}])
    );
    let history = fs::read_to_string(w.state.join("rounds.jsonl")).unwrap();
    assert!(
        history.contains("so 1 review(s) wait for the next round"),
        "{history}"
    );
    assert!(
        fs::read_to_string(w.root().join("notifications.log"))
            .unwrap()
            .contains("Whooper: sample-org/plain-repo#12 review failed")
    );
    assert!(
        w.state
            .join("rechecks/sample-org-plain-repo-13.json")
            .exists()
    );
    assert!(!w.state.join("round.lock").exists());
}

#[test]
fn a_round_or_run_refuses_while_a_live_copy_holds_its_lock() {
    let w = Whooper::new();
    for (command, lock, says) in [
        (
            "round",
            "round.lock",
            "a round is already running, in process",
        ),
        ("run", "run.lock", "is already running Whooper"),
    ] {
        let mut holder = w.holder(&format!("whooper-{command}"));
        w.hold(&w.state.join(lock), holder.id());
        let out = w.run(&[command]);
        assert_eq!(out.status.code(), Some(1));
        assert!(err(&out).contains(says), "{}", err(&out));
        holder.kill().unwrap();
        let _ = holder.wait();
    }
}

#[test]
fn a_paused_run_skips_rounds_and_a_stop_ends_it_and_removes_its_lock() {
    let w = Whooper::new();
    let mut run = Started::spawn(
        w.command(&["run"])
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while !w.state.join("run.lock/pid").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    w.ok(&["pause"]);
    while !w.state.join("next-round").exists() || !w.state.join("rounds.jsonl").exists() {
        assert!(
            Instant::now() < deadline + Duration::from_secs(90),
            "no round"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc_kill(run.id() as i32, 15) };
    let status = run.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert!(!w.state.join("run.lock").exists());
    let history = fs::read_to_string(w.state.join("rounds.jsonl")).unwrap();
    assert!(
        history
            .lines()
            .all(|l| l.contains("\"result\":\"skipped\"") || l.contains("poll_failed")),
        "{history}"
    );
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, signal: i32) -> i32;
}
