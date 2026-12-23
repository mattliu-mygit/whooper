//! Asks on a provider (src/ask_place.rs, src/ask_host.rs): an ask about a review that ran on a provider
//! runs there too, its conversation one eevee Session from a setup snapshot: the review deletes its
//! own as it ends, so the first ask sets the review's environment up again and keeps that snapshot
//! for the run's later asks until it is removed, cleaned, or evicted. The conversation's host holds the
//! session between messages, so a follow-up goes to the live environment; once the conversation sits
//! idle, eevee pauses it, saving the session as asks/<n>.state.tar.gz and the checkouts' patches in
//! asks/<n>.workspace/, and the next message resumes it in a new environment.
//!
//! The provider is whooper-fake-provider, as in env_reviews.rs: each environment is a folder on this
//! Mac under $FAKE_PROVIDER_ROOT. The ask's AI is Devin, a stand-in `devin acp`
//! (env_reviews::devin_acp).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use crate::env_reviews::{OnProvider, devin_acp, environment, reviewed};
use eevee_sandbox::spawn::Spawn;

/// A claude that reviews as env_reviews' agent does, and Devin answering the asks (DEVIN_ACP).
fn asker(w: &Whooper) {
    w.fake_claude(r#"cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md";"#);
    devin_acp(w);
    w.set_config(
        "review = \"claude\"\n",
        "review = \"claude\"\nask = \"devin\"\n",
    );
}

/// A review of PR 12 on the fake provider, with asker answering, and its run folder.
fn provider_review() -> (OnProvider, PathBuf) {
    let p = OnProvider::new(Some(environment("true", "true")));
    asker(&p.w);
    let run = reviewed(&p.review());
    (p, run)
}

/// provider_review, then a conversation, whose first message sets the review's environment up
/// again, as the review deleted its snapshot as it ended, and keeps that snapshot for the run's
/// later asks; its host is stopped.
fn asked_review() -> (OnProvider, PathBuf) {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    stop_host(&p, &run, 1);
    (p, run)
}

/// provider_review, with conversations pausing after idle minutes.
fn pausing_review(idle: f64) -> (OnProvider, PathBuf) {
    let (p, run) = provider_review();
    p.w.set_config(
        "[review]\n",
        &format!("[ask]\nprovider_idle_minutes = {idle}\n\n[review]\n"),
    );
    (p, run)
}

fn run_id(run: &Path) -> String {
    run.file_name().unwrap().to_str().unwrap().to_string()
}

/// whooper with args, as the asks run.
fn whooper(p: &OnProvider, args: &[&str]) -> std::process::Command {
    p.whooper(args)
}

/// Asks question in run, a follow-up in conversation thread when given, and returns what whooper ask
/// did.
fn ask(p: &OnProvider, run: &Path, question: &str, thread: Option<u64>) -> Output {
    let id = run_id(run);
    let thread = thread.map(|t| t.to_string());
    let mut args = vec!["ask", id.as_str(), question, "--json"];
    if let Some(t) = &thread {
        args.extend(["--thread", t.as_str()]);
    }
    whooper(p, &args).output_locked().unwrap()
}

/// The record whooper ask --json printed, failing the test unless the ask was answered.
fn answered(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let record: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(record["status"], "answered", "{record}");
    record
}

/// The environments made from a snapshot for asks, oldest first.
fn ask_creates(p: &OnProvider) -> Vec<Value> {
    p.sent("create")
        .into_iter()
        .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] != "setup")
        .collect()
}

/// The host of conversation thread of run, while one runs.
fn host(run: &Path, thread: u64) -> Option<i32> {
    let info = fs::read_to_string(run.join(format!("asks/{thread}.host.json"))).ok()?;
    let pid = serde_json::from_str::<Value>(&info).ok()?["pid"].as_i64()? as i32;
    alive(pid).then_some(pid)
}

/// Stops conversation thread's host, which saves the session and deletes its environment, and waits
/// for both to be gone.
fn stop_host(p: &OnProvider, run: &Path, thread: u64) {
    if let Some(pid) = host(run, thread) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
        assert!(ends_within(pid, 30), "the host ended");
    }
    wait_for("the conversation's environment to go", || {
        p.left().0.is_empty()
    });
}

/// Waits until the conversation's environment is gone, as eevee pauses it.
fn paused(p: &OnProvider) {
    let since = Instant::now();
    while !p.left().0.is_empty() {
        assert!(since.elapsed() < Duration::from_secs(60), "never paused");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_follow_up_reuses_the_live_environment() {
    let (p, run) = provider_review();
    let first = answered(&ask(&p, &run, "What does a.txt hold?", None));
    assert_eq!(
        first["answer"],
        "turns 0, agent 1, loaded none, a.txt 2, new.txt no"
    );
    assert_eq!(first["place"], "fake", "{first}");
    let host_pid = host(&run, 1).expect("the conversation's host runs");
    let second = answered(&ask(&p, &run, "And now?", Some(1)));
    assert_eq!(
        second["answer"],
        "turns 1, agent 1, loaded none, a.txt 2, new.txt no"
    );
    assert_eq!(second["place"], "fake", "{second}");
    assert_eq!(host(&run, 1), Some(host_pid));

    // One environment from the review's snapshot, in the head's checkout, for both messages.
    let created = ask_creates(&p);
    assert_eq!(created.len(), 1, "{created:?}");
    let snapshot = read_json(&run.join("run.json"))["place"]["snapshot"].clone();
    assert!(snapshot.is_string());
    assert_eq!(created[0]["from_snapshot"], snapshot);
    assert_eq!(created[0]["labels"]["product"], "whooper");
    assert_eq!(created[0]["labels"]["run"], run_id(&run).as_str());
    assert_eq!(created[0]["labels"]["ask"], "1");
    let starts = fs::read_to_string(p.w.fakes.join("devin-starts")).unwrap();
    assert!(starts.trim_end().ends_with("/workspace/head"), "{starts}");
    assert!(starts.contains("acp"), "{starts}");
    // The agent there carries its job's marker too, which the confirmed actions refuse.
    let markers = fs::read_to_string(p.w.fakes.join("devin-markers")).unwrap();
    assert_eq!(markers, format!("ask:{}/1\n", run_id(&run)));
    // The follow-up sent only its question, which names the environment's paths, not this Mac's.
    let follow_up = fs::read_to_string(p.w.fakes.join("asks/2.prompt")).unwrap();
    assert!(follow_up.contains("And now?"), "{follow_up}");
    for k in [1, 2] {
        let prompt = fs::read_to_string(p.w.fakes.join(format!("asks/{k}.prompt"))).unwrap();
        assert!(!prompt.contains(&run.display().to_string()), "{prompt}");
    }
    // The transcript of each turn is the ask's own.
    let transcript = fs::read_to_string(run.join("asks/2.transcript.jsonl")).unwrap();
    assert!(transcript.contains("turns 1"), "{transcript}");
    assert!(!transcript.contains("turns 0"), "{transcript}");

    stop_host(&p, &run, 1);
    assert_eq!(p.left().0, Vec::<String>::new());
    assert_eq!(p.left().1.len(), 1, "the review's snapshot stays");
    assert!(run.join("asks/1.state.tar.gz").is_file());
}

#[test]
fn an_ask_about_a_review_that_started_from_a_dependency_store_runs_from_the_store() {
    let p = OnProvider::of(
        &[("a.txt", "1\n"), ("app/deps.lock", "v1\n")],
        &[("a.txt", "2\n")],
        Some(crate::stores::with_store(&[])),
    );
    asker(&p.w);
    let store = crate::stores::build(&p);
    let run = reviewed(&p.review());
    assert_eq!(
        read_json(&run.join("run.json"))["place"]["store"]["hit"],
        true
    );
    // The clone dropped its file contents since, as a backfill over [cache] clone_gb does: a
    // blob-less clone of origin in its place.
    let origin = p.w.root().join("origin");
    let clone = p.w.root().join("cache/whooper/repos/sample-org-plain-repo");
    p.w.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    p.w.git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    fs::remove_dir_all(&clone).unwrap();
    p.w.git(
        &p.w.root(),
        &[
            "clone",
            "--quiet",
            "--no-checkout",
            "--filter=blob:none",
            &format!("file://{}", origin.display()),
            clone.to_str().unwrap(),
        ],
    );
    p.w.git(&clone, &["fetch", "--quiet", "origin", "pr-12"]);
    let first = answered(&ask(&p, &run, "What does a.txt hold?", None));
    assert_eq!(
        first["answer"],
        "turns 0, agent 1, loaded none, a.txt 2, new.txt no"
    );
    assert_eq!(first["place"], "fake", "{first}");
    let created = ask_creates(&p);
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(created[0]["from_snapshot"], store["snapshot"]);
    stop_host(&p, &run, 1);
    // The store stays, for later reviews.
    assert_eq!(
        p.left(),
        (
            vec![],
            vec![store["snapshot"].as_str().unwrap().to_string()]
        )
    );
    assert_eq!(crate::stores::stores(&p).len(), 1);
}

#[test]
fn an_ask_about_a_near_miss_runs_from_the_reviews_snapshot_unpacking_its_archives() {
    let p = OnProvider::of(
        &[("a.txt", "1\n"), ("app/deps.lock", "v1\n")],
        &[("a.txt", "2\n"), ("app/deps.lock", "v2\n")],
        Some(crate::stores::with_store(&[])),
    );
    asker(&p.w);
    crate::stores::build(&p);
    let run = reviewed(&p.review());
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["store"]["near"], true, "{place}");
    // The review deleted its own snapshot as it ended, so the ask tops the store up again, as the
    // review did.
    assert_eq!(place.get("snapshot"), None, "{place}");
    let before = p.sent("exec").len();
    let first = answered(&ask(&p, &run, "What does a.txt hold?", None));
    assert_eq!(
        first["answer"],
        "turns 0, agent 1, loaded none, a.txt 2, new.txt no"
    );
    let steps = fs::read_to_string(run.join("asks/1.host.log")).unwrap_or_default();
    assert!(
        steps.contains("the setup tops up the repo's dependency store"),
        "{steps}"
    );
    let setup: Vec<Value> = p
        .sent("create")
        .into_iter()
        .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] == "setup")
        .collect();
    assert_eq!(setup.len(), 1, "{setup:?}");
    assert_eq!(setup[0]["from_snapshot"], place["store"]["snapshot"]);
    let own = read_json(&run.join("run.json"))["place"]["snapshot"]
        .as_str()
        .unwrap()
        .to_string();
    let created = ask_creates(&p);
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(created[0]["from_snapshot"], own.as_str());
    // Its environment unpacked the archives first, with no checkout to make.
    let unpacked = p.sent("exec")[before..]
        .iter()
        .any(|e| e.to_string().contains("set -- '' '' ''"));
    assert!(unpacked, "{:?}", &p.sent("exec")[before..]);
    stop_host(&p, &run, 1);
}

#[test]
fn an_idle_conversation_pauses_and_resumes_with_its_edits() {
    let (p, run) = pausing_review(0.02);
    let first = answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    assert_eq!(
        first["answer"],
        "turns 0, agent 1, loaded none, a.txt 2 edited, new.txt yes"
    );
    paused(&p);
    assert!(run.join("asks/1.state.tar.gz").is_file());
    let patch = fs::read_to_string(run.join("asks/1.workspace/head.patch")).unwrap();
    assert!(patch.contains("+edited"), "{patch}");
    // The host still runs: the next message resumes in a new environment.
    assert!(host(&run, 1).is_some());
    let second = answered(&ask(&p, &run, "What does a.txt hold now?", Some(1)));
    assert_eq!(
        second["answer"],
        "turns 1, agent 2, loaded s1, a.txt 2 edited, new.txt yes"
    );
    assert_eq!(ask_creates(&p).len(), 2);
    // A new conversation starts from the PR's head.
    let other = answered(&ask(&p, &run, "And in a new conversation?", None));
    assert!(
        other["answer"]
            .as_str()
            .unwrap()
            .ends_with("loaded none, a.txt 2, new.txt no"),
        "{other}"
    );
    stop_host(&p, &run, 1);
    stop_host(&p, &run, 3);
}

#[test]
fn a_new_host_resumes_the_conversation_from_its_archive() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    let first_host = host(&run, 1).unwrap();
    stop_host(&p, &run, 1);
    let second = answered(&ask(&p, &run, "Still there?", Some(1)));
    assert_eq!(
        second["answer"],
        "turns 1, agent 2, loaded s1, a.txt 2 edited, new.txt yes",
        "{}",
        fs::read_to_string(run.join("asks/1.host.log")).unwrap_or_default()
    );
    assert_ne!(host(&run, 1), Some(first_host));
    // It sent only the question, as to the session it resumed.
    let resumed = fs::read_to_string(p.w.fakes.join("asks/2.prompt")).unwrap();
    assert!(resumed.contains("Still there?"), "{resumed}");
    assert!(!resumed.contains("## Your workspace"), "{resumed}");
    stop_host(&p, &run, 1);
}

#[test]
fn a_stale_workspace_patch_starts_clean_and_says_so() {
    let (p, run) = pausing_review(0.02);
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    paused(&p);
    // A patch that no longer applies to the snapshot's checkouts.
    fs::write(
        run.join("asks/1.workspace/head.patch"),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-nothing like this\n+x\n",
    )
    .unwrap();
    let second = answered(&ask(&p, &run, "What does a.txt hold now?", Some(1)));
    assert!(
        second["answer"]
            .as_str()
            .unwrap()
            .ends_with("loaded s1, a.txt 2, new.txt no"),
        "{second}"
    );
    // The save after that turn brings the note back, which the next answer starts with.
    wait_for("the checkpoint's note", || {
        run.join("asks/1.workspace/stale").is_file()
    });
    let third = answered(&ask(&p, &run, "And now?", Some(1)));
    let answer = third["answer"].as_str().unwrap();
    assert!(
        answer.starts_with(
            "The conversation's earlier edits no longer applied to the review's checkouts when its environment started again, so it went on from the PR's head."
        ),
        "{answer}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn edits_that_cant_carry_keep_the_answer_and_say_so_after_a_pause() {
    let (p, run) = pausing_review(0.02);
    for (question, why) in [
        (
            "EDIT, and NESTED.",
            "git couldn't record the edits in the head checkout",
        ),
        ("EDIT, and BIG.", "over the 32 MiB Whooper carries"),
    ] {
        let first = answered(&ask(&p, &run, question, None));
        assert!(
            first["answer"]
                .as_str()
                .unwrap()
                .ends_with("a.txt 2 edited, new.txt yes"),
            "{first}"
        );
        let n = first["id"].as_u64().unwrap();
        paused(&p);
        assert!(run.join(format!("asks/{n}.workspace/lost")).is_file());
        let next = answered(&ask(&p, &run, "And now?", Some(n)));
        let answer = next["answer"].as_str().unwrap();
        assert!(
            answer.starts_with("The conversation's edits to the checkouts from before its environment paused didn't carry, so this answer started from the PR's head: "),
            "{answer}"
        );
        assert!(answer.contains(why), "{answer}");
        assert!(
            answer.ends_with("loaded s1, a.txt 2, new.txt no"),
            "{answer}"
        );
        stop_host(&p, &run, n);
    }
}

#[test]
fn two_follow_ups_at_once_run_in_order() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "First.", None));
    let id = run_id(&run);
    let mut slow = whooper(&p, &["ask", &id, "SLOW second.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .spawn_locked()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let third = whooper(&p, &["ask", &id, "Third.", "--thread", "1", "--json"])
        .output_locked()
        .unwrap();
    assert!(slow.wait().unwrap().success());
    let third = answered(&third);
    let second = read_json(&run.join("asks/2.json"));
    let mut turns: Vec<String> = [&second, &third]
        .iter()
        .map(|r| r["answer"].as_str().unwrap()[..7].to_string())
        .collect();
    turns.sort();
    assert_eq!(turns, ["turns 1", "turns 2"]);
    assert_eq!(ask_creates(&p).len(), 1);
    stop_host(&p, &run, 1);
}

#[test]
fn stop_on_an_ask_deletes_its_environment() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    let id = run_id(&run);
    let mut asking = whooper(&p, &["ask", &id, "SLEEP now.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_locked()
        .unwrap();
    let pid = p.w.fakes.join("asleep.pid");
    wait_for("the agent to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(p.left().0.len(), 1);
    let host_pid = host(&run, 1).unwrap();
    let out = whooper(&p, &["ask", &id, "--stop", "2"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = asking.wait();
    assert_eq!(p.ended_ask(&run, 2)["status"], "stopped");
    assert!(ends_within(host_pid, 30), "the host ended");
    wait_for("the environment to go", || p.left().0.is_empty());
    assert_eq!(p.left().1.len(), 1, "the review's snapshot stays");
    let sleeper: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(sleeper, 30));
    // The next follow-up resumes the session the stop saved, with the edits.
    let next = answered(&ask(&p, &run, "Still there?", Some(1)));
    assert!(
        next["answer"]
            .as_str()
            .unwrap()
            .ends_with("loaded s1, a.txt 2 edited, new.txt yes"),
        "{next}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn a_follow_up_sent_as_a_stop_closes_the_host_waits_for_it() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    let host_pid = host(&run, 1).unwrap();
    let id = run_id(&run);
    let mut asking = whooper(&p, &["ask", &id, "SLEEP now.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_locked()
        .unwrap();
    wait_for("the agent to start", || {
        p.w.fakes.join("asleep.pid").is_file()
    });
    let out = whooper(&p, &["ask", &id, "--stop", "2"])
        .output_locked()
        .unwrap();
    assert!(out.status.success());
    let _ = asking.wait();
    // At once, while the host may still be saving and deleting.
    let next = answered(&ask(&p, &run, "Still there?", Some(1)));
    assert!(
        next["answer"]
            .as_str()
            .unwrap()
            .ends_with("loaded s1, a.txt 2 edited, new.txt yes"),
        "{next}"
    );
    assert!(!alive(host_pid));
    stop_host(&p, &run, 1);
}

#[test]
fn resume_restarts_a_turn_in_the_live_session() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "First.", None));
    let id = run_id(&run);
    let asking = whooper(&p, &["ask", &id, "SLEEP now.", "--thread", "1", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_locked()
        .unwrap();
    wait_for("the agent to start", || {
        p.w.fakes.join("asleep.pid").is_file()
    });
    let out = whooper(&p, &["ask", &id, "--resume", "2"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let record = answered(&asking.wait_with_output().unwrap());
    // The turn started again in the same session, from where it was cut.
    assert!(
        record["answer"]
            .as_str()
            .unwrap()
            .starts_with("turns 2, agent 1, loaded none"),
        "{record}"
    );
    let restarted = fs::read_to_string(p.w.fakes.join("asks/3.prompt")).unwrap();
    assert!(restarted.contains("cut off"), "{restarted}");
    assert_eq!(ask_creates(&p).len(), 1);
    stop_host(&p, &run, 1);
}

#[test]
fn a_provider_without_room_at_resume_keeps_the_archive_for_the_next_message() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    stop_host(&p, &run, 1);
    let archive = fs::read(run.join("asks/1.state.tar.gz")).unwrap();
    let quota = p.w.root().join("quota");
    fs::write(&quota, "snapshot").unwrap();
    let out = whooper(
        &p,
        &[
            "ask",
            &run_id(&run),
            "Still there?",
            "--thread",
            "1",
            "--json",
        ],
    )
    .env("FAKE_PROVIDER_QUOTA", &quota)
    .output_locked()
    .unwrap();
    assert_eq!(out.status.code(), Some(75));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("provider fake has no room for the ask agent's environment"),
        "{err}"
    );
    wait_for("the host to end", || host(&run, 1).is_none());
    assert_eq!(fs::read(run.join("asks/1.state.tar.gz")).unwrap(), archive);
    fs::remove_file(&quota).unwrap();
    let next = answered(&ask(&p, &run, "And now?", Some(1)));
    assert!(
        next["answer"]
            .as_str()
            .unwrap()
            .ends_with("loaded s1, a.txt 2 edited, new.txt yes"),
        "{next}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn fixes_on_a_provider_is_refused() {
    let (p, run) = provider_review();
    p.place("review = \"fake\"\nask = \"fake\"\n");
    let out = whooper(&p, &["ask", &run_id(&run), "--fixes", "1"])
        .output_locked()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "the fix conversation runs on this Mac only, since it pushes with your git login"
        ),
        "{err}"
    );
}

#[test]
fn an_ask_whose_environment_lacks_its_cli_says_so() {
    // From the snapshot the first ask kept, so no setup runs: the agent's own check says why.
    let (p, run) = asked_review();
    p.w.set_config("ask = \"devin\"", "ask = \"claude\"");
    fs::remove_file(p.w.fakes.join("claude")).unwrap();
    let out = ask(&p, &run, "Claude?", None);
    assert!(!out.status.success());
    let said =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    for words in [
        crate::env_reviews::NO_CLAUDE,
        "use Devin for asks on a provider",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    assert!(!said.contains("didn't open"), "{said}");
    stop_host(&p, &run, 2);
}

#[test]
fn a_review_on_the_mac_asks_on_the_mac() {
    let p = OnProvider::new(Some(environment("true", "true")));
    asker(&p.w);
    // [whooper] ask doesn't move an ask: a review that ran on this Mac asks here.
    p.place("ask = \"fake\"\n");
    let run = reviewed(&p.review());
    // It is an Ask conversation on eevee-chat (src/ask_chat.rs), which whooper run's host answers on
    // this Mac (tests/blackbox/ask_chat.rs); no environment, and no provider host, starts for it.
    let out = ask(&p, &run, "What does a.txt hold?", None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(started["chat"].is_string(), "{started}");
    assert!(p.sent("create").is_empty());
    assert!(host(&run, 1).is_none());
    assert!(!run.join("asks/1.json").exists());
}

#[test]
fn asks_on_a_provider_run_devin_in_bypass_mode() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Devin, at full?", None));
    let config = run.join("asks/1.devin-config.json");
    assert!(config.is_file(), "the ask's Devin config is kept");
    let messages = p.messages();
    let sent: Vec<&Value> = messages
        .iter()
        .filter(|(way, m)| {
            *way == '>'
                && m["method"] == "exec"
                && m["params"]["stdin"] == true
                && m["params"]["argv"].to_string().contains("acp")
        })
        .map(|(_, m)| m)
        .collect();
    assert_eq!(sent.len(), 1, "one agent started");
    let argv = sent[0]["params"]["argv"].to_string();
    assert!(argv.contains("acp"), "{argv}");
    let modes = fs::read_to_string(p.w.fakes.join("devin-modes")).unwrap();
    assert_eq!(modes, "bypass\n");
    stop_host(&p, &run, 1);
}

// The review's snapshot stays for its asks until the review is removed or cleaned.

#[test]
fn a_provider_review_deletes_its_snapshot_and_the_first_ask_sets_up_again_keeping_its_own() {
    let (p, run) = provider_review();
    // The review's snapshot went as it ended.
    assert_eq!(p.left(), (vec![], vec![]));
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place.get("snapshot"), None, "{place}");
    // The first ask sets the review's environment up again, saying so among its steps, and keeps
    // the snapshot, with its size, for the run's later asks.
    let first = answered(&ask(&p, &run, "Hello.", None));
    assert_eq!(first["place"], "fake", "{first}");
    let steps = fs::read_to_string(run.join("asks/1.host.log")).unwrap_or_default();
    assert!(
        steps.contains("Setting up the review's environment again")
            && steps.contains("the setup runs from the image"),
        "{steps}"
    );
    stop_host(&p, &run, 1);
    let setups = |p: &OnProvider| {
        p.sent("create")
            .into_iter()
            .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] == "setup")
            .count()
    };
    assert_eq!(setups(&p), 1);
    assert_eq!(p.left().1.len(), 1);
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert!(place["snapshot"].is_string(), "{place}");
    assert!(place["snapshot_path"].is_string(), "{place}");
    assert!(place["snapshot_at"].is_i64(), "{place}");
    assert!(place["snapshot_bytes"].is_u64(), "{place}");
    // A second conversation starts from it, with no setup.
    answered(&ask(&p, &run, "Hello again.", None));
    stop_host(&p, &run, 2);
    assert_eq!(setups(&p), 1);
    let created = ask_creates(&p);
    assert_eq!(
        created[1]["from_snapshot"], place["snapshot"],
        "{created:?}"
    );
    // whooper clean --yes leaves a young one alone.
    let out = whooper(&p, &["clean", "--yes"]).output_locked().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(p.left().1.len(), 1);
}

#[test]
fn remove_deletes_the_snapshot() {
    let (p, run) = asked_review();
    assert_eq!(p.left().1.len(), 1);
    let out = whooper(&p, &["remove", &run_id(&run)])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let removed = Instant::now();
    while !p.left().1.is_empty() && removed.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(p.left(), (vec![], vec![]));
    wait_for("run.json to drop the snapshot", || {
        read_json(&run.join("run.json"))["place"]
            .get("snapshot")
            .is_none()
    });
}

#[test]
fn remove_during_an_ask_leaves_the_ask_to_answer() {
    let (p, run) = provider_review();
    let id = run_id(&run);
    let asking = whooper(&p, &["ask", &id, "WAIT for it.", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_locked()
        .unwrap();
    // Once the ask set the review's environment up again, and its agent's environment started.
    wait_for("the ask's environment", || !ask_creates(&p).is_empty());
    let out = whooper(&p, &["remove", &id]).output_locked().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = asking.wait_with_output().unwrap();
    answered(&out);
    stop_host(&p, &run, 1);
    wait_for("the snapshot to go", || p.left() == (vec![], vec![]));
}

#[test]
fn clean_deletes_snapshots_older_than_the_setting() {
    let (p, run) = asked_review();
    let file = run.join("run.json");
    let mut ran = read_json(&file);
    let days_ago = |days: i64| jiff::Timestamp::now().as_second() - days * 24 * 3600;
    ran["place"]["snapshot_at"] = json!(days_ago(3));
    fs::write(&file, ran.to_string()).unwrap();
    let clean = |args: &[&str]| {
        let out = whooper(&p, args).output_locked().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // 3 days is young at the default 14, and at a setting so large its days don't fit in seconds.
    clean(&["clean", "--yes"]);
    assert_eq!(p.left().1.len(), 1);
    p.w.set_config(
        "[review]\n",
        "[ask]\nprovider_snapshot_days = 9223372036854775807\n\n[review]\n",
    );
    clean(&["clean", "--yes"]);
    assert_eq!(p.left().1.len(), 1);
    // At 2 days it is old: whooper clean says so, and --yes deletes it.
    p.w.set_config(
        "provider_snapshot_days = 9223372036854775807\n",
        "provider_snapshot_days = 2\n",
    );
    let listed = clean(&["clean"]);
    assert!(
        listed.contains("Would delete 0 environments and 1 snapshot on provider fake"),
        "{listed}"
    );
    assert!(listed.contains("older than 2 days"), "{listed}");
    let deleted = clean(&["clean", "--yes"]);
    assert!(
        deleted.contains("Deleted 0 environments and 1 snapshot on provider fake"),
        "{deleted}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
    assert!(read_json(&file)["place"].get("snapshot").is_none());
}

#[test]
fn clean_deletes_an_old_snapshot_on_a_provider_reviews_no_longer_run_on() {
    let (p, run) = asked_review();
    p.place("");
    let file = run.join("run.json");
    let mut ran = read_json(&file);
    ran["place"]["snapshot_at"] = json!(jiff::Timestamp::now().as_second() - 30 * 24 * 3600);
    fs::write(&file, ran.to_string()).unwrap();
    let out = whooper(&p, &["clean", "--yes"]).output_locked().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains("Deleted 0 environments and 1 snapshot on provider fake"),
        "{said}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
}

#[test]
fn a_follow_up_whose_snapshot_is_gone_sets_the_environment_up_again() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "First.", None));
    stop_host(&p, &run, 1);
    let out = whooper(&p, &["clean", "--run", &run_id(&run), "--snapshot"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait_for("the snapshot to go", || p.left().1.is_empty());
    let setups = |p: &OnProvider| {
        p.sent("create")
            .into_iter()
            .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] == "setup")
            .count()
    };
    assert_eq!(setups(&p), 1);
    // The follow-up runs on the provider still, after setting the review's environment up again.
    let second = answered(&ask(&p, &run, "And now?", Some(1)));
    assert_eq!(second["place"], "fake", "{second}");
    assert_eq!(second.get("place_note"), None, "{second}");
    assert_eq!(setups(&p), 2);
    assert!(
        second["answer"]
            .as_str()
            .unwrap()
            .ends_with("a.txt 2, new.txt no"),
        "{second}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn a_follow_up_after_a_pause_with_no_room_ends_as_no_room() {
    let (p, run) = pausing_review(0.02);
    // The conversation's host, which the first message starts, reads the quota file.
    let quota = p.w.root().join("quota");
    answered(
        &whooper(&p, &["ask", &run_id(&run), "EDIT a.txt, please.", "--json"])
            .env("FAKE_PROVIDER_QUOTA", &quota)
            .output_locked()
            .unwrap(),
    );
    paused(&p);
    fs::write(&quota, "snapshot").unwrap();
    let out = whooper(
        &p,
        &[
            "ask",
            &run_id(&run),
            "Still there?",
            "--thread",
            "1",
            "--json",
        ],
    )
    .env("FAKE_PROVIDER_QUOTA", &quota)
    .output_locked()
    .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(75), "{err}");
    assert!(
        err.contains("provider fake has no room for the ask agent's environment"),
        "{err}"
    );
    fs::remove_file(&quota).unwrap();
    let next = answered(&ask(&p, &run, "And now?", Some(1)));
    assert!(
        next["answer"].as_str().unwrap().contains("a.txt 2 edited"),
        "{next}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn a_follow_up_runs_within_its_own_time_limit_after_the_setting_rises() {
    let (p, run) = provider_review();
    // A first conversation sets the review's environment up again, which the setup's time takes,
    // and keeps the snapshot the next starts from.
    answered(&ask(&p, &run, "Hello.", None));
    stop_host(&p, &run, 1);
    // 24 s, which a loaded Mac's start of the conversation's environment fits in.
    p.w.set_config("[review]\n", "[ask]\ntimeout_minutes = 0.4\n\n[review]\n");
    answered(&ask(&p, &run, "Hello again.", None));
    // The live host's session opened with 24 s a turn; PAUSE28 takes 28 s.
    p.w.set_config("timeout_minutes = 0.4\n", "timeout_minutes = 1\n");
    let next = answered(&ask(&p, &run, "PAUSE28 then answer.", Some(2)));
    assert!(
        next["answer"].as_str().unwrap().starts_with("turns 1"),
        "{next}"
    );
    stop_host(&p, &run, 2);
}

#[test]
fn a_follow_up_waiting_behind_a_stopped_one_goes_to_the_next_host() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    let id = run_id(&run);
    let mut asking = whooper(&p, &["ask", &id, "SLEEP now.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_locked()
        .unwrap();
    wait_for("the agent to start", || {
        p.w.fakes.join("asleep.pid").is_file()
    });
    let queued = whooper(&p, &["ask", &id, "Still there?", "--thread", "1", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_locked()
        .unwrap();
    // Until the follow-up waits in the host's queue.
    wait_for("the follow-up to start", || {
        run.join("asks/3.json").is_file()
    });
    std::thread::sleep(Duration::from_secs(2));
    let out = whooper(&p, &["ask", &id, "--stop", "2"])
        .output_locked()
        .unwrap();
    assert!(out.status.success());
    let _ = asking.wait();
    let next = answered(&queued.wait_with_output().unwrap());
    assert!(
        next["answer"]
            .as_str()
            .unwrap()
            .ends_with("a.txt 2 edited, new.txt yes"),
        "{next}"
    );
    stop_host(&p, &run, 1);
}

#[test]
fn a_turn_whose_devin_gave_up_on_the_model_resumes_once_online_not_as_no_room() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    let online = p.w.fakes.join("net-check");
    script(&online, "exit 0");
    let out = whooper(
        &p,
        &[
            "ask",
            &run_id(&run),
            "DROP then answer.",
            "--thread",
            "1",
            "--json",
        ],
    )
    .env("WHOOPER_NET_CHECK", &online)
    .output_locked()
    .unwrap();
    assert!(p.w.fakes.join("dropped").is_file());
    answered(&out);
    stop_host(&p, &run, 1);
}

#[test]
fn a_stop_while_an_ask_waits_to_be_online_stops_it_and_its_host() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    let offline = p.w.fakes.join("net-check");
    script(&offline, "exit 1");
    let id = run_id(&run);
    let asking = whooper(
        &p,
        &["ask", &id, "DROP then answer.", "--thread", "1", "--json"],
    )
    .env("WHOOPER_NET_CHECK", &offline)
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn_locked()
    .unwrap();
    wait_for("the drop", || p.w.fakes.join("dropped").is_file());
    std::thread::sleep(Duration::from_secs(2));
    let host_pid = host(&run, 1).unwrap();
    let out = whooper(&p, &["ask", &id, "--stop", "2"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = asking.wait_with_output().unwrap();
    assert_eq!(p.ended_ask(&run, 2)["status"], "stopped");
    assert!(ends_within(host_pid, 30), "the host ended");
    wait_for("the environment to go", || p.left().0.is_empty());
}

#[test]
fn an_ask_whose_limit_passes_while_it_waits_to_be_online_times_out_on_time_and_stops_its_host() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    // Offline, and checked only once a minute (a fifth of the stall time), far past the ask's limit.
    p.w.set_config(
        "[review]\n",
        "[ask]\ntimeout_minutes = 0.25\nstall_minutes = 5\n\n[review]\n",
    );
    let offline = p.w.fakes.join("net-check");
    script(&offline, "exit 1");
    let started = Instant::now();
    let out = whooper(
        &p,
        &[
            "ask",
            &run_id(&run),
            "DROP then answer.",
            "--thread",
            "1",
            "--json",
        ],
    )
    .env("WHOOPER_NET_CHECK", &offline)
    .output_locked()
    .unwrap();
    let took = started.elapsed();
    assert!(p.w.fakes.join("dropped").is_file());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("passed its 0.25-minute limit"), "{err}");
    assert!(!err.contains("lost its connection"), "{err}");
    assert!(took < Duration::from_secs(30), "took {took:?}");
    assert_eq!(p.ended_ask(&run, 2)["status"], "failed");
    if let Some(pid) = host(&run, 1) {
        assert!(ends_within(pid, 30), "the host ended");
    }
    wait_for("the environment to go", || p.left().0.is_empty());
}

#[test]
fn an_ask_whose_limit_passes_during_the_online_check_still_times_out_and_stops_its_host() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    let pid = host(&run, 1).unwrap();
    p.w.set_config(
        "[review]\n",
        "[ask]\ntimeout_minutes = 0.25\nstall_minutes = 5\n\n[review]\n",
    );
    // The check starts before the 15-second limit and answers online after it, as a slow curl does.
    let slow = p.w.fakes.join("net-check");
    script(&slow, "sleep 20; exit 0");
    let out = whooper(
        &p,
        &[
            "ask",
            &run_id(&run),
            "DROP then answer.",
            "--thread",
            "1",
            "--json",
        ],
    )
    .env("WHOOPER_NET_CHECK", &slow)
    .output_locked()
    .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("passed its 0.25-minute limit"), "{err}");
    assert!(!err.contains("resumed"), "{err}");
    assert!(
        ends_within(pid, 30),
        "the host ended; the ask printed: {err}"
    );
    wait_for("the environment to go", || p.left().0.is_empty());
}

#[test]
fn the_store_budget_counts_the_snapshots_asks_keep_and_deletes_one_nothing_uses() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Hello.", None));
    assert_eq!(p.left().1.len(), 1);
    // eevee's budget for stores and the snapshots products keep, which this one is over.
    let eevee = p.w.root().join("eevee.toml");
    let text = fs::read_to_string(&eevee).unwrap();
    let text = match text.contains("[stores]\n") {
        true => text.replace("[stores]\n", "[stores]\nbudget_gb = 0.000000001\n"),
        false => text + "\n[stores]\nbudget_gb = 0.000000001\n",
    };
    fs::write(&eevee, text).unwrap();
    let sync = || {
        let out = whooper(&p, &["store", "sync"]).output_locked().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // The conversation's host uses it while it runs, so it stays.
    assert!(host(&run, 1).is_some());
    let said = sync();
    assert!(!said.contains("deleted"), "{said}");
    assert_eq!(p.left().1.len(), 1);
    // Once it ends, the snapshot goes, past the budget, and the next ask sets up again.
    stop_host(&p, &run, 1);
    let said = sync();
    assert!(
        said.contains(&format!("run {}: deleted its setup snapshot", run_id(&run))),
        "{said}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
    assert!(
        read_json(&run.join("run.json"))["place"]
            .get("snapshot")
            .is_none()
    );
    answered(&ask(&p, &run, "Hello again.", None));
    stop_host(&p, &run, 2);
}
