//! Black-box tests of the watchdog (src/watch.rs): a review's step and the command it waits on, a
//! stall's warning and its one notification, the agent started again once the connection is back,
//! at most twice, never after the user's stop, and Offline while the Mac has no connection. The
//! stall time is a few seconds here, and WHOOPER_NET_CHECK points at a fake check that says online
//! while the file fakes/online exists.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

/// A stall time of 0.04 minutes, 2.4 seconds.
const STALL: &str = "stall_minutes = 0.04";

/// The fake connection check, online while fakes/online exists.
fn net_check(w: &Whooper) -> PathBuf {
    let check = w.fakes.join("net-check");
    script(
        &check,
        &format!("[ -e '{}' ]", w.fakes.join("online").display()),
    );
    check
}

fn online(w: &Whooper, up: bool) {
    let file = w.fakes.join("online");
    if up {
        fs::write(file, "").unwrap();
    } else {
        let _ = fs::remove_file(file);
    }
}

/// whooper args with the fake connection check, as a Started, its output in log.
fn start(w: &Whooper, args: &[&str], log: &Path) -> Started {
    let out = fs::File::create(log).unwrap();
    Started::spawn(
        w.command(args)
            .env("WHOOPER_NET_CHECK", net_check(w))
            .stdout(out.try_clone().unwrap())
            .stderr(out),
    )
}

fn run(w: &Whooper, args: &[&str]) -> std::process::Output {
    let mut command: Command = w.command(args);
    command.env("WHOOPER_NET_CHECK", net_check(w));
    command.output_locked().unwrap()
}

fn notifications(w: &Whooper) -> Vec<String> {
    fs::read_to_string(w.root().join("notifications.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// A pull request of sample-org/plain-repo whose repo has a setup script.
fn with_setup(w: &Whooper, body: &str) -> PathBuf {
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(&w.config.parent().unwrap().join("setup.sh"), body);
    item
}

fn only_run(w: &Whooper) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs[0].clone()
}

#[test]
fn a_review_says_its_step_and_the_command_its_setup_waits_on_and_a_stall_offers_stop_which_is_retried()
 {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    let item = with_setup(&w, "sleep 30");
    online(&w, true);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    let status_item = |status: &Value| {
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["group"] == "reviewing")
            .cloned()
    };
    wait_for("the setup step to stall", || {
        w.status()["reviews"][0]["progress"]["stalled_since"].is_string()
    });
    let status = w.status();
    let progress = &status["reviews"][0]["progress"];
    assert_eq!(
        (&progress["phase"], &progress["label"], &progress["command"]),
        (&json!("setup"), &json!("Setup"), &json!("sleep 30")),
        "{progress}"
    );
    let row = status_item(&status).unwrap();
    assert_eq!(row["dot"], "attention", "{row}");
    assert_eq!(row["actions"], json!(["stop", "rerun", "park"]), "{row}");
    let words = row["progress_words"].as_str().unwrap();
    assert!(
        words.starts_with("No progress since ") && words.ends_with(" · waiting on sleep 30"),
        "{row}"
    );
    assert!(row["detail"].as_str().unwrap().contains(words), "{row}");
    // A step the watchdog may not restart only warns: one notification, no restart.
    assert_eq!(
        notifications(&w),
        ["Whooper: review stalled | plain-repo#12 · no progress for 0 min · waiting on sleep 30"]
    );
    let run_id = fsx_name(&only_run(&w));
    let out = run(&w, &["stop", &run_id]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("the next round retries it"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(ends(&mut review, 15), Some(130));
    let run_dir = only_run(&w);
    assert_eq!(
        read_json(&run_dir.join("failure.json"))["id"],
        "stopped_by_user"
    );
    assert!(
        fs::read_to_string(run_dir.join("failure.txt"))
            .unwrap()
            .starts_with("you stopped the review")
    );
    // On the recheck list, so the next round retries it, as any failed review.
    assert_eq!(fs::read_dir(w.state.join("rechecks")).unwrap().count(), 1);
    let row = status_item(&w.status());
    assert!(row.is_none(), "{row:?}");
    let failed = w.status()["items"][0].clone();
    assert_eq!(failed["group"], "failed");
    assert!(
        failed["detail"]
            .as_str()
            .unwrap()
            .contains("You stopped the review · retries next round (1 of 3)"),
        "{failed}"
    );
}

#[test]
fn a_step_that_keeps_the_cpu_busy_without_writing_a_file_does_not_stall() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    // A setup that computes for 6 seconds, past twice the stall time, and writes nothing meanwhile, as
    // a long build or test run can: only its CPU time says it works.
    let done = w.root().join("setup-done");
    let item = with_setup(
        &w,
        &format!(
            "while [ $SECONDS -lt 6 ]; do :; done\ntouch '{}'",
            done.display()
        ),
    );
    online(&w, true);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the setup step to start", || {
        w.status()["reviews"][0]["progress"]["phase"] == "setup"
    });
    while !done.exists() {
        let status = w.status();
        let progress = &status["reviews"][0]["progress"];
        if progress["phase"] == "setup" {
            assert!(progress["stalled_since"].is_null(), "{progress}");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(notifications(&w).is_empty(), "{:?}", notifications(&w));
    assert!(ends(&mut review, 60).is_some());
}

fn fsx_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_review_whose_agent_stalls_offline_starts_it_again_once_online_within_its_time_limit() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    let item = with_setup(&w, "exit 0");
    let calls = w.root().join("agent-calls");
    // The first run hangs; the second answers.
    w.fake_claude(&format!(
        "n=$(($(cat '{c}' 2>/dev/null || echo 0) + 1)); echo $n > '{c}'; [ $n -ge 2 ] || exec sleep 60;",
        c = calls.display()
    ));
    online(&w, false);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the agent to stall offline", || {
        w.status()["reviews"][0]["progress"]["offline"] == true
    });
    let status = w.status();
    assert_eq!(status["reviews"][0]["progress"]["phase"], "agent");
    assert!(
        status["items"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("Offline · will retry when back"),
        "{status}"
    );
    online(&w, true);
    assert_eq!(
        ends(&mut review, 40),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(fs::read_to_string(&calls).unwrap().trim(), "2");
    let progress = read_json(&only_run(&w).join("progress.json"));
    assert_eq!(
        progress["recoveries"][0]["why"], "Connection dropped",
        "{progress}"
    );
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("whooper-review: started the review agent again: connection dropped")
    );
    assert_eq!(notifications(&w).len(), 1, "{:?}", notifications(&w));
}

#[test]
fn rerun_of_a_stalled_review_stops_it_first_and_rerun_of_a_review_at_work_is_refused() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    let item = with_setup(&w, "sleep 30");
    online(&w, true);
    w.fake(
        "gh",
        &format!("echo {}", read_json(&item)["head_sha"].as_str().unwrap()),
    );
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the setup to start", || {
        w.status()["reviews"][0]["progress"]["phase"] == "setup"
    });
    let run_id = fsx_name(&only_run(&w));
    let out = run(&w, &["rerun", &run_id]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("the review is still running"));
    wait_for("the setup step to stall", || {
        w.status()["reviews"][0]["progress"]["stalled_since"].is_string()
    });
    let out = run(&w, &["rerun", &run_id]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(ends(&mut review, 15), Some(130));
    assert_eq!(
        read_json(&only_run(&w).join("failure.json"))["id"],
        "stopped_by_user"
    );
}

#[test]
fn a_reviews_transcript_and_stderr_grow_in_its_run_folder_while_it_runs() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // The agent prints a line to each, and notes when it reads both back from the run folder, where
    // the watchdog of a review with several sessions looks for growth.
    w.fake_claude(
        r#"echo '{"type":"system","subtype":"init"}'; echo working >&2;
    i=0; until grep -q init "$WHOOPER_RUN/transcript.jsonl" 2>/dev/null && grep -q working "$WHOOPER_RUN/stderr.log" 2>/dev/null; do i=$((i+1)); [ $i -gt 200 ] && break; /bin/sleep 0.05; done;
    [ $i -le 200 ] && echo seen > "${0%/*}/live";"#,
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        w.fakes.join("live").exists(),
        "the agent never read its output back"
    );
    // Once the run ends, they are the files, not links.
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    for name in ["transcript.jsonl", "stderr.log"] {
        let meta = fs::symlink_metadata(run.join(name)).unwrap();
        assert!(meta.file_type().is_file(), "{name}");
    }
    assert!(
        fs::read_to_string(run.join("transcript.jsonl"))
            .unwrap()
            .contains("\"init\"")
    );
}
