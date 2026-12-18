//! Asks on a provider (src/ask_place.rs): an ask about a review that ran on a provider runs there too,
//! one message per environment, from the review's setup snapshot, which the review keeps for its
//! asks until it is removed or cleaned. Between messages the conversation's state lives on this Mac:
//! the CLI's session as asks/<n>.state.tar.gz, which eevee packs and restores, and what the agent
//! changed in the checkouts as asks/<n>.workspace.tar.gz, which the next message applies.
//!
//! The provider is whooper-fake-provider, as in env_reviews.rs: each environment is a folder on this
//! Mac under $FAKE_PROVIDER_ROOT, and the stand-in claude finds its session store and the head's
//! checkout there.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use crate::env_reviews::{OnProvider, environment, reviewed};

/// A claude that reviews as env_reviews' agent does and answers each ask with what it found: how
/// many turns its session store held, the session it resumed, a.txt in the folder it runs in, and
/// whether new.txt is there. A prompt with EDIT appends a line to a.txt and adds new.txt; with
/// NESTED, it leaves a git repository with no commit in nested/; with BIG, 36 MB of random bytes in
/// big.bin. One with SLOW waits 2 seconds first, one with WAIT 8; one with SLEEP writes its pid and
/// sleeps. Each ask keeps its
/// arguments, prompt, and working folder in <fakes>/asks/<pid>/.
fn asker(w: &Whooper) {
    w.fake_claude("");
    w.fake(
        "claude",
        r#"case "$*" in
  *--json-schema*) cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md"; cat "${0%/*}/result.json" ;;
  *) prompt=$(cat)
     root="${FAKE_PROVIDER_ROOT-}"
     d="${0%/*}/asks/$$"; mkdir -p "$d"; printf '%s' "$prompt" > "$d/prompt"; printf '%s\n' "$@" > "$d/args"; pwd -P > "$d/cwd"
     store="$root$HOME/.claude/projects/whooper"
     resumed=none
     for a in "$@"; do case "$a" in --resume=*) resumed=${a#--resume=} ;; esac; done
     case "$prompt" in *SLEEP*) echo $$ > "${0%/*}/asleep.pid"; sleep 600 ;; esac
     case "$prompt" in *SLOW*) sleep 2 ;; esac
     case "$prompt" in *WAIT*) sleep 8 ;; esac
     turns=0; [ -f "$store/s1.jsonl" ] && turns=$(wc -l < "$store/s1.jsonl" | tr -d ' ')
     mkdir -p "$store"; echo turn >> "$store/s1.jsonl"
     case "$prompt" in *EDIT*) echo edited >> a.txt; echo new > new.txt ;; esac
     case "$prompt" in *NESTED*) mkdir -p nested && git -C nested init -q ;; esac
     case "$prompt" in *BIG*) head -c 36000000 /dev/urandom > big.bin ;; esac
     a=$(tr '\n' ' ' < a.txt | sed 's/ *$//'); new=no; [ -f new.txt ] && new=yes
     echo '{"type":"system","subtype":"init","session_id":"s1"}'
     printf '{"type":"result","subtype":"success","result":"turns %s, resumed %s, a.txt %s, new.txt %s"}\n' "$turns" "$resumed" "$a" "$new" ;;
esac"#,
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

/// Asks question in run, a follow-up in conversation thread when given, and returns what whooper ask
/// did.
fn ask(p: &OnProvider, run: &Path, question: &str, thread: Option<u64>) -> Output {
    let id = run_id(run);
    let thread = thread.map(|t| t.to_string());
    let mut args = vec!["ask", id.as_str(), question, "--json"];
    if let Some(t) = &thread {
        args.extend(["--thread", t.as_str()]);
    }
    p.whooper(&args).output().unwrap()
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
        .filter(|c| c["labels"]["job"] == "ask")
        .collect()
}

/// The arguments each ask's claude ran with, by the order they started.
fn ask_args(w: &Whooper) -> Vec<String> {
    let mut seen: Vec<(std::time::SystemTime, String)> = fs::read_dir(w.fakes.join("asks"))
        .map(|d| {
            d.map(|e| {
                let path = e.unwrap().path().join("args");
                (
                    fs::metadata(&path).and_then(|m| m.modified()).unwrap(),
                    fs::read_to_string(&path).unwrap(),
                )
            })
            .collect()
        })
        .unwrap_or_default();
    seen.sort();
    seen.into_iter().map(|(_, args)| args).collect()
}

#[test]
fn a_follow_up_on_a_provider_resumes_from_the_state_archive() {
    let (p, run) = provider_review();
    let first = answered(&ask(&p, &run, "What does a.txt hold?", None));
    assert_eq!(
        first["answer"],
        "turns 0, resumed none, a.txt 2, new.txt no"
    );
    assert_eq!(first["place"], "fake", "{first}");
    assert!(run.join("asks/1.state.tar.gz").is_file());
    let second = answered(&ask(&p, &run, "And now?", Some(1)));
    assert_eq!(second["answer"], "turns 1, resumed s1, a.txt 2, new.txt no");
    assert_eq!(second["place"], "fake", "{second}");

    // Each message ran in an environment of its own from the review's snapshot, in the head's
    // checkout, and nothing of them is left: the snapshot stays for the conversation's next one.
    let created = ask_creates(&p);
    assert_eq!(created.len(), 2, "{created:?}");
    let snapshot = read_json(&run.join("run.json"))["place"]["snapshot"].clone();
    assert!(snapshot.is_string());
    for create in &created {
        assert_eq!(create["from_snapshot"], snapshot);
        assert_eq!(create["labels"]["product"], "whooper");
        assert_eq!(create["labels"]["run"], run_id(&run).as_str());
    }
    assert_eq!(p.left().0, Vec::<String>::new());
    assert_eq!(p.left().1.len(), 1);
    // The follow-up's prompt names the environment's paths, not this Mac's.
    let prompts: Vec<String> = fs::read_dir(p.w.fakes.join("asks"))
        .unwrap()
        .map(|e| fs::read_to_string(e.unwrap().path().join("prompt")).unwrap())
        .collect();
    for prompt in &prompts {
        assert!(!prompt.contains(&run.display().to_string()), "{prompt}");
    }
}

#[test]
fn edits_carry_to_the_next_message() {
    let (p, run) = provider_review();
    let first = answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    assert_eq!(
        first["answer"],
        "turns 0, resumed none, a.txt 2 edited, new.txt yes"
    );
    assert!(run.join("asks/1.workspace.tar.gz").is_file());
    let second = answered(&ask(&p, &run, "What does a.txt hold now?", Some(1)));
    assert_eq!(
        second["answer"],
        "turns 1, resumed s1, a.txt 2 edited, new.txt yes"
    );
    // A new conversation starts from the PR's head.
    let other = answered(&ask(&p, &run, "And in a new conversation?", None));
    assert_eq!(
        other["answer"],
        "turns 0, resumed none, a.txt 2, new.txt no"
    );
}

#[test]
fn a_stale_workspace_patch_starts_clean_and_says_so() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    // A patch that no longer applies to the snapshot's checkouts.
    let patches = p.w.root().join("patches");
    fs::create_dir_all(&patches).unwrap();
    fs::write(
        patches.join("head.patch"),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-nothing like this\n+x\n",
    )
    .unwrap();
    let made = std::process::Command::new("tar")
        .arg("-czf")
        .arg(run.join("asks/1.workspace.tar.gz"))
        .arg("-C")
        .arg(&patches)
        .arg("head.patch")
        .status()
        .unwrap();
    assert!(made.success());
    let second = answered(&ask(&p, &run, "What does a.txt hold now?", Some(1)));
    let answer = second["answer"].as_str().unwrap();
    assert!(
        answer.starts_with(
            "The conversation's earlier edits no longer apply to the review's checkouts, so this answer started from the PR's head."
        ),
        "{answer}"
    );
    assert!(
        answer.ends_with("turns 1, resumed s1, a.txt 2, new.txt no"),
        "{answer}"
    );
}

#[test]
fn edits_that_cant_carry_keep_the_answer_and_say_so() {
    let (p, run) = provider_review();
    for (question, why) in [
        (
            "EDIT, and NESTED.",
            "git couldn't record the edits in the head checkout",
        ),
        ("EDIT, and BIG.", "over the 32 MiB Whooper carries"),
    ] {
        let first = answered(&ask(&p, &run, question, None));
        let answer = first["answer"].as_str().unwrap();
        assert!(
            answer.starts_with("This message's edits to the checkouts don't carry to the conversation's next message, which starts from the PR's head: "),
            "{answer}"
        );
        assert!(answer.contains(why), "{answer}");
        assert!(answer.ends_with("a.txt 2 edited, new.txt yes"), "{answer}");
        let n = first["id"].as_u64().unwrap();
        assert!(!run.join(format!("asks/{n}.workspace.tar.gz")).exists());
        // The next message resumes the session from the PR's head.
        let next = answered(&ask(&p, &run, "And now?", Some(n)));
        assert_eq!(next["answer"], "turns 1, resumed s1, a.txt 2, new.txt no");
    }
}

#[test]
fn two_follow_ups_at_once_resume_in_order() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "First.", None));
    let id = run_id(&run);
    let mut slow = p
        .whooper(&["ask", &id, "SLOW second.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let third = p
        .whooper(&["ask", &id, "Third.", "--thread", "1", "--json"])
        .output()
        .unwrap();
    assert!(slow.wait().unwrap().success());
    let third = answered(&third);
    // The second held the conversation, so the third resumed the session the second saved.
    let second = read_json(&run.join("asks/2.json"));
    let mut turns: Vec<String> = [&second, &third]
        .iter()
        .map(|r| r["answer"].as_str().unwrap()[..7].to_string())
        .collect();
    turns.sort();
    assert_eq!(turns, ["turns 1", "turns 2"]);
}

#[test]
fn stop_deletes_the_environment_and_keeps_the_archives() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "EDIT a.txt, please.", None));
    let state = fs::read(run.join("asks/1.state.tar.gz")).unwrap();
    let workspace = fs::read(run.join("asks/1.workspace.tar.gz")).unwrap();
    let id = run_id(&run);
    let mut asking = p
        .whooper(&["ask", &id, "SLEEP now.", "--thread", "1", "--json"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = p.w.fakes.join("asleep.pid");
    wait_for("the agent to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(p.left().0.len(), 1);
    let stopped = Instant::now();
    let out = p.whooper(&["ask", &id, "--stop", "2"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = asking.wait();
    while !p.left().0.is_empty() && stopped.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(p.left().0, Vec::<String>::new());
    assert_eq!(p.left().1.len(), 1, "the review's snapshot stays");
    assert_eq!(p.ended_ask(&run, 2)["status"], "stopped");
    let agent: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(agent, 10));
    assert_eq!(fs::read(run.join("asks/1.state.tar.gz")).unwrap(), state);
    assert_eq!(
        fs::read(run.join("asks/1.workspace.tar.gz")).unwrap(),
        workspace
    );
    // The next follow-up resumes from what the first message saved.
    let next = answered(&ask(&p, &run, "Still there?", Some(1)));
    assert_eq!(
        next["answer"],
        "turns 1, resumed s1, a.txt 2 edited, new.txt yes"
    );
}

#[test]
fn fixes_on_a_provider_is_refused() {
    let (p, run) = provider_review();
    p.place("review = \"fake\"\nask = \"fake\"\n");
    let out = p
        .whooper(&["ask", &run_id(&run), "--fixes", "1"])
        .output()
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
fn a_review_on_the_mac_asks_on_the_mac() {
    let p = OnProvider::new(Some(environment("true", "true")));
    asker(&p.w);
    // [whooper] ask doesn't move an ask: a review that ran on this Mac asks here.
    p.place("ask = \"fake\"\n");
    let run = reviewed(&p.review());
    let record = answered(&ask(&p, &run, "What does a.txt hold?", None));
    assert_eq!(record["place"], Value::Null, "{record}");
    assert!(p.sent("create").is_empty());
    assert!(
        record["answer"]
            .as_str()
            .unwrap()
            .ends_with("a.txt 2, new.txt no")
    );
}

#[test]
fn asks_on_a_provider_run_at_full_and_devin_without_acp() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "Claude, at full?", None));
    let args = ask_args(&p.w);
    assert!(
        args[0].contains("--dangerously-skip-permissions"),
        "{args:?}"
    );

    // Devin's asks there run `devin -p` in dangerous mode, resuming its session, never `devin acp`.
    let calls = p.w.root().join("devin-calls");
    p.w.fake(
        "devin",
        &format!(
            r#"echo "$*" >> '{}'
if [ "$1" = rm ] || [ "$1" = acp ]; then exit 0; fi
root="${{FAKE_PROVIDER_ROOT-}}"
store="$root$HOME/.local/share/devin/cli"
mkdir -p "$store"; echo turn >> "$store/sessions.db"
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
echo '{{"session_id": "d1", "steps": []}}' > "$root$export"
echo "devin turns $(wc -l < "$store/sessions.db" | tr -d ' ')""#,
            calls.display()
        ),
    );
    p.w.set_config(
        "review = \"claude\"\n",
        "review = \"claude\"\nask = \"devin\"\n",
    );
    let first = p
        .whooper(&["ask", &run_id(&run), "Devin?", "--json"])
        .env(
            "FAKE_PROVIDER_SECRET_DEVIN_CREDS",
            "devin_api_key = \"devin-5ecret-1\"\n",
        )
        .output()
        .unwrap();
    let first = answered(&first);
    assert_eq!(first["answer"], "devin turns 1");
    let n = first["id"].as_u64().unwrap();
    let second = p
        .whooper(&[
            "ask",
            &run_id(&run),
            "Devin again?",
            "--thread",
            &n.to_string(),
            "--json",
        ])
        .env(
            "FAKE_PROVIDER_SECRET_DEVIN_CREDS",
            "devin_api_key = \"devin-5ecret-1\"\n",
        )
        .output()
        .unwrap();
    assert_eq!(answered(&second)["answer"], "devin turns 2");
    let calls = fs::read_to_string(&calls).unwrap();
    assert!(!calls.lines().any(|l| l.starts_with("acp")), "{calls}");
    let asked: Vec<&str> = calls.lines().filter(|l| l.starts_with("-p")).collect();
    assert_eq!(asked.len(), 2, "{calls}");
    assert!(
        asked
            .iter()
            .all(|l| l.contains("--permission-mode dangerous")),
        "{calls}"
    );
    assert!(asked[1].contains("--resume=d1"), "{calls}");
}

// Task 4: the review's snapshot stays for its asks until the review is removed or cleaned.

#[test]
fn a_provider_review_keeps_its_snapshot_after_it_ends() {
    let (p, run) = provider_review();
    let (environments, snapshots) = p.left();
    assert_eq!(environments, Vec::<String>::new());
    assert_eq!(snapshots.len(), 1);
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert!(place["snapshot"].is_string(), "{place}");
    assert!(place["snapshot_path"].is_string(), "{place}");
    assert!(place["snapshot_at"].is_i64(), "{place}");
    // whooper clean --yes leaves a young one alone.
    let out = p.whooper(&["clean", "--yes"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(p.left().1.len(), 1);
}

#[test]
fn remove_deletes_the_snapshot() {
    let (p, run) = provider_review();
    let out = p.whooper(&["remove", &run_id(&run)]).output().unwrap();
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
    let asking = p
        .whooper(&["ask", &id, "WAIT for it.", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("the ask's environment", || !p.left().0.is_empty());
    let out = p.whooper(&["remove", &id]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = asking.wait_with_output().unwrap();
    answered(&out);
    wait_for("the snapshot to go", || p.left() == (vec![], vec![]));
}

#[test]
fn clean_deletes_snapshots_older_than_the_setting() {
    let (p, run) = provider_review();
    let file = run.join("run.json");
    let mut ran = read_json(&file);
    let days_ago = |days: i64| jiff::Timestamp::now().as_second() - days * 24 * 3600;
    ran["place"]["snapshot_at"] = json!(days_ago(3));
    fs::write(&file, ran.to_string()).unwrap();
    let clean = |args: &[&str]| {
        let out = p.whooper(args).output().unwrap();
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
    let (p, run) = provider_review();
    p.place("");
    let file = run.join("run.json");
    let mut ran = read_json(&file);
    ran["place"]["snapshot_at"] = json!(jiff::Timestamp::now().as_second() - 30 * 24 * 3600);
    fs::write(&file, ran.to_string()).unwrap();
    let out = p.whooper(&["clean", "--yes"]).output().unwrap();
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
fn a_follow_up_whose_snapshot_is_gone_runs_on_the_mac_saying_why() {
    let (p, run) = provider_review();
    answered(&ask(&p, &run, "First.", None));
    let out = p
        .whooper(&["clean", "--run", &run_id(&run)])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(p.left(), (vec![], vec![]));
    let creates = p.sent("create").len();
    let second = answered(&ask(&p, &run, "And now?", Some(1)));
    assert_eq!(
        p.sent("create").len(),
        creates,
        "nothing new on the provider"
    );
    assert_eq!(second["place"], Value::Null, "{second}");
    let note = second["place_note"].as_str().unwrap();
    assert!(
        note.contains("ran on this Mac") && note.contains("snapshot"),
        "{note}"
    );
    // It ran in the conversation's checkout folder on this Mac, from the PR's head.
    assert!(
        second["answer"]
            .as_str()
            .unwrap()
            .ends_with("a.txt 2, new.txt no")
    );
}
