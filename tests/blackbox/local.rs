//! Black-box tests of whooper review-local-work: a review of work in the user's checkout of
//! sample-org/plain-repo, a branch with a commit and uncommitted changes, with a fake claude.

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

/// The user's checkout of sample-org/plain-repo on branch feature: a commit that changes a.txt, then
/// an uncommitted change to b.txt and an untracked c.txt. Its origin names the repo on GitHub, as a
/// real clone's does.
fn checkout(w: &Whooper) -> PathBuf {
    w.pull_request(
        &[("a.txt", "one\n"), ("b.txt", "bee\n")],
        &[("pr.txt", "the PR\n")],
    );
    let origin = w.root().join("origin");
    let top = w.root().join("work");
    w.git(
        &w.root(),
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            top.to_str().unwrap(),
        ],
    );
    w.git(
        &top,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/sample-org/plain-repo.git",
        ],
    );
    w.git(&top, &["checkout", "--quiet", "-b", "feature"]);
    fs::write(top.join("a.txt"), "one\ntwo\n").unwrap();
    w.git(&top, &["commit", "--quiet", "-am", "Add two"]);
    fs::write(top.join("b.txt"), "bee\nsting\n").unwrap();
    fs::write(top.join("c.txt"), "new file\n").unwrap();
    top
}

fn state_of(w: &Whooper, top: &std::path::Path) -> (String, String, String) {
    (
        w.git(top, &["rev-parse", "HEAD"]),
        w.git(top, &["status", "--porcelain"]),
        w.git(top, &["for-each-ref"]),
    )
}

/// A claude whose review records its arguments and prompt, then finds one thing.
fn reviewing_claude(w: &Whooper) {
    w.fake_claude(r#"printf '%s\n' "$@" > "${0%/*}/args"; cp "$WHOOPER_RUN/prompt.md" "${0%/*}/prompt.md" 2>/dev/null;"#);
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "",
        "findings": [{"id": "1", "path": "b.txt", "line": 2, "side": "RIGHT", "kind": "caller_visible_bug",
                      "title": "sting is unhandled", "draft": "**bug:** Nothing reads sting."}],
        "approval": {"verdict": "look_first", "reason": "Finding 1 needs a fix."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    w.fake("gh", r#"echo "$@" >> "${0%/*}/gh-calls"; exit 1"#);
}

#[test]
fn a_local_review_reviews_the_branch_and_uncommitted_work_without_changing_the_checkout() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    // A node_modules linked to another checkout's, as a worktree's often is, stays out of the review;
    // an edit to a file the repo commits under a node_modules folder goes in.
    let fixture = top.join("fixtures/node_modules/pkg");
    fs::create_dir_all(&fixture).unwrap();
    fs::write(fixture.join("index.js"), "committed\n").unwrap();
    w.git(&top, &["add", "fixtures"]);
    w.git(&top, &["commit", "--quiet", "-m", "A fixture"]);
    fs::write(fixture.join("index.js"), "edited\n").unwrap();
    std::os::unix::fs::symlink(w.root(), top.join("node_modules")).unwrap();
    let before = state_of(&w, &top);

    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{stderr}{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["status"], "reviewed");
    assert_eq!(result["repo"], "sample-org/plain-repo");
    assert_eq!(result["branch"], "feature");
    assert_eq!(result["snapshot"], true);
    assert_eq!(result["verdict"], "look_first");
    assert_eq!(result["findings"][0]["title"], "sting is unhandled");
    assert_eq!(result["swarm"], json!([]));
    let run_id = result["run_id"].as_str().unwrap();
    assert!(run_id.ends_with("-local"), "{run_id}");

    // The checkout's HEAD, status, and refs are as they were.
    assert_eq!(state_of(&w, &top), before);

    // The review saw the commit, the uncommitted change, and the untracked file.
    let run = w.state.join("runs").join(run_id);
    let diff = fs::read_to_string(run.join("diff.patch")).unwrap();
    for line in ["+two", "+sting", "+new file", "+edited"] {
        assert!(diff.contains(line), "{line} in {diff}");
    }
    assert!(!diff.contains("b/node_modules"), "{diff}");
    let prompt = fs::read_to_string(w.fakes.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(
            "- Local work, not a pull request yet: branch feature in the author's checkout"
        ),
        "{prompt}"
    );
    assert!(prompt.contains("compared to origin/main"), "{prompt}");
    assert!(prompt.contains("Add two"), "{prompt}");
    assert!(
        prompt.contains("- github.json: none: local work has no pull request on GitHub"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("https://github.com/sample-org/plain-repo/pull"),
        "{prompt}"
    );

    // Nothing asked GitHub, no PR record was written, and the clone keeps the commits for asks.
    assert!(
        !w.fakes.join("gh-calls").exists(),
        "{:?}",
        fs::read_to_string(w.fakes.join("gh-calls"))
    );
    assert!(
        !w.state.join("prs").exists()
            || fs::read_dir(w.state.join("prs")).unwrap().next().is_none()
    );
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let kept = w.git(
        &clone,
        &["rev-parse", &format!("refs/whooper-local/{run_id}/head")],
    );
    assert_eq!(kept, result["head_sha"].as_str().unwrap());
    assert_ne!(kept, before.0, "the head is the snapshot, not HEAD");

    // The run reads as any review's, and lists in the group of local work.
    let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
    assert_eq!(shown["outcome"], "reviewed");
    assert_eq!(shown["run"]["local"]["branch"], "feature");
    assert_eq!(
        shown["findings"]["findings"][0]["title"],
        "sting is unhandled"
    );
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let review = listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == run_id)
        .expect("the local review is listed");
    assert_eq!(review["pr"], Value::Null);
    assert_eq!(review["local"]["branch"], "feature");
    // It ran on this Mac, so it names no provider.
    assert_eq!(review["provider"], Value::Null);
    assert_eq!(
        review["item"],
        json!({"id": run_id, "group": "local", "title": "feature · local work",
               "detail": "plain-repo · uncommitted changes · needs a look · 1 comment", "dot": "attention",
               "project": null, "updated_at": review["ended_at"], "route": format!("/reviews/{run_id}"),
               "actions": ["remove"]})
    );
    let status: Value = serde_json::from_str(&w.ok(&["status"])).unwrap();
    // The home folder, which the page's header shows as ~ at the start of the checkout's path.
    assert_eq!(status["home"], w.home.to_str().unwrap(), "{status}");
    assert!(
        status["status_v2"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(status["items"].as_array().into_iter().flatten())
            .any(|i| i["id"] == run_id && i["group"] == "local"),
        "{status}"
    );
}

#[test]
fn options_leave_out_uncommitted_work_and_set_the_reviews_model_and_skills() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--committed",
        "--model",
        "local-model",
        "--skills",
        "frontend-review",
        "--skip",
        "gaps,mutation",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["snapshot"], false);
    assert_eq!(result["head_sha"], w.git(&top, &["rev-parse", "HEAD"]));
    let run = w
        .state
        .join("runs")
        .join(result["run_id"].as_str().unwrap());
    let diff = fs::read_to_string(run.join("diff.patch")).unwrap();
    assert!(diff.contains("+two") && !diff.contains("+sting"), "{diff}");
    let args = fs::read_to_string(w.fakes.join("args")).unwrap();
    assert!(args.contains("\n--model=local-model\n"), "{args}");
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["review_skills"], json!(["frontend-review"]));
    assert_eq!(ran["local"]["skip"], json!(["gaps", "mutation"]));
}

#[test]
fn a_checkout_whose_only_change_is_a_linked_node_modules_reviews_its_head() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    w.git(&top, &["checkout", "--quiet", "--", "."]);
    w.git(&top, &["clean", "--quiet", "-fd"]);
    std::os::unix::fs::symlink(w.root(), top.join("node_modules")).unwrap();
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--skip",
        "gaps,mutation",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["snapshot"], false);
    assert_eq!(result["head_sha"], w.git(&top, &["rev-parse", "HEAD"]));
}

#[test]
fn base_takes_any_revision_such_as_the_commit_before_the_last() {
    let w = Whooper::new();
    let top = checkout(&w);
    fs::write(top.join("b.txt"), "bee\nsting\n").unwrap();
    w.git(&top, &["commit", "--quiet", "-am", "Add sting"]);
    reviewing_claude(&w);
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--base",
        "HEAD~1",
        "--committed",
        "--skip",
        "gaps,mutation",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["status"], "reviewed", "{result}");
    let run = w
        .state
        .join("runs")
        .join(result["run_id"].as_str().unwrap());
    // Only the last commit: its sting, not the commit before's two.
    let diff = fs::read_to_string(run.join("diff.patch")).unwrap();
    assert!(diff.contains("+sting") && !diff.contains("+two"), "{diff}");
}

#[test]
fn review_local_refuses_what_it_cannot_review() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let refused = |args: &[&str], says: &str| {
        let out = w.run(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains(says), "{args:?}: {stderr}");
    };
    let path = top.to_str().unwrap();
    refused(
        &["review-local-work", path, "--skip", "lint"],
        "--skip takes steps from setup, gaps, connections, examples, mutation, not lint",
    );
    refused(
        &["review-local-work", path, "--swarm", "9"],
        "--swarm takes a number of agents from 0 to 6, not 9",
    );
    // Each swarm agent takes an angle of its own; this is refused before the review, not after it.
    refused(
        &[
            "review-local-work",
            path,
            "--swarm",
            "3",
            "--swarm-angles",
            "trust,inputs",
            "--wait",
        ],
        "3 agents need 3 angles, and only 2 are chosen: trust, inputs",
    );
    refused(
        &["review-local-work", path, "--repo", "example-org/other"],
        "example-org/other has no [repos.\"example-org/other\"] table",
    );
    refused(
        &["review-local-work", path, "--base", "nope"],
        "nope names no commit",
    );
    refused(
        &["review-local-work", w.root().to_str().unwrap()],
        "is not in a git checkout",
    );
    // A checkout with nothing new since its base has nothing to review.
    w.git(&top, &["stash", "--include-untracked", "--quiet"]);
    w.git(&top, &["checkout", "--quiet", "main"]);
    refused(&["review-local-work", path], "nothing to review");
    // A checkout whose remotes name no configured repo needs --repo.
    w.git(
        &top,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/unknown/elsewhere.git",
        ],
    );
    refused(
        &["review-local-work", path],
        "names a repo in Whooper's config",
    );
    assert!(
        !w.state.join("runs").exists()
            || fs::read_dir(w.state.join("runs")).unwrap().next().is_none()
    );
}

#[test]
fn an_ask_about_a_running_local_review_finds_its_lock_and_waits() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    // While the review runs, its agent asks about it, as the page's Ask would.
    let fake = fs::read_to_string(w.fakes.join("claude")).unwrap();
    let asking = format!(
        "run=\"$WHOOPER_RUN\"; [ -n \"$run\" ] && env -u WHOOPER_RUN {} ask \"${{run##*/}}\" 'Q' 2> \"${{0%/*}}/ask-err\";",
        env!("CARGO_BIN_EXE_whooper")
    );
    let fake = fake.replacen(
        "printf '%s\\n' \"$@\" > \"${0%/*}/args\";",
        &format!("printf '%s\\n' \"$@\" > \"${{0%/*}}/args\"; {asking}"),
        1,
    );
    assert!(fake.contains(" ask "), "{fake}");
    fs::write(w.fakes.join("claude"), fake).unwrap();
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let asked = fs::read_to_string(w.fakes.join("ask-err")).unwrap();
    assert!(asked.contains("the review is still running"), "{asked}");
}

#[test]
fn a_swarm_or_capture_that_cannot_start_still_prints_the_finished_review() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    // The review's agent leaves a file where the run's asks go, so no ask can start once it ends.
    let fake = fs::read_to_string(w.fakes.join("claude")).unwrap();
    let fake = fake.replacen(
        "printf '%s\\n' \"$@\" > \"${0%/*}/args\";",
        "printf '%s\\n' \"$@\" > \"${0%/*}/args\"; [ -n \"$WHOOPER_RUN\" ] && touch \"$WHOOPER_RUN/asks\";",
        1,
    );
    assert!(fake.contains("/asks"), "{fake}");
    fs::write(w.fakes.join("claude"), fake).unwrap();
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--swarm",
        "1",
        "--capture",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["verdict"], "look_first", "{result}");
    assert_eq!(result["findings"].as_array().unwrap().len(), 1);
    assert!(
        result["swarm_error"]
            .as_str()
            .is_some_and(|e| !e.is_empty()),
        "{result}"
    );
    assert_eq!(result["capture"]["status"], "failed", "{result}");
    assert!(
        result["capture"]["problem"]
            .as_str()
            .is_some_and(|e| !e.is_empty()),
        "{result}"
    );
}

#[test]
fn swarm_starts_the_swarm_on_the_finished_review_and_wait_waits_for_its_answers() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--swarm",
        "2",
        "--swarm-angles",
        "trust,inputs",
        "--swarm-model",
        "swarm-model",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let swarm = result["swarm"].as_array().unwrap();
    let angles: Vec<&str> = swarm.iter().map(|a| a["angle"].as_str().unwrap()).collect();
    assert_eq!(angles, ["trust", "inputs"]);
    for agent in swarm {
        assert_eq!(agent["status"], "answered", "{agent}");
        assert_eq!(agent["answer"], "It stopped.");
    }
    // Each agent worked on the local review's commits, in a swarm folder of its own.
    let run = w
        .state
        .join("runs")
        .join(result["run_id"].as_str().unwrap());
    let first = read_json(&run.join(format!("asks/{}.json", swarm[0]["id"])));
    assert_eq!(first["swarm"]["model"], "swarm-model");
    let folder = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/swarm-0");
    assert_eq!(
        w.git(&folder.join("head"), &["rev-parse", "HEAD"]),
        result["head_sha"].as_str().unwrap()
    );
}

#[test]
fn a_failed_teardown_is_listed_and_cleanup_runs_it_again() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let fixed = w.root().join("fixed");
    script(
        &w.root().join("config/setup.sh"),
        "echo DB_PASSWORD=secret-pw > \"$WHOOPER_SETUP_ENV\"",
    );
    script(
        &w.root().join("config/teardown.sh"),
        &format!(
            "echo stopping db; echo \"$DB_PASSWORD\" > '{}'; [ -e '{}' ] || {{ echo 'docker: daemon not running' >&2; exit 3; }}",
            w.root().join("password").display(),
            fixed.display()
        ),
    );
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let out = w.run(&["review-local-work", top.to_str().unwrap(), "--wait"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let status: Value = serde_json::from_str(&w.ok(&["status"])).unwrap();
    let failed = &status["cleanups"][0];
    assert_eq!(failed["kind"], "review");
    assert_eq!(failed["why"], "exited 3");
    assert!(
        failed["log_tail"]
            .as_str()
            .unwrap()
            .contains("docker: daemon not running"),
        "{failed}"
    );
    // The variables stay out of the status, as they can hold the setup script's passwords.
    assert!(failed.get("env").is_none() && !status.to_string().contains("secret-pw"));
    let id = failed["id"].as_str().unwrap().to_string();

    // Run again, it fails again until its cause is fixed, then succeeds and is forgotten.
    let again = w.run(&["cleanup", &id, "--json"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&again.stderr).contains("exited 3"));
    fs::write(&fixed, "").unwrap();
    let log = PathBuf::from(failed["log"].as_str().unwrap());
    let cleaned: Value = serde_json::from_str(&w.ok(&["cleanup", &id, "--json"])).unwrap();
    assert_eq!(cleaned["cleaned"], true);
    // The record and its log go once it succeeds.
    assert!(!log.exists());
    // With the variables it ran with first.
    assert_eq!(
        fs::read_to_string(w.root().join("password")).unwrap(),
        "secret-pw\n"
    );
    let status: Value = serde_json::from_str(&w.ok(&["status"])).unwrap();
    assert_eq!(status["cleanups"], serde_json::json!([]));
}

#[test]
fn stop_ends_a_local_reviews_teardown_that_hangs() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let tearing = w.root().join("tearing");
    script(&w.root().join("config/setup.sh"), "true");
    script(
        &w.root().join("config/teardown.sh"),
        &format!("touch '{}'; exec sleep 120", tearing.display()),
    );
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let log = w.root().join("log");
    let _review = w.start(
        &["review-local-work", top.to_str().unwrap(), "--wait"],
        &log,
    );
    wait_for("the teardown", || tearing.exists());
    let id = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    let out = w.ok(&["stop", &id]);
    assert!(out.contains("stopped the teardown"), "{out}");
}

#[test]
fn skipping_setup_runs_neither_the_setup_nor_the_teardown_script() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    for name in ["setup", "teardown"] {
        script(
            &w.root().join(format!("config/{name}.sh")),
            &format!(
                "echo ran >> '{}'",
                w.root().join(format!("{name}.ran")).display()
            ),
        );
    }
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let path = top.to_str().unwrap();
    let out = w.run(&["review-local-work", path, "--skip", "setup", "--wait"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in ["setup", "teardown"] {
        assert!(!w.root().join(format!("{name}.ran")).exists(), "{name} ran");
    }
    let out = w.run(&["review-local-work", path, "--wait"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in ["setup", "teardown"] {
        assert!(
            w.root().join(format!("{name}.ran")).exists(),
            "{name} did not run"
        );
    }
}

#[test]
fn capture_runs_a_capture_agent_once_the_review_ends_and_lists_its_frames() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let review = fs::read_to_string(w.fakes.join("claude")).unwrap();
    // The capture's agent saves a text frame in .whooper-capture in its working directory, as its
    // brief asks.
    let capture = json!({"status": "captured", "summary": "The count goes up.", "frames": [
        {"title": "Count", "kind": "text", "base": "base/1.txt", "head": "head/1.txt", "how": "widgets count"}]});
    fs::write(w.fakes.join("capture.json"), capture.to_string()).unwrap();
    w.fake(
        "claude",
        &format!(
            r#"case "$*" in
  *--json-schema*) ;;
  *) dir="$PWD/.whooper-capture"
     mkdir -p "$dir/base" "$dir/head"
     printf 'count: 3\n' > "$dir/base/1.txt"
     printf 'count: 4\n' > "$dir/head/1.txt"
     cp "${{0%/*}}/capture.json" "$dir/capture.json"
     echo '{{"type": "result", "subtype": "success", "result": "Captured 1 frame."}}'
     exit 0 ;;
esac
{}"#,
            review.lines().skip(1).collect::<Vec<_>>().join("\n")
        ),
    );
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--capture",
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let capture = &result["capture"];
    assert_eq!(capture["status"], "captured", "{capture}");
    assert_eq!(capture["summary"], "The count goes up.");
    assert_eq!(
        capture["answer"],
        "Captured 1 frame.",
        "{result}\n{}",
        fs::read_to_string(
            PathBuf::from(result["run"].as_str().unwrap())
                .join(format!("asks/{}.json", capture["ask"]))
        )
        .unwrap_or_default()
    );
    assert_eq!(capture["frames"][0]["head_changed"], json!([0]));
    let folder = PathBuf::from(capture["folder"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(folder.join("head/1.txt")).unwrap(),
        "count: 4\n"
    );
    // The capture's agent is no swarm agent.
    assert_eq!(result["swarm"], json!([]));

    // Without --wait nothing would start them.
    let out = w.run(&["review-local-work", top.to_str().unwrap(), "--capture"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("--swarm and --capture start once the review ends, so they need --wait")
    );
}

#[test]
fn a_failed_local_review_leaves_status_and_the_lists_readable_and_is_never_retried() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    w.fake_claude("echo 'the agent crashed' >&2; exit 1;");
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let run_id = result["run_id"].as_str().unwrap().to_string();
    let status = w.status();
    let reviews: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let listed = reviews["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == run_id.as_str())
        .unwrap();
    assert_eq!(listed["outcome"], "failed", "{listed}");
    assert_eq!(listed["retry"], Value::Null, "{listed}");
    assert_eq!(listed["item"]["group"], "local", "{listed}");
    assert_eq!(listed["item"]["actions"], json!(["remove"]), "{listed}");
    assert!(
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == run_id.as_str())
    );
}

#[test]
fn a_local_review_whose_agent_leaves_no_findings_fails_with_why_and_does_not_crash() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    // The review's agent exits 0 but prints no result, so it leaves no findings.
    w.fake_claude("exit 0;");
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let run_id = result["run_id"].as_str().unwrap().to_string();
    let run = w.state.join("runs").join(&run_id);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(failure.contains("without findings"), "{failure}");
    let log = fs::read_to_string(run.join("whooper-review.log")).unwrap();
    assert!(!log.contains("panicked"), "{log}");
    let reviews: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let listed = reviews["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == run_id.as_str())
        .unwrap();
    assert_eq!(listed["outcome"], "failed", "{listed}");
}

#[test]
fn two_local_reviews_started_at_once_each_get_a_run_of_their_own() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    // A second checkout of the repo, on a branch of its own, so the two reviews hold separate locks.
    let other = w.root().join("other");
    w.git(
        &w.root(),
        &[
            "clone",
            "--quiet",
            top.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    w.git(
        &other,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/sample-org/plain-repo.git",
        ],
    );
    w.git(
        &other,
        &[
            "fetch",
            "--quiet",
            w.root().join("origin").to_str().unwrap(),
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    w.git(&other, &["checkout", "--quiet", "-b", "second"]);
    fs::write(other.join("d.txt"), "other work\n").unwrap();

    // Both start in the same millisecond, as two reviews started at once can.
    let children: Vec<_> = [&top, &other]
        .iter()
        .map(|folder| {
            w.command(&[
                "review-local-work",
                folder.to_str().unwrap(),
                "--wait",
                "--json",
            ])
            .env("WHOOPER_RUN_CLOCK", "2031-07-27T01:02:46.123Z")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn_locked()
            .unwrap()
        })
        .collect();
    let results: Vec<Value> = children
        .into_iter()
        .map(|child| {
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            serde_json::from_slice(&out.stdout).unwrap()
        })
        .collect();
    let ids: Vec<&str> = results
        .iter()
        .map(|r| r["run_id"].as_str().unwrap())
        .collect();
    assert_ne!(ids[0], ids[1], "{results:?}");
    for (result, (branch, line)) in results
        .iter()
        .zip([("feature", "+sting"), ("second", "+other work")])
    {
        assert_eq!(result["status"], "reviewed", "{result}");
        assert_eq!(result["branch"], branch, "{result}");
        let run_id = result["run_id"].as_str().unwrap();
        assert!(
            run_id.starts_with("20310727T0102") && run_id.ends_with("-local"),
            "{run_id}"
        );
        let run = w.state.join("runs").join(run_id);
        let ran = read_json(&run.join("run.json"));
        assert_eq!(ran["run_id"], run_id);
        assert_eq!(ran["local"]["branch"], branch);
        let diff = fs::read_to_string(run.join("diff.patch")).unwrap();
        assert!(diff.contains(line), "{line} in {diff}");
        let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
        assert_eq!(shown["outcome"], "reviewed");
        assert_eq!(shown["run"]["local"]["branch"], branch);
    }
}

#[test]
fn a_local_review_starts_no_fix_agent_with_fixes_auto_on() {
    // The fix agent would edit the review's checkout of the work under review, which the agent that
    // ran review-local-work is still changing, so a local review never starts one on its own.
    let w = Whooper::new();
    w.set_config("[fixes]\nauto = false\n", "[fixes]\nauto = true\n");
    let top = checkout(&w);
    reviewing_claude(&w);
    // A nit, which a PR review's fix agent would take (tests/blackbox/auto_fixes.rs).
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "",
        "findings": [{"id": "1", "path": "b.txt", "line": 2, "side": "RIGHT", "kind": "nit",
                      "title": "sting is unhandled", "draft": "Nothing reads sting."}],
        "approval": {"verdict": "look_first", "reason": "A nit."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["findings"][0]["title"], "sting is unhandled");
    let run = w
        .state
        .join("runs")
        .join(result["run_id"].as_str().unwrap());
    assert!(!run.join("fixes").exists());
    assert!(
        !w.state.join("fixing").exists()
            || fs::read_dir(w.state.join("fixing"))
                .unwrap()
                .next()
                .is_none()
    );
    assert!(!stderr.contains("fixes"), "{stderr}");
}

#[test]
fn a_running_local_review_lists_under_processes_and_counts_as_stuck_once_it_stalls() {
    let w = Whooper::new();
    let top = checkout(&w);
    reviewing_claude(&w);
    let out = w.run(&[
        "review-local-work",
        top.to_str().unwrap(),
        "--wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let run_id = result["run_id"].as_str().unwrap().to_string();
    // The review runs again, as a lock a live whooper review holds says, and stalled; its run.json
    // names no PR.
    let reviewer = Started::spawn(
        std::process::Command::new("sleep")
            .arg0("/x/bin/whooper review local")
            .arg("60"),
    );
    let lock = w.state.join("locks/local-plain-repo");
    fs::create_dir_all(&lock).unwrap();
    fs::write(lock.join("run_id"), format!("{run_id}\n")).unwrap();
    fs::write(lock.join("pid"), format!("{}\n", reviewer.id())).unwrap();
    fs::write(
        w.state.join("runs").join(&run_id).join("progress.json"),
        json!({"phase": "agent", "label": "Agent", "stalled_since": "2031-07-27T02:10:00Z"})
            .to_string(),
    )
    .unwrap();

    let listed: Value = serde_json::from_str(&w.ok(&["processes", "--json"])).unwrap();
    let review = listed["running"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == format!("review:{run_id}"))
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(review["title"], "Review · plain-repo");
    let stuck: Vec<&str> = listed["stuck"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(stuck, [format!("stalled:{run_id}")]);
    assert_eq!(w.status()["stuck"], 1);
}
