//! Asks on a provider (src/ask_place.rs, src/ask_chat.rs): a conversation about a review that ran on
//! a provider is a chat that runs there too, one eevee Session from a setup snapshot, which whooper
//! run's host holds between messages, so a follow-up goes to the live environment. The review deletes
//! its own snapshot as it ends, so the first conversation sets the review's environment up again and
//! keeps that snapshot for the run's later asks until it is removed, cleaned, or evicted. Once the
//! conversation sits idle, or the user stops a turn, the host closes the session, saving it as
//! provider/state.tar.gz in the chat's folder and the checkouts' patches in provider/workspace/, and
//! deletes the environment; the next message resumes it in a new one.
//!
//! The provider is whooper-fake-provider, as in env_reviews.rs: each environment is a folder on this
//! Mac under $FAKE_PROVIDER_ROOT. The ask's AI is Devin, a stand-in `devin acp`
//! (env_reviews::devin_acp), whose answer says what it found: "turns <n>, agent <n>, loaded <session>,
//! a.txt <its lines>, new.txt <yes or no>".

use std::fs;
use std::path::{Path, PathBuf};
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

fn run_id(run: &Path) -> String {
    run.file_name().unwrap().to_str().unwrap().to_string()
}

/// The fields drop in order: whooper run stops, closing every chat's session, which saves it and
/// deletes its environment, before the Whooper checks that nothing it started is left.
struct Asking {
    host: Option<Started>,
    log: PathBuf,
    run: PathBuf,
    p: OnProvider,
}

impl Asking {
    /// provider_review, and whooper run, outside the schedule's hours, so it runs no round.
    fn new() -> Asking {
        let (p, run) = provider_review();
        Asking::on(p, run)
    }

    /// new, with conversations closing after idle minutes without a message.
    fn pausing(idle: f64) -> Asking {
        let (p, run) = provider_review();
        p.w.set_config(
            "[review]\n",
            &format!("[ask]\nprovider_idle_minutes = {idle}\n\n[review]\n"),
        );
        Asking::on(p, run)
    }

    fn on(p: OnProvider, run: PathBuf) -> Asking {
        crate::run_now::outside_hours(&p.w);
        let mut asking = Asking {
            host: None,
            log: p.w.root().join("run.log"),
            run,
            p,
        };
        asking.start_host();
        asking
    }

    /// Starts whooper run, whose provider reads <root>/quota (FAKE_PROVIDER_QUOTA).
    fn start_host(&mut self) {
        let out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .unwrap();
        let mut command = self.p.whooper(&["run"]);
        command
            .env("FAKE_PROVIDER_QUOTA", self.p.w.root().join("quota"))
            .stdout(out.try_clone().unwrap())
            .stderr(out);
        self.host = Some(Started::spawn(&mut command));
        wait_for("whooper run to wait for the next round", || {
            fs::read_to_string(&self.log)
                .unwrap_or_default()
                .contains("outside the [schedule] hours")
        });
    }

    /// Stops whooper run, which closes each chat's session, and waits for their environments to go.
    fn stop_host(&mut self) {
        drop(self.host.take());
        wait_for("the conversations' environments to go", || {
            self.p.left().0.is_empty()
        });
    }

    fn whooper(&self, args: &[&str]) -> std::process::Output {
        self.p.whooper(args).output_locked().unwrap()
    }

    /// Runs whooper ask <run> args, which must succeed, and returns what it printed as JSON.
    fn ok(&self, args: &[&str]) -> Value {
        let id = run_id(&self.run);
        let mut all = vec!["ask", id.as_str()];
        all.extend(args);
        all.push("--json");
        let out = self.whooper(&all);
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stderr),
            fs::read_to_string(&self.log).unwrap_or_default()
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Starts a conversation with question, without waiting, and returns its chat's id.
    fn start(&self, question: &str) -> String {
        self.ok(&[question])["chat"].as_str().unwrap().to_string()
    }

    /// Asks question in a new conversation and returns its chat's id and the answer.
    fn ask(&self, question: &str) -> (String, String) {
        let id = self.start(question);
        let answer = self.answered(&id);
        (id, answer)
    }

    /// Sends text in chat id, without waiting.
    fn send(&self, id: &str, text: &str) {
        self.ok(&["--chat", id, text]);
    }

    /// Sends a follow-up in chat id and returns its answer.
    fn follow(&self, id: &str, text: &str) -> String {
        self.send(id, text);
        self.answered(id)
    }

    /// The chat as whooper show --asks lists it.
    fn chat(&self, id: &str) -> Value {
        let shown: Value =
            serde_json::from_str(&self.p.w.ok(&["show", &run_id(&self.run), "--asks"])).unwrap();
        shown["chats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no chat {id}"))
    }

    fn items(&self, id: &str) -> Vec<Value> {
        self.chat(id)["chat"]["items"].as_array().unwrap().clone()
    }

    /// Waits until chat id's last turn ended, and returns how: its ended item.
    fn ended(&self, id: &str) -> Value {
        let mut last = Vec::new();
        wait_for(&format!("chat {id}'s turn to end"), || {
            let chat = self.chat(id)["chat"].clone();
            last = chat["items"].as_array().unwrap().clone();
            chat["status"] == "idle" && last.last().is_some_and(|i| i["kind"] == "ended")
        });
        last.last().unwrap().clone()
    }

    /// Waits until chat id's turn ends, which must complete, and returns its answer.
    fn answered(&self, id: &str) -> String {
        let ended = self.ended(id);
        assert_eq!(
            ended["reason"],
            "completed",
            "{ended}: {}",
            fs::read_to_string(&self.log).unwrap_or_default()
        );
        self.items(id)
            .iter()
            .rev()
            .find(|i| i["kind"] == "assistant")
            .unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The notes of chat id, in order.
    fn notes(&self, id: &str) -> Vec<String> {
        self.items(id)
            .iter()
            .filter(|i| i["kind"] == "note")
            .map(|i| i["text"].as_str().unwrap().to_string())
            .collect()
    }

    /// The folder of chat id in eevee-chat's store.
    fn folder(&self, id: &str) -> PathBuf {
        self.p.w.state.join("chats").join(id)
    }

    /// Waits until the conversations' environments are gone, as their sessions close.
    fn closed(&self) {
        let since = Instant::now();
        while !self.p.left().0.is_empty() {
            assert!(since.elapsed() < Duration::from_secs(60), "never closed");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The environments made from a snapshot for asks, oldest first.
    fn ask_creates(&self) -> Vec<Value> {
        self.p
            .sent("create")
            .into_iter()
            .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] != "setup")
            .collect()
    }

    /// How many environments set the review's environment up again for asks.
    fn setups(&self) -> usize {
        self.p
            .sent("create")
            .into_iter()
            .filter(|c| c["labels"]["job"] == "ask" && c["labels"]["phase"] == "setup")
            .count()
    }

    /// The prompt the stand-in got k-th, counting from 1.
    fn prompt(&self, k: usize) -> String {
        fs::read_to_string(self.p.w.fakes.join(format!("asks/{k}.prompt"))).unwrap()
    }
}

/// A conversation that sets the review's environment up again, keeping its snapshot, and whose
/// session has closed.
fn asked() -> Asking {
    let a = Asking::pausing(0.02);
    a.ask("Hello.");
    a.closed();
    a
}

#[test]
fn a_follow_up_reuses_the_live_environment() {
    let a = Asking::new();
    let (id, first) = a.ask("What does a.txt hold?");
    assert_eq!(first, "turns 0, agent 1, loaded none, a.txt 2, new.txt no");
    let chat = a.chat(&id);
    assert_eq!(chat["provider"], "fake", "{chat}");
    assert_eq!(chat["ask"], 1, "{chat}");
    assert_eq!(
        a.follow(&id, "And now?"),
        "turns 1, agent 1, loaded none, a.txt 2, new.txt no"
    );
    // It said where it works.
    let notes = a.notes(&id);
    assert_eq!(
        notes,
        [
            "Setting up the review's environment again, about 1 minute: its snapshot is gone, so the setup runs from the image",
            "Working in an environment on provider fake, which stays while the conversation goes on."
        ]
    );

    // One environment from the review's snapshot, in the head's checkout, for both messages,
    // labelled with the ask number the chat took.
    let created = a.ask_creates();
    assert_eq!(created.len(), 1, "{created:?}");
    let snapshot = read_json(&a.run.join("run.json"))["place"]["snapshot"].clone();
    assert!(snapshot.is_string());
    assert_eq!(created[0]["from_snapshot"], snapshot);
    assert_eq!(created[0]["labels"]["product"], "whooper");
    assert_eq!(created[0]["labels"]["run"], run_id(&a.run).as_str());
    assert_eq!(created[0]["labels"]["ask"], "1");
    assert!(a.run.join("asks/1.prompt.md").is_file());
    let starts = fs::read_to_string(a.p.w.fakes.join("devin-starts")).unwrap();
    assert!(starts.trim_end().ends_with("/workspace/head"), "{starts}");
    assert!(starts.contains("acp"), "{starts}");
    // The agent there carries the chat's marker, which the confirmed actions refuse.
    let markers = fs::read_to_string(a.p.w.fakes.join("devin-markers")).unwrap();
    assert_eq!(markers, format!("{id}\n"));
    // It holds no GitHub login, and reads GitHub through its reader's bridge.
    let messages = a.p.messages();
    let agent = messages
        .iter()
        .find(|(way, m)| {
            *way == '>' && m["method"] == "exec" && m["params"]["argv"].to_string().contains("acp")
        })
        .map(|(_, m)| m["params"]["env"].clone())
        .expect("the agent's start");
    for login in ["GH_TOKEN", "GITHUB_TOKEN"] {
        assert!(agent.get(login).is_none_or(|t| t == ""), "{agent}");
    }
    assert!(
        agent["WHOOPER_GITHUB_READER"]
            .as_str()
            .is_some_and(|r| r.contains('@')),
        "{agent}"
    );
    // The session got the review's instructions, which name the environment's paths, not this
    // Mac's, with the rules it is refused there; each message came alone.
    let instructions = fs::read_to_string(a.folder(&id).join("files/instructions.md")).unwrap();
    for part in [
        "## Your workspace",
        "an environment of your own on provider fake",
        "/whooper/run",
        "## This conversation",
    ] {
        assert!(instructions.contains(part), "no {part} in {instructions}");
    }
    assert!(!instructions.contains(&a.run.display().to_string()));
    assert!(!instructions.contains("github_read"), "{instructions}");
    assert_eq!(a.prompt(1), "What does a.txt hold?");
    assert_eq!(a.prompt(2), "And now?");
}

#[test]
fn asks_on_a_provider_run_devin_in_bypass_mode() {
    let a = Asking::new();
    let (id, _) = a.ask("Devin, at full?");
    let config = a.folder(&id).join("files/turn.devin-config.json");
    assert!(config.is_file(), "the ask's Devin config is kept");
    let modes = fs::read_to_string(a.p.w.fakes.join("devin-modes")).unwrap();
    assert_eq!(modes, "bypass\n");
}

#[test]
fn an_idle_conversation_closes_and_resumes_with_its_edits() {
    let a = Asking::pausing(0.02);
    let (id, first) = a.ask("EDIT a.txt, please.");
    assert_eq!(
        first,
        "turns 0, agent 1, loaded none, a.txt 2 edited, new.txt yes"
    );
    a.closed();
    let kept = a.folder(&id).join("provider");
    assert!(kept.join("state.tar.gz").is_file());
    let patch = fs::read_to_string(kept.join("workspace/head.patch")).unwrap();
    assert!(patch.contains("+edited"), "{patch}");
    // The next message resumes in a new environment.
    assert_eq!(
        a.follow(&id, "What does a.txt hold now?"),
        "turns 1, agent 2, loaded s1, a.txt 2 edited, new.txt yes"
    );
    assert_eq!(a.ask_creates().len(), 2);
    // A new conversation starts from the PR's head, under a number of its own.
    let (other, answer) = a.ask("And in a new conversation?");
    assert!(
        answer.ends_with("loaded none, a.txt 2, new.txt no"),
        "{answer}"
    );
    assert_eq!(a.chat(&other)["ask"], 2);
}

#[test]
fn a_stale_workspace_patch_starts_clean_and_says_so() {
    let a = Asking::pausing(0.02);
    let (id, _) = a.ask("EDIT a.txt, please.");
    a.closed();
    // A patch that no longer applies to the snapshot's checkouts.
    fs::write(
        a.folder(&id).join("provider/workspace/head.patch"),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-nothing like this\n+x\n",
    )
    .unwrap();
    let second = a.follow(&id, "What does a.txt hold now?");
    assert!(
        second.ends_with("loaded s1, a.txt 2, new.txt no"),
        "{second}"
    );
    // A save of that environment brings the mark back, which the session's next open tells, to
    // the user and to the agent, once.
    a.closed();
    assert!(a.folder(&id).join("provider/workspace/stale").is_file());
    a.follow(&id, "And now?");
    let said = "The conversation's earlier edits no longer applied to the review's checkouts when its environment last started again, so it went on from the PR's head.";
    let told = |a: &Asking| a.notes(&id).iter().filter(|n| *n == said).count();
    assert_eq!(told(&a), 1, "{:?}", a.notes(&id));
    assert!(
        a.prompt(3)
            .starts_with("Your earlier edits to the checkouts no longer applied"),
        "{}",
        a.prompt(3)
    );
    a.closed();
    a.follow(&id, "Again?");
    assert_eq!(told(&a), 1, "{:?}", a.notes(&id));
}

#[test]
fn edits_that_cant_carry_keep_the_answer_and_tell_the_user_and_the_agent() {
    let a = Asking::pausing(0.02);
    for (question, why) in [
        (
            "EDIT, and NESTED.",
            "git couldn't record the edits in the head checkout",
        ),
        ("EDIT, and BIG.", "over the 32 MiB Whooper carries"),
    ] {
        let (id, first) = a.ask(question);
        assert!(first.ends_with("a.txt 2 edited, new.txt yes"), "{first}");
        a.closed();
        assert!(a.folder(&id).join("provider/workspace/lost").is_file());
        let next = a.follow(&id, "And now?");
        assert!(next.ends_with("loaded s1, a.txt 2, new.txt no"), "{next}");
        let notes = a.notes(&id);
        let note = notes.last().unwrap();
        assert!(
            note.starts_with("The conversation's edits to the checkouts from before its environment paused didn't carry, so this answer starts from the PR's head: "),
            "{notes:?}"
        );
        assert!(note.contains(why), "{note}");
        // The agent read it first, in its own words, then the message.
        let k = fs::read_dir(a.p.w.fakes.join("asks")).unwrap().count();
        let told = a.prompt(k);
        assert!(
            told.starts_with("Your edits to the checkouts from before this conversation's environment paused didn't carry over, so the checkouts are at the PR's head again: "),
            "{told}"
        );
        assert!(told.contains(why) && told.ends_with("And now?"), "{told}");
        a.closed();
    }
}

#[test]
fn follow_ups_sent_during_a_turn_queue_and_run_in_order() {
    let a = Asking::new();
    let (id, _) = a.ask("First.");
    a.send(&id, "SLOW second.");
    a.send(&id, "Third.");
    let chat = a.chat(&id)["chat"].clone();
    assert_eq!(chat["queue"].as_array().unwrap().len(), 1, "{chat}");
    wait_for("both to be answered", || {
        let items = a.items(&id);
        items.iter().filter(|i| i["kind"] == "ended").count() == 3
            && a.chat(&id)["chat"]["status"] == "idle"
    });
    let answers: Vec<String> = a
        .items(&id)
        .iter()
        .filter(|i| i["kind"] == "assistant")
        .map(|i| i["text"].as_str().unwrap()[..7].to_string())
        .collect();
    assert_eq!(answers, ["turns 0", "turns 1", "turns 2"]);
    assert_eq!(a.ask_creates().len(), 1);
}

#[test]
fn a_stop_closes_the_session_deleting_its_environment_and_the_next_message_resumes_it() {
    let a = Asking::new();
    let (id, _) = a.ask("EDIT a.txt, please.");
    a.send(&id, "SLEEP now.");
    let pid = a.p.w.fakes.join("asleep.pid");
    wait_for("the agent to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(a.p.left().0.len(), 1);
    a.ok(&["--chat", &id, "--stop"]);
    assert_eq!(a.ended(&id)["reason"], "interrupted");
    wait_for("the environment to go", || a.p.left().0.is_empty());
    assert_eq!(a.p.left().1.len(), 1, "the review's snapshot stays");
    let sleeper: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(sleeper, 30));
    // The next message resumes the session the stop saved, with the edits.
    let next = a.follow(&id, "Still there?");
    assert!(
        next.ends_with("loaded s1, a.txt 2 edited, new.txt yes"),
        "{next}"
    );
    assert_eq!(a.ask_creates().len(), 2);
}

#[test]
fn a_provider_without_room_at_resume_fails_the_message_and_keeps_the_session_for_the_next() {
    let a = Asking::pausing(0.02);
    let (id, _) = a.ask("EDIT a.txt, please.");
    a.closed();
    let archive = fs::read(a.folder(&id).join("provider/state.tar.gz")).unwrap();
    let quota = a.p.w.root().join("quota");
    fs::write(&quota, "snapshot").unwrap();
    a.send(&id, "Still there?");
    let ended = a.ended(&id);
    assert_eq!(ended["reason"], "failed", "{ended}");
    let error = ended["error"].as_str().unwrap();
    assert!(
        error.contains("provider fake couldn't start the conversation's environment again"),
        "{error}"
    );
    assert_eq!(
        fs::read(a.folder(&id).join("provider/state.tar.gz")).unwrap(),
        archive
    );
    fs::remove_file(&quota).unwrap();
    let next = a.follow(&id, "And now?");
    assert!(
        next.ends_with("loaded s1, a.txt 2 edited, new.txt yes"),
        "{next}"
    );
}

#[test]
fn fixes_on_a_provider_is_refused() {
    let (p, run) = provider_review();
    p.place("review = \"fake\"\nask = \"fake\"\n");
    let out = p
        .whooper(&["ask", &run_id(&run), "--fixes", "1"])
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
    // From the snapshot the first conversation kept, so no setup runs: the agent's own check says
    // why.
    let a = asked();
    a.p.w.set_config("ask = \"devin\"", "ask = \"claude\"");
    fs::remove_file(a.p.w.fakes.join("claude")).unwrap();
    let id = a.start("Claude?");
    let ended = a.ended(&id);
    assert_eq!(ended["reason"], "failed", "{ended}");
    let error = ended["error"].as_str().unwrap();
    for words in [
        crate::env_reviews::NO_CLAUDE,
        "use Devin for asks on a provider",
    ] {
        assert!(error.contains(words), "{words}: {error}");
    }
}

#[test]
fn a_review_on_the_mac_asks_on_the_mac() {
    let p = OnProvider::new(Some(environment("true", "true")));
    asker(&p.w);
    // [whooper] ask doesn't move an ask: a review that ran on this Mac asks here.
    p.place("ask = \"fake\"\n");
    let run = reviewed(&p.review());
    // It is a chat on this Mac (tests/blackbox/ask_chat.rs); no environment starts for it, and it
    // takes no ask number.
    let out = p
        .whooper(&["ask", &run_id(&run), "What does a.txt hold?", "--json"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(started["chat"].is_string(), "{started}");
    assert!(p.sent("create").is_empty());
    assert!(!run.join("asks/1.prompt.md").exists());
    let shown: Value = serde_json::from_str(&p.w.ok(&["show", &run_id(&run), "--asks"])).unwrap();
    assert_eq!(shown["chats"][0]["provider"], Value::Null, "{shown}");
}

#[test]
fn a_conversation_whose_provider_is_gone_is_a_chat_on_this_mac_saying_why() {
    let (p, run) = provider_review();
    // eevee's config no longer names the provider the review ran on.
    fs::write(p.w.root().join("eevee.toml"), "").unwrap();
    let a = Asking::on(p, run);
    let creates = a.p.sent("create").len();
    let (id, answer) = a.ask("What does a.txt hold?");
    assert!(answer.ends_with("a.txt 2, new.txt no"), "{answer}");
    assert_eq!(
        a.notes(&id),
        [
            "This answer ran on this Mac, not on provider fake, where the review ran: eevee's config no longer names that provider."
        ]
    );
    assert_eq!(a.p.sent("create").len(), creates);
    assert_eq!(a.chat(&id)["provider"], "fake");
}

// The review's snapshot stays for its asks until the review is removed or cleaned.

#[test]
fn a_provider_review_deletes_its_snapshot_and_the_first_ask_sets_up_again_keeping_its_own() {
    let (p, run) = provider_review();
    // The review's snapshot went as it ended.
    assert_eq!(p.left(), (vec![], vec![]));
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place.get("snapshot"), None, "{place}");
    p.w.set_config(
        "[review]\n",
        "[ask]\nprovider_idle_minutes = 0.02\n\n[review]\n",
    );
    let a = Asking::on(p, run);
    // The first conversation sets the review's environment up again, saying so as it goes, and
    // keeps the snapshot, with its size, for the run's later asks.
    let (id, _) = a.ask("Hello.");
    let notes = a.notes(&id);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("the setup runs from the image")),
        "{notes:?}"
    );
    a.closed();
    assert_eq!(a.setups(), 1);
    assert_eq!(a.p.left().1.len(), 1);
    let place = read_json(&a.run.join("run.json"))["place"].clone();
    assert!(place["snapshot"].is_string(), "{place}");
    assert!(place["snapshot_path"].is_string(), "{place}");
    assert!(place["snapshot_at"].is_i64(), "{place}");
    assert!(place["snapshot_bytes"].is_u64(), "{place}");
    // A second conversation starts from it, with no setup.
    a.ask("Hello again.");
    a.closed();
    assert_eq!(a.setups(), 1);
    let created = a.ask_creates();
    assert_eq!(
        created[1]["from_snapshot"], place["snapshot"],
        "{created:?}"
    );
    // whooper clean --yes leaves a young one alone.
    let out = a.whooper(&["clean", "--yes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(a.p.left().1.len(), 1);
}

#[test]
fn remove_deletes_the_snapshot() {
    let a = asked();
    assert_eq!(a.p.left().1.len(), 1);
    let out = a.whooper(&["remove", &run_id(&a.run)]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait_for("the snapshot to go", || a.p.left() == (vec![], vec![]));
    wait_for("run.json to drop the snapshot", || {
        read_json(&a.run.join("run.json"))["place"]
            .get("snapshot")
            .is_none()
    });
}

#[test]
fn clean_deletes_snapshots_older_than_the_setting() {
    let a = asked();
    let file = a.run.join("run.json");
    let mut ran = read_json(&file);
    let days_ago = |days: i64| jiff::Timestamp::now().as_second() - days * 24 * 3600;
    ran["place"]["snapshot_at"] = json!(days_ago(3));
    fs::write(&file, ran.to_string()).unwrap();
    let clean = |args: &[&str]| {
        let out = a.whooper(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // 3 days is young at the default 14, and at a setting so large its days don't fit in seconds.
    clean(&["clean", "--yes"]);
    assert_eq!(a.p.left().1.len(), 1);
    a.p.w.set_config(
        "[ask]\n",
        "[ask]\nprovider_snapshot_days = 9223372036854775807\n",
    );
    clean(&["clean", "--yes"]);
    assert_eq!(a.p.left().1.len(), 1);
    // At 2 days it is old: whooper clean says so, and --yes deletes it.
    a.p.w.set_config(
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
    assert_eq!(a.p.left(), (vec![], vec![]));
    assert!(read_json(&file)["place"].get("snapshot").is_none());
}

#[test]
fn a_follow_up_whose_snapshot_is_gone_sets_the_environment_up_again() {
    let a = Asking::pausing(0.02);
    let (id, _) = a.ask("First.");
    a.closed();
    let out = a.whooper(&["clean", "--run", &run_id(&a.run), "--snapshot"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait_for("the snapshot to go", || a.p.left().1.is_empty());
    assert_eq!(a.setups(), 1);
    // The follow-up runs on the provider still, after setting the review's environment up again.
    let second = a.follow(&id, "And now?");
    assert_eq!(a.setups(), 2);
    assert!(second.ends_with("a.txt 2, new.txt no"), "{second}");
    assert!(
        !a.notes(&id).iter().any(|n| n.contains("ran on this Mac")),
        "{:?}",
        a.notes(&id)
    );
}

#[test]
fn the_store_budget_counts_the_snapshots_chats_keep_and_deletes_one_nothing_uses() {
    let mut a = Asking::new();
    a.ask("Hello.");
    assert_eq!(a.p.left().1.len(), 1);
    // eevee's budget for stores and the snapshots products keep, which this one is over.
    let eevee = a.p.w.root().join("eevee.toml");
    let text = fs::read_to_string(&eevee).unwrap();
    let text = match text.contains("[stores]\n") {
        true => text.replace("[stores]\n", "[stores]\nbudget_gb = 0.000000001\n"),
        false => text + "\n[stores]\nbudget_gb = 0.000000001\n",
    };
    fs::write(&eevee, text).unwrap();
    let sync = |a: &Asking| {
        let out = a.whooper(&["store", "sync"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // whooper run's chat uses it while its session is open, so it stays.
    let said = sync(&a);
    assert!(!said.contains("deleted"), "{said}");
    assert_eq!(a.p.left().1.len(), 1);
    // Once it closes, the snapshot goes, past the budget.
    a.stop_host();
    let said = sync(&a);
    assert!(
        said.contains(&format!(
            "run {}: deleted its setup snapshot",
            run_id(&a.run)
        )),
        "{said}"
    );
    assert_eq!(a.p.left(), (vec![], vec![]));
}

#[test]
fn an_old_conversation_on_a_provider_converts_to_a_chat_that_resumes_its_session() {
    let mut a = Asking::pausing(0.02);
    let (id, answer) = a.ask("EDIT a.txt, please.");
    a.closed();
    a.stop_host();
    // As a conversation on the provider kept it before chats: its first ask's record, its session
    // archive, its checkouts' patches, and the session the archive holds.
    let asks = a.run.join("asks");
    let kept = a.folder(&id).join("provider");
    fs::rename(kept.join("state.tar.gz"), asks.join("1.state.tar.gz")).unwrap();
    fs::rename(kept.join("workspace"), asks.join("1.workspace")).unwrap();
    fs::write(
        asks.join("1.state.json"),
        json!({"agent": "devin", "id": "s1", "asked_at": 0}).to_string(),
    )
    .unwrap();
    fs::write(
        asks.join("1.json"),
        json!({"id": 1, "thread": 1, "question": "EDIT a.txt, please.", "answer": answer,
               "status": "answered", "agent": "devin", "place": "fake",
               "started_at": "2031-07-27T01:02:46Z"})
        .to_string(),
    )
    .unwrap();
    fs::remove_file(a.run.join("chats.json")).unwrap();
    a.start_host();
    wait_for("the conversion", || a.run.join("chats.json").is_file());
    let shown: Value =
        serde_json::from_str(&a.p.w.ok(&["show", &run_id(&a.run), "--asks"])).unwrap();
    let chat = shown["chats"][0].clone();
    assert_eq!(chat["provider"], "fake", "{chat}");
    assert_eq!(chat["ask"], 1, "{chat}");
    let converted = chat["id"].as_str().unwrap().to_string();
    let kinds: Vec<&str> = chat["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["user", "assistant", "ended", "note"]);
    // The old files left asks/, but for the prompt that keeps its number taken.
    assert!(!asks.join("1.json").exists());
    assert!(!asks.join("1.state.tar.gz").exists());
    assert!(asks.join("1.prompt.md").is_file());
    let converted_folder = a.folder(&converted).join("provider");
    assert!(converted_folder.join("state.tar.gz").is_file());
    // Its next message resumes the session with its edits, on the provider.
    let next = a.follow(&converted, "Still there?");
    assert_eq!(
        next,
        "turns 1, agent 2, loaded s1, a.txt 2 edited, new.txt yes"
    );
    assert_eq!(a.ask_creates().last().unwrap()["labels"]["ask"], "1");
}
