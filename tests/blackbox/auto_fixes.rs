//! Black-box tests of the fixes a review starts on its own once its findings are final ([fixes]
//! auto): a full review of sample-org/plain-repo#12, whose setup script installs packages in the head
//! and leaves DB_URL for the run, with a fake claude that answers the review with findings and, as the
//! fix agent in a swarm checkout folder, fixes comment 1 on line 1.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::common::*;
use serde_json::{Value, json};

/// A nit on line 1 and a question on line 3, both on lines the PR changes.
fn nit_and_question() -> Value {
    json!([finding("1", 1, "nit"), finding("2", 3, "question")])
}

fn finding(id: &str, line: i64, kind: &str) -> Value {
    json!({"id": id, "path": "a.txt", "line": line, "side": "RIGHT", "title": format!("Line {line}"),
           "draft": format!("Line {line} is wrong."), "kind": kind})
}

/// Reviews PR 12 with [fixes] auto as auto and a review that finds findings and changes its checkout;
/// the fix agent waits while the fakes' folder holds `hold`, and fails to start when the test's folder
/// holds `no-asks`, whose setup script leaves a file where the run's asks folder goes. Returns the review's output, its run folder, and the scripts' log.
fn reviewed(w: &Whooper, auto: bool, findings: Value) -> (Output, PathBuf, PathBuf) {
    if auto {
        w.set_config("[fixes]\nauto = false\n", "[fixes]\nauto = true\n");
    }
    // The one-shot `claude -p` below runs the fix agent at auto, as in tests/blackbox/fixes.rs.
    w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nfixes_level = \"auto\"\n",
    );
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let log = w.root().join("scripts.log");
    script(
        &w.config.with_file_name("setup.sh"),
        &format!(
            "mkdir -p \"$WHOOPER_HEAD/node_modules\" && touch \"$WHOOPER_HEAD/node_modules/marker\"\necho DB_URL=postgres://x >> \"$WHOOPER_SETUP_ENV\"\necho setup >> '{}'\n[ ! -e '{}' ] || touch \"$WHOOPER_RUN/asks\"",
            log.display(),
            w.root().join("no-asks").display()
        ),
    );
    script(
        &w.config.with_file_name("teardown.sh"),
        &format!(
            "echo \"teardown $WHOOPER_HEAD $DB_URL\" >> '{}'",
            log.display()
        ),
    );
    let lines = "one\ntwo\nthree\nfour\n";
    let (item, _) = w.pull_request(
        &[("a.txt", "one\n"), (".gitignore", "node_modules/\n")],
        &[("a.txt", lines)],
    );
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "", "findings": findings,
        "approval": {"verdict": "look_first", "reason": "A nit."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
case "$*" in
  *--json-schema*) echo changed >> a.txt; touch stray ../base/stray; cat "$fakes/result.json"; exit 0 ;;
esac
case "$PWD" in
  */swarm-*/head)
    pwd >> "$fakes/cwds"
    while [ -f "$fakes/hold" ]; do sleep 0.05; done
    perl -pi -e 's/^one$/ONE/' a.txt
    git -c user.name=t -c user.email=t@example.com commit -qam "Fix: Line 1"
    mkdir -p .whooper-fixes
    printf '[{"comment": "1", "status": "fixed", "reason": "Capitalized it.", "commit": "%s", "tests_run": []}]' "$(git rev-parse HEAD)" > .whooper-fixes/fixes.json ;;
esac
echo '{"type": "result", "subtype": "success", "result": "Fixed 1."}'"#,
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (out, run, log)
}

fn err(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The PR's record of the review of its head.
fn record(w: &Whooper, run: &Path) -> Value {
    let head = read_json(&run.join("run.json"))["head_sha"]
        .as_str()
        .unwrap()
        .to_string();
    read_json(&w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    )))
}

fn run_id(run: &Path) -> String {
    run.file_name().unwrap().to_string_lossy().into_owned()
}

fn checkouts(w: &Whooper) -> PathBuf {
    w.root()
        .join("cache/whooper/checkouts/sample-org-plain-repo")
}

#[test]
fn a_review_starts_fixes_for_its_included_comments() {
    let w = Whooper::new();
    let (out, run, log) = reviewed(&w, true, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    assert!(!err(&out).contains("no automatic fixes"), "{}", err(&out));
    assert_eq!(record(&w, &run)["status"], "done");
    // The question has no fix to make.
    let sent = read_json(&run.join("fixes/1/comments.json"));
    assert_eq!(sent.as_array().unwrap().len(), 1, "{sent}");
    assert_eq!(sent[0]["id"], "1");
    let ask = crate::fixes::answered(&run, 1);
    assert_eq!(ask["fixes"], 1);
    // Its ask ended, which forgot the fix agent that held a review slot, right after its record.
    let marker = w.state.join("fixing").join(run_id(&run));
    wait_for("the fix agent's marker to go", || !marker.exists());

    // The fix agent worked in the review's checkout, moved to a swarm folder with its packages.
    let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    let head = PathBuf::from(cwds.trim());
    let folder = head.parent().unwrap();
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("swarm-"),
        "{cwds}"
    );
    assert!(head.join("node_modules/marker").is_file());
    // Without what the review changed there, in the head or the merge base.
    assert!(!head.join("stray").exists());
    assert!(folder.join("base/a.txt").is_file());
    assert!(!folder.join("base/stray").exists());
    assert!(!checkouts(&w).join("0/head").exists());
    // The review ran no teardown: its services are the folder's, which tears them down when it lets
    // the conversation go.
    assert_eq!(fs::read_to_string(&log).unwrap(), "setup\n");
    let setup = &read_json(&folder.join("ask.json"))["setup"]["env"];
    assert_eq!(setup["DB_URL"], "postgres://x", "{setup}");
    assert_eq!(setup["WHOOPER_HEAD"], head.display().to_string(), "{setup}");

    let shown: Value = serde_json::from_str(&w.ok(&["show", &run_id(&run)])).unwrap();
    assert_eq!(shown["fixes"]["jobs"][0]["status"], "done", "{shown}");
    let fix = &shown["fixes"]["comments"]["1"];
    assert_eq!(fix["status"], "fixed", "{fix}");
    let patch = fix["patch"].as_str().unwrap();
    assert!(
        patch.contains("+ONE") && !patch.contains("+changed"),
        "{fix}"
    );
}

#[test]
fn no_automatic_fixes_when_off_or_nothing_to_fix() {
    let w = Whooper::new();
    let (out, run, log) = reviewed(&w, false, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    assert_eq!(record(&w, &run)["status"], "done");
    assert!(!run.join("fixes").exists());
    // The review tore its setup down and kept its checkout.
    assert!(fs::read_to_string(&log).unwrap().contains("teardown"));
    assert!(checkouts(&w).join("0/head").is_dir());

    let w = Whooper::new();
    let (out, run, _) = reviewed(&w, true, json!([finding("2", 3, "question")]));
    assert!(out.status.success(), "{}", err(&out));
    assert!(!err(&out).contains("no automatic fixes"), "{}", err(&out));
    assert_eq!(record(&w, &run)["status"], "done");
    assert!(!run.join("fixes").exists());
}

#[test]
fn generate_fixes_is_refused_while_the_automatic_fixer_runs() {
    let w = Whooper::new();
    fs::write(w.fakes.join("hold"), "").unwrap();
    let (out, run, _) = reviewed(&w, true, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    wait_for("the fix agent", || w.fakes.join("cwds").exists());
    let refused = w.run(&["fixes", &run_id(&run)]);
    assert!(!refused.status.success());
    assert!(
        err(&refused).contains("its fix agent still runs"),
        "{}",
        err(&refused)
    );
    fs::remove_file(w.fakes.join("hold")).unwrap();
    crate::fixes::answered(&run, 1);
}

#[test]
fn a_review_with_every_swarm_folder_held_still_finishes() {
    let w = Whooper::new();
    let held: Vec<fs::File> = (0..6)
        .map(|n| {
            let folder = checkouts(&w).join(format!("swarm-{n}"));
            fs::create_dir_all(&folder).unwrap();
            let file = fs::File::open(&folder).unwrap();
            let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
            assert_eq!(unsafe { libc::flock(fd, libc::LOCK_EX) }, 0);
            file
        })
        .collect();
    let (out, run, log) = reviewed(&w, true, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    assert!(
        err(&out).contains("whooper-review: no automatic fixes in the review's checkout: every swarm checkout folder of sample-org/plain-repo is in use"),
        "{}",
        err(&out)
    );
    assert_eq!(record(&w, &run)["status"], "done");
    // The review kept its checkout and tore its setup down; the fixes start in a folder of their own
    // once one is free.
    assert!(fs::read_to_string(&log).unwrap().contains("teardown"));
    assert!(checkouts(&w).join("0/head").is_dir());
    assert!(run.join("fixes/1/comments.json").is_file());
    drop(held);
    crate::fixes::answered(&run, 1);
}

#[test]
fn a_checkout_handed_to_a_fixer_that_failed_to_start_is_let_go_at_once() {
    let w = Whooper::new();
    fs::write(w.root().join("no-asks"), "").unwrap();
    let (out, run, log) = reviewed(&w, true, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    assert!(err(&out).contains("no automatic fixes"), "{}", err(&out));
    assert_eq!(record(&w, &run)["status"], "done");
    assert!(!w.state.join("fixing").join(run_id(&run)).exists());
    // The swarm folder the review's checkout went to holds no reservation, and its services stopped.
    let folders: Vec<PathBuf> = fs::read_dir(checkouts(&w))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("swarm-")
        })
        .collect();
    let folder = folders
        .iter()
        .find(|f| f.join("head/node_modules/marker").is_file())
        .unwrap_or_else(|| panic!("no handed-over folder in {folders:?}"));
    assert!(!folder.join("ask.json").exists());
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!(
            "setup\nteardown {} postgres://x\n",
            folder.join("head").display()
        )
    );
}

#[test]
fn a_new_head_is_reviewed_while_the_last_reviews_fixer_still_runs() {
    let w = Whooper::new();
    fs::write(w.fakes.join("hold"), "").unwrap();
    let (out, first, _) = reviewed(&w, true, nit_and_question());
    assert!(out.status.success(), "{}", err(&out));
    wait_for("the fix agent", || w.fakes.join("cwds").exists());
    // The PR gets a new head.
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "pr-12"]);
    fs::write(origin.join("b.txt"), "new\n").unwrap();
    w.git(&origin, &["add", "b.txt"]);
    w.git(&origin, &["commit", "--quiet", "-m", "more"]);
    let head = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    let item = w.root().join("item2.json");
    fs::write(
        &item,
        work_item("sample-org/plain-repo", 12, &head).to_string(),
    )
    .unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(out.status.success(), "{}", err(&out));
    let second = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_ne!(second, first);
    assert_eq!(record(&w, &second)["status"], "done");
    // It carried in the first review's comments, so it starts a fixer of its own beside the first.
    assert!(
        err(&out).contains("started fixing as ask 1"),
        "{}",
        err(&out)
    );

    // The first review's fixer, released, still finishes, and its fix is saved under its run, as
    // the second's is under its own.
    fs::remove_file(w.fakes.join("hold")).unwrap();
    for run in [&first, &second] {
        crate::fixes::answered(run, 1);
        let shown: Value = serde_json::from_str(&w.ok(&["show", &run_id(run)])).unwrap();
        assert_eq!(shown["fixes"]["jobs"][0]["status"], "done", "{shown}");
        let fix = &shown["fixes"]["comments"]["1"];
        assert_eq!(fix["status"], "fixed", "{fix}");
        assert!(fix["patch"].as_str().unwrap().contains("+ONE"), "{fix}");
    }
}

#[test]
fn a_review_on_a_provider_starts_its_fixes_in_a_swarm_folder_on_this_mac() {
    let p =
        crate::env_reviews::OnProvider::new(Some(crate::env_reviews::environment("true", "true")));
    p.w.set_config("[fixes]\nauto = false\n", "[fixes]\nauto = true\n");
    p.w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nfixes_level = \"auto\"\n",
    );
    p.w.fake_claude("");
    let mut result = read_json(&p.w.fakes.join("result.json"));
    result["structured_output"]["findings"] = json!([finding("1", 1, "nit")]);
    fs::write(p.w.fakes.join("result.json"), result.to_string()).unwrap();
    // The review on the provider, and the fix agent, which records where it runs.
    p.w.fake(
        "claude",
        r#"fakes="${0%/*}"
case "$*" in
  *--json-schema*) cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md"; cat "$fakes/result.json" ;;
  *) pwd >> "$fakes/cwds"; echo '{"type": "result", "subtype": "success", "result": "Checked."}' ;;
esac"#,
    );
    let out = p.review();
    let run = crate::env_reviews::reviewed(&out);
    assert!(
        err(&out).contains("started fixing as ask 1"),
        "{}",
        err(&out)
    );
    assert!(!err(&out).contains("no automatic fixes"), "{}", err(&out));
    let ask = crate::fixes::answered(&run, 1);
    assert_eq!(ask["fixes"], 1);
    // The ask prepared a swarm folder of its own on this Mac: the review had no checkout to hand over.
    let cwds = fs::read_to_string(p.w.fakes.join("cwds")).unwrap();
    let head = PathBuf::from(cwds.trim());
    assert!(head.starts_with(checkouts(&p.w)), "{cwds}");
    let folder = head
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy();
    assert!(folder.starts_with("swarm-"), "{cwds}");
}
