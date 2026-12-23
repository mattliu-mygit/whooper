//! Black-box tests of whooper processes (src/processes.rs), which the page's Processes tab reads: a
//! running review and ask list under running, joined to their lock and ask records; a failed
//! teardown and a submit that pushed its fixes but didn't post list under stuck, which whooper
//! status counts; and a dead review's PR lock lists under left_behind. Then the tab's buttons:
//! --stop ends a review, an ask, a sync, and a whooper sandbox run, and deletes a keeper's sandbox
//! once no process uses it, and refuses whooper run, its round, and the helpers that end on their
//! own; --clear removes a dead lock and leaves a live one.

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use crate::common::*;
use serde_json::{Value, json};

const ASKED_RUN: &str = "20310727T010246Z-12";

fn processes(w: &Whooper) -> Value {
    serde_json::from_str(&w.ok(&["processes", "--json"])).unwrap()
}

/// The items of part, running, stuck, or left_behind, by ID.
fn ids(listed: &Value, part: &str) -> Vec<String> {
    listed[part]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

fn item<'a>(listed: &'a Value, part: &str, id: &str) -> &'a Value {
    listed[part]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("{id} in {listed}"))
}

/// A finished review of example-org/example-repo#12 an ask can ask about.
fn asked_run(w: &Whooper) -> PathBuf {
    w.finished_run(
        ASKED_RUN,
        "example-org/example-repo",
        12,
        findings(vec![], "look_first"),
    )
}

/// Starts a review that waits in its setup script and a swarm agent's ask whose agent never answers,
/// and gives them with what whooper processes lists once both run.
fn review_and_ask(w: &Whooper) -> (Started, Started, Value) {
    let (work, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(&w.config.parent().unwrap().join("setup.sh"), "sleep 30");
    w.fake("claude", "cat > /dev/null; exec sleep 60");
    asked_run(w);
    let root = w.root();
    let review = w.start(
        &["review", work.to_str().unwrap()],
        &root.join("review.log"),
    );
    let ask = w.start(
        // A swarm agent's ask, which runs as a whooper ask of its own; a question the user asks
        // is a chat that whooper run's host runs (src/ask_chat.rs).
        &["ask", ASKED_RUN, "--swarm", "inputs"],
        &root.join("ask.log"),
    );
    let mut listed = Value::Null;
    wait_for("the review and the ask to run", || {
        listed = processes(w);
        let ids = ids(&listed, "running");
        ids.iter().any(|i| i.starts_with("review:")) && ids.contains(&format!("ask:{ASKED_RUN}/1"))
    });
    (review, ask, listed)
}

#[test]
fn a_running_review_and_ask_list_under_running_by_their_run() {
    let w = Whooper::new();
    let (_review, _ask, listed) = review_and_ask(&w);
    let review = listed["running"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "review")
        .unwrap();
    let run_id = review["run_id"].as_str().unwrap();
    assert_eq!(review["id"], format!("review:{run_id}"));
    assert!(w.state.join("runs").join(run_id).is_dir(), "{review}");
    assert_eq!(review["title"], "Review · plain-repo#12", "{review}");
    assert!(review["pid"].as_i64().is_some() && review["started_at"].is_string());
    let ask = item(&listed, "running", &format!("ask:{ASKED_RUN}/1"));
    assert_eq!(ask["kind"], "ask");
    assert_eq!(ask["title"], "Swarm agent · example-repo#12");
    let record = read_json(&w.state.join("runs").join(ASKED_RUN).join("asks/1.json"));
    assert_eq!(ask["detail"], record["swarm"]["title"], "{record}");
    assert!(ask["detail"].as_str().is_some_and(|t| !t.is_empty()));
    // Neither is stuck, and nothing was left behind.
    assert_eq!(listed["stuck"], json!([]));
    assert_eq!(listed["left_behind"], json!([]));
}

#[test]
fn a_failed_teardown_and_an_unposted_review_are_stuck_and_a_dead_lock_left_behind() {
    let w = Whooper::new();
    let run = asked_run(&w);
    fs::write(
        run.join("submit.json"),
        json!({"status": "posting", "request": {}, "fixes": {"head": "b2d718f0aa", "commits": []},
               "error": "gh: Can not approve your own pull request (HTTP 422)"})
        .to_string(),
    )
    .unwrap();
    let cleanups = w.state.join("cleanups");
    fs::create_dir_all(&cleanups).unwrap();
    fs::write(
        cleanups.join("c1.log"),
        "stopping db\ndocker: daemon not running\n",
    )
    .unwrap();
    fs::write(
        cleanups.join("c1.json"),
        json!({"id": "c1", "kind": "review", "repo": "example-org/example-repo", "pr": 12,
               "run_id": ASKED_RUN, "script": "/config/teardown.sh", "folder": "/checkouts/0",
               "log": cleanups.join("c1.log"), "why": "exited 3", "at": "2031-07-27T10:00:00Z",
               "env": [["DB_PASSWORD", "secret-pw"]]})
        .to_string(),
    )
    .unwrap();
    // A PR lock whose process is gone, with its work/.
    let lock = w.state.join("locks/example-org-example-repo-12");
    fs::create_dir_all(lock.join("work")).unwrap();
    fs::write(lock.join("work/provider"), vec![1u8; 8 * 1024]).unwrap();
    fs::write(lock.join("pid"), "999999999\n").unwrap();
    fs::write(lock.join("run_id"), format!("{ASKED_RUN}\n")).unwrap();

    let listed = processes(&w);
    assert_eq!(
        ids(&listed, "stuck"),
        // Newest first: the cleanup's record says it failed in 2031.
        ["cleanup:c1".to_string(), format!("unposted:{ASKED_RUN}")],
        "{listed}"
    );
    let unposted = item(&listed, "stuck", &format!("unposted:{ASKED_RUN}"));
    assert_eq!(unposted["kind"], "unposted");
    assert_eq!(
        unposted["detail"],
        "GitHub: gh: Can not approve your own pull request (HTTP 422) · pushed b2d718f"
    );
    let failed = item(&listed, "stuck", "cleanup:c1");
    assert_eq!(failed["kind"], "failed_teardown");
    assert_eq!(failed["title"], "example-repo#12 · review teardown failed");
    assert!(
        failed["cleanup"]["log_tail"]
            .as_str()
            .unwrap()
            .contains("docker: daemon not running")
    );
    // The variables stay out, as they can hold the setup script's passwords.
    assert!(!listed.to_string().contains("secret-pw"));
    assert_eq!(
        ids(&listed, "left_behind"),
        ["lock:locks/example-org-example-repo-12"]
    );
    assert!(listed["left_behind"][0]["bytes"].as_u64().unwrap() >= 8 * 1024);
    // Listing removes nothing.
    assert!(lock.join("work/provider").is_file());

    assert_eq!(w.status()["stuck"], 2);
    // Marked done, the review waits on no one, though its claim stays.
    w.ok(&["done", ASKED_RUN]);
    assert_eq!(w.status()["stuck"], 1);
    assert_eq!(ids(&processes(&w), "stuck"), ["cleanup:c1"]);
}

/// whooper processes with args, which the page runs as the processes-act action.
fn act(w: &Whooper, args: &[&str]) -> Output {
    let mut all = vec!["processes"];
    all.extend(args);
    w.run(&all)
}

/// What act printed on its error output, failing unless it refused with exit 1.
fn refused(w: &Whooper, args: &[&str]) -> String {
    let out = act(w, args);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
    err
}

/// What act printed, failing unless it succeeded.
fn acted(w: &Whooper, args: &[&str]) -> String {
    let out = act(w, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A process whose command line is line and a number, as ps lists a Whooper command, standing in for
/// it: sleep itself under that name, so a stop ends it as it would the command.
fn posing_as(line: &str) -> Started {
    Started::spawn(Command::new("sleep").arg0(line).arg("60"))
}

fn alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[test]
fn stop_ends_a_review_and_an_ask_as_their_own_stops_do_and_clear_keeps_the_live_reviews_lock() {
    let w = Whooper::new();
    // A lock a killed review left.
    let dead = w.state.join("locks/example-org-example-repo-99");
    fs::create_dir_all(dead.join("work")).unwrap();
    fs::write(dead.join("pid"), "999999999\n").unwrap();
    let (mut review, mut ask, listed) = review_and_ask(&w);
    let review_item = listed["running"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "review")
        .unwrap();
    let run_id = review_item["run_id"].as_str().unwrap().to_string();
    let live = fs::read_dir(w.state.join("locks"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|l| fs::read_to_string(l.join("run_id")).is_ok_and(|r| r.trim() == run_id))
        .unwrap();

    let out = acted(&w, &["--clear"]);
    assert!(out.starts_with("removed 1 stale PR lock, "), "{out}");
    assert!(!dead.exists());
    assert!(live.join("pid").is_file());
    assert_eq!(processes(&w)["left_behind"], json!([]));
    assert_eq!(acted(&w, &["--clear"]), "nothing was left behind\n");

    let out = acted(&w, &["--stop", &format!("review:{run_id}")]);
    assert!(out.contains("the next round retries it"), "{out}");
    assert_eq!(ends(&mut review, 15), Some(130));
    let run = w.state.join("runs").join(&run_id);
    assert_eq!(
        read_json(&run.join("failure.json"))["id"],
        "stopped_by_user"
    );
    // Once it ended, there is nothing to stop.
    let why = refused(&w, &["--stop", &format!("review:{run_id}")]);
    assert!(why.contains("is not running now"), "{why}");

    let out = acted(&w, &["--stop", &format!("ask:{ASKED_RUN}/1")]);
    assert_eq!(out, "stopped ask 1\n");
    assert!(ends(&mut ask, 30).is_some());
    let saved = read_json(&w.state.join("runs").join(ASKED_RUN).join("asks/1.json"));
    assert_eq!(saved["status"], "stopped");
    // Neither runs now. (Another test's provider cleanup of a run with the same ID may list.)
    let running = ids(&processes(&w), "running");
    assert!(
        !running
            .iter()
            .any(|i| i.starts_with("review:") || i.starts_with("ask:")),
        "{running:?}"
    );
}

#[test]
fn stop_refuses_whooper_run_its_round_the_helpers_and_a_process_it_does_not_list() {
    let w = Whooper::new();
    asked_run(&w);
    let run = posing_as("whooper run");
    w.hold(&w.state.join("run.lock"), run.id());
    let round = posing_as("whooper round");
    w.hold(&w.state.join("round.lock"), round.id());
    let reaper = posing_as(&format!("whooper clean --run {ASKED_RUN}"));
    let host = posing_as(&format!("whooper ask {ASKED_RUN} --host 1"));
    let asks = w.state.join("runs").join(ASKED_RUN).join("asks");
    fs::create_dir_all(&asks).unwrap();
    fs::write(
        asks.join("1.host.json"),
        json!({"pid": host.id(), "socket": "/s"}).to_string(),
    )
    .unwrap();
    let bystander = posing_as("sleep");
    let reaper_id = format!("pid:{}", reaper.id());
    let host_id = format!("host:{ASKED_RUN}/1");
    wait_for("the stand-ins to list", || {
        let ids = ids(&processes(&w), "running");
        ["run", "round", &reaper_id, &host_id]
            .iter()
            .all(|id| ids.iter().any(|i| i == id))
    });

    let why = refused(&w, &["--stop", "run"]);
    assert!(why.contains("use Pause"), "{why}");
    let why = refused(&w, &["--stop", "round"]);
    assert!(why.contains("ends on its own"), "{why}");
    let why = refused(&w, &["--stop", &reaper_id]);
    assert!(
        why.contains("Provider cleanup · example-repo#12 ends on its own, within "),
        "{why}"
    );
    let why = refused(&w, &["--stop", &host_id]);
    assert!(why.contains("ends on its own, after "), "{why}");
    // A process Whooper doesn't list, and whooper run's by its process ID, are no sync.
    for id in [
        format!("pid:{}", bystander.id()),
        format!("pid:{}", run.id()),
        "nonsense".to_string(),
    ] {
        let why = refused(&w, &["--stop", &id]);
        assert!(why.contains(&format!("{id} is not running now")), "{why}");
    }
    for process in [&run, &round, &reaper, &host, &bystander] {
        assert!(alive(process.id()));
    }
}

#[test]
fn stop_ends_a_sync_by_its_process_tree() {
    let w = Whooper::new();
    w.finished_run(
        ASKED_RUN,
        "example-org/example-repo",
        12,
        findings(vec![], "look_first"),
    );
    // GitHub never answers, so the sync waits in gh, a process of its own.
    w.fake("gh", "exec sleep 60");
    let mut sync = w.start(&["sync"], &w.root().join("sync.log"));
    let id = format!("pid:{}", sync.id());
    wait_for("the sync to list", || {
        ids(&processes(&w), "running").contains(&id)
    });
    let out = acted(&w, &["--stop", &id]);
    assert_eq!(out, format!("stopped the sync, process {}\n", sync.id()));
    assert!(ends(&mut sync, 15).is_some());
    let why = refused(&w, &["--stop", &id]);
    assert!(why.contains("is not running now"), "{why}");
}

#[test]
fn delete_sandbox_refuses_while_a_sandbox_run_uses_it_and_the_runs_stop_ends_it() {
    let w = Whooper::new();
    let mut user = posing_as("whooper sandbox run -- make test");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let sandboxes = w.state.join("sandboxes");
    fs::create_dir_all(&sandboxes).unwrap();
    // On a provider eevee's config doesn't name, so the delete only forgets it.
    fs::write(
        sandboxes.join("processes-box.json"),
        json!({"id": "processes-box", "kind": "check", "provider": "nowhere", "repo": "example-org/example-repo",
               "active_at": now, "keep_ms": 3_600_000, "expires_at": now + 3 * 3_600_000,
               "users": [{"pid": user.id(), "what": "whooper sandbox run", "follow_up": "check"}]})
        .to_string(),
    )
    .unwrap();
    let mut keeper = w.start(
        &["sandbox-keeper", "processes-box"],
        &w.root().join("keeper.log"),
    );
    let run_id = format!("pid:{}", user.id());
    wait_for("the keeper and the run to list", || {
        let ids = ids(&processes(&w), "running");
        ids.iter().any(|i| i == "keeper:processes-box") && ids.contains(&run_id)
    });

    let why = refused(&w, &["--stop", "keeper:processes-box"]);
    assert!(
        why.contains("the check sandbox processes-box is in use by whooper sandbox run"),
        "{why}"
    );
    assert!(sandboxes.join("processes-box.json").is_file());

    let out = acted(&w, &["--stop", &run_id]);
    assert_eq!(
        out,
        format!(
            "stopped whooper sandbox run make test 60, process {}\n",
            user.id()
        )
    );
    // Ended by the signal, so with no exit code.
    wait_for("the run to end", || user.try_wait().unwrap().is_some());

    let out = acted(&w, &["--stop", "keeper:processes-box"]);
    assert_eq!(out, "deleted the check sandbox processes-box on nowhere\n");
    assert!(!sandboxes.join("processes-box.json").exists());
    // Its record gone, the keeper ends.
    assert!(ends(&mut keeper, 15).is_some());
    let log = fs::read_to_string(sandboxes.join("keeper.log")).unwrap();
    assert!(
        log.contains("whooper processes: deleted the check sandbox processes-box on nowhere"),
        "{log}"
    );
}

#[test]
fn clear_starts_a_keeper_for_a_sandbox_record_that_has_none() {
    let w = Whooper::new();
    let sandboxes = w.state.join("sandboxes");
    fs::create_dir_all(&sandboxes).unwrap();
    // Past its lifetime, so its keeper forgets it at once: eevee's config names no such provider.
    fs::write(
        sandboxes.join("processes-old.json"),
        json!({"id": "processes-old", "kind": "check", "provider": "nowhere", "repo": "example-org/example-repo",
               "active_at": 0, "keep_ms": 0, "expires_at": 0, "users": []})
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        ids(&processes(&w), "left_behind"),
        ["sandbox:processes-old"]
    );
    let out = acted(&w, &["--clear"]);
    assert_eq!(
        out,
        "started a keeper for 1 sandbox record, which deletes each once it is due\n"
    );
    wait_for("the keeper to forget the sandbox", || {
        !sandboxes.join("processes-old.json").exists()
    });
}
