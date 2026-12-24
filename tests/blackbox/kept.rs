//! Sandboxes kept for follow-ups (src/kept.rs) and `whooper sandbox` (src/sandbox_check.rs): a
//! review's sandbox on the provider stays after the review for its follow-ups, the fix agent's
//! checks and asks run there, it goes after [review] sandbox_keep_minutes without one, and
//! `whooper sandbox run` runs a checkout's command in it, or in a check sandbox from the repo's
//! store.
//!
//! The provider is whooper-fake-provider, as in env_reviews.rs: each environment is a folder on
//! this Mac under the test's provider/envs/.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use crate::common::{CLAUDE_SESSION, CLAUDE_SESSION_FIRST};
use crate::env_reviews::{OnProvider, environment, reviewed};
use crate::run_now::outside_hours;
use eevee_os::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";

/// Keeps a review's sandbox minutes after its last follow-up.
fn keep(p: &OnProvider, minutes: f64) {
    p.w.set_config(
        "sandbox_keep_minutes = 0",
        &format!("sandbox_keep_minutes = {minutes}"),
    );
}

/// The records of the kept sandboxes.
fn records(p: &OnProvider) -> Vec<Value> {
    fs::read_dir(p.w.state.join("sandboxes"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| serde_json::from_str(&fs::read_to_string(p).ok()?).ok())
        .collect()
}

/// Ends what the test kept, as marking the review done does: the review sandboxes' keepers delete
/// them; a check sandbox's record goes, which ends its keeper.
fn end_kept(p: &OnProvider) {
    for record in records(p) {
        match record["run_id"].as_str() {
            Some(run_id) => {
                let out = p
                    .whooper(&["sandbox-keeper", "--run", run_id])
                    .output_locked()
                    .unwrap();
                assert!(out.status.success(), "{}", err(&out));
            }
            None => {
                let id = record["id"].as_str().unwrap();
                let _ = fs::remove_file(p.w.state.join(format!("sandboxes/{id}.json")));
            }
        }
    }
    assert!(records(p).is_empty(), "{:?}", records(p));
}

fn keeper_log(p: &OnProvider) -> String {
    fs::read_to_string(p.w.state.join("sandboxes/keeper.log")).unwrap_or_default()
}

fn err(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The environments created, by the job their labels name.
fn creates(p: &OnProvider, job: &str) -> usize {
    p.sent("create")
        .iter()
        .filter(|c| c["labels"]["job"] == job)
        .count()
}

/// The folder of environment id on the fake provider, its root.
fn env_root(p: &OnProvider, id: &str) -> PathBuf {
    p.w.root().join("provider/envs").join(id).join("root")
}

/// A review of PR 12 on the fake provider whose sandbox stays minutes, with claude reviewing and
/// devin answering asks; its run folder.
fn kept_review(minutes: f64) -> (OnProvider, PathBuf) {
    let p = OnProvider::new(Some(environment("true", "true")));
    keep(&p, minutes);
    p.w.fake_claude(r#"cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md";"#);
    let out = p.review();
    let run = reviewed(&out);
    assert!(
        err(&out).contains("the review's sandbox stays for its follow-ups"),
        "{}",
        err(&out)
    );
    (p, run)
}

#[test]
fn a_reviews_sandbox_stays_for_its_follow_ups_and_goes_once_none_came_for_its_time() {
    let (p, run) = kept_review(0.05);
    let kept = records(&p);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let id = kept[0]["id"].as_str().unwrap().to_string();
    assert_eq!(kept[0]["kind"], "review");
    assert_eq!(kept[0]["repo"], REPO);
    assert_eq!(kept[0]["pr"], 12);
    assert_eq!(kept[0]["keep_ms"], 3000);
    // It asked for the review's lifetime and the keep's, and run.json no longer names it, so the
    // review's cleanup and whooper clean leave it to its keeper.
    let sandbox = p
        .sent("create")
        .into_iter()
        .find(|c| c["labels"]["phase"] == "sandbox")
        .unwrap();
    assert!(
        sandbox["definition"]["lifetime_seconds"].as_u64().unwrap() > 3 * 3600,
        "{sandbox}"
    );
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert!(
        !place["environments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == &json!(id)),
        "{place}"
    );
    assert_eq!(p.left().0, vec![id.clone()]);
    // Its keeper deletes it once 3 seconds pass with no follow-up.
    wait_for("the kept sandbox to go", || p.left().0.is_empty());
    wait_for("its record to go", || records(&p).is_empty());
    assert!(
        keeper_log(&p).contains(&format!(
            "deleted the review sandbox {id} of {REPO}#12: no follow-up used it"
        )),
        "{}",
        keeper_log(&p)
    );
}

#[test]
fn whooper_run_starting_deletes_a_kept_sandbox_whose_keeper_a_restart_ended() {
    let (p, _run) = kept_review(0.05);
    let id = records(&p)[0]["id"].as_str().unwrap().to_string();
    // Its keeper is killed, as a restart of the Mac would; past its time, nothing deletes it.
    let lock =
        p.w.state
            .join(format!("sandboxes/{id}.json"))
            .with_extension("keeper");
    wait_for("the keeper to hold its lock", || lock.exists());
    let out = std::process::Command::new("pkill")
        .args(["-KILL", "-f", &format!("sandbox-keeper {id}")])
        .output_locked()
        .unwrap();
    assert!(out.status.success());
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(p.left().0, vec![id.clone()]);
    // The sweep whooper run starts as it starts deletes it.
    let out = p
        .whooper(&["sandbox-keeper", "--sweep", "--list"])
        .output_locked()
        .unwrap();
    assert!(out.status.success(), "{}", err(&out));
    assert!(p.left().0.is_empty());
    assert!(records(&p).is_empty());
}

/// A finding on line 1 of a.txt, which the fix agent fixes.
fn nit() -> Value {
    json!({"id": "1", "path": "a.txt", "line": 1, "side": "RIGHT", "title": "Line 1",
           "draft": "Line 1 is wrong.", "kind": "nit"})
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the check's user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn an_automatic_fix_agents_checks_run_in_the_reviews_kept_sandbox_without_opening_one() {
    let p = OnProvider::new(Some(environment("true", "true")));
    keep(&p, 1.0);
    // The Keychain holds the Forge key, as on a Mac, so the agent's check starts the sandbox itself.
    p.w.fake("security", "exit 0");
    p.w.set_config("[fixes]\nauto = false\n", "[fixes]\nauto = true\n");
    p.w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nfixes_level = \"auto\"\n",
    );
    p.w.fake_claude(r#"cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md";"#);
    let mut result = read_json(&p.w.fakes.join("result.json"));
    result["structured_output"]["findings"] = json!([nit()]);
    fs::write(p.w.fakes.join("result.json"), result.to_string()).unwrap();
    // The fix agent's chat, on eevee's stand-in, changes a.txt without committing it as its session
    // starts and runs the check its brief names: it prints its folder and a.txt, says something on
    // its error output, and exits 3. The review's agent, on the provider, is the review's stand-in.
    let stand_ins = eevee::fake::stand_ins(&p.w.root().join("stand-ins")).unwrap();
    let check_cmd = format!(
        "{} sandbox run --pr 12 --repo sample-org/plain-repo",
        env!("CARGO_BIN_EXE_whooper")
    );
    p.w.fake(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
case "$PWD" in */swarm-*/head)
  echo fixed > a.txt
  {check_cmd} -- sh -c 'cat a.txt; echo to-stderr >&2; exit 3' > "$fakes/check-out" 2> "$fakes/check-err"
  echo $? > "$fakes/check-code"
  exec python3 '{}' "$@" ;;
esac
{CLAUDE_SESSION_FIRST}case "$*" in
  *--json-schema*) cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md"; cat "$fakes/result.json" ;;
esac"#,
            stand_ins.claude_session.display()
        ),
    );
    let out = p.review();
    let run = reviewed(&out);
    let run_id = run.file_name().unwrap().to_string_lossy().into_owned();
    crate::fixes::fixed_in(&p.w, &run_id);
    let check = |name: &str| fs::read_to_string(p.w.fakes.join(name)).unwrap_or_default();
    // The brief names the check this agent ran.
    let brief = &crate::fixes::sent(&crate::fixes::fixer_in(&p.w, &run_id))[0];
    assert!(
        brief.contains(&format!("`{check_cmd} -- <command>`")),
        "{brief}"
    );
    assert_eq!(check("check-code").trim(), "3", "{}", check("check-err"));
    assert_eq!(check("check-out"), "fixed\n");
    assert!(
        check("check-err").contains("to-stderr"),
        "{}",
        check("check-err")
    );
    assert!(
        check("check-err")
            .contains("runs in the sandbox the review of sample-org/plain-repo#12 kept"),
        "{}",
        check("check-err")
    );
    // No environment opened for it: the setup's and the review's sandbox only.
    let phases: Vec<Value> = p
        .sent("create")
        .iter()
        .map(|c| c["labels"]["phase"].clone())
        .collect();
    assert_eq!(phases, [json!("setup"), json!("sandbox")]);
    let kept = records(&p);
    assert_eq!(kept.len(), 1);
    assert!(
        kept[0]["follow_up"].as_str().unwrap().starts_with("check:"),
        "{kept:?}"
    );
    // Marking the review done deletes it at once.
    let id = kept[0]["id"].as_str().unwrap().to_string();
    let out = p
        .whooper(&["done", "sample-org/plain-repo#12"])
        .output_locked()
        .unwrap();
    assert!(out.status.success(), "{}", err(&out));
    wait_for("the done review's sandbox to go", || {
        !p.left().0.contains(&id)
    });
    wait_for("its record to go", || records(&p).is_empty());
    end_kept(&p);
}

#[test]
fn an_ask_runs_in_the_reviews_kept_sandbox_with_what_the_follow_up_before_left_gone() {
    let p = OnProvider::new(Some(environment("true", "true")));
    keep(&p, 1.0);
    // The agent notes where it runs, a.txt there, and whether leftover.txt is.
    let seen = p.w.fakes.join("seen");
    p.w.fake_claude(&format!(
        r#"cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md" 2>/dev/null; echo "$(pwd -P) $(cat a.txt) $([ -e leftover.txt ] && echo leftover)" >> '{}';"#,
        seen.display()
    ));
    // Claude's session answers each message with text, as an ask needs.
    fs::write(
        p.w.fakes.join("claude-session.pl"),
        CLAUDE_SESSION.replace(
            "  $result->{result} = 'Done.';",
            "  out({type => 'assistant', parent_tool_use_id => undef, session_id => $sid, message => {role => 'assistant', content => [{type => 'text', text => 'Answered.'}]}});\n  $result->{result} = 'Done.';",
        ),
    )
    .unwrap();
    let run = reviewed(&p.review());
    let id = records(&p)[0]["id"].as_str().unwrap().to_string();
    // What a follow-up before the ask left in the checkout.
    let head = env_root(&p, &id).join("workspace/head");
    fs::write(head.join("leftover.txt"), "x\n").unwrap();
    fs::write(head.join("a.txt"), "junk\n").unwrap();
    let run_id = run.file_name().unwrap().to_str().unwrap().to_string();
    // The conversation is a chat, which whooper run's host answers (src/ask_chat.rs).
    crate::run_now::outside_hours(&p.w);
    let log = p.w.root().join("run.log");
    let host = Started::spawn(
        p.whooper(&["run"])
            .stdout(fs::File::create(&log).unwrap())
            .stderr(fs::File::options().append(true).open(&log).unwrap()),
    );
    let out = p
        .whooper(&["ask", &run_id, "Hello.", "--wait", "--json"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        err(&out),
        fs::read_to_string(&log).unwrap_or_default()
    );
    let told: Value = serde_json::from_slice(&out.stdout).unwrap();
    let items = told["state"]["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["kind"] == "assistant" && i["text"] == "Answered."),
        "{told}"
    );
    // No environment of the ask's own: it ran in the review's sandbox, in the checkout as the
    // review left it.
    assert_eq!(creates(&p, "ask"), 0, "{:?}", p.sent("create"));
    let lines = fs::read_to_string(&seen).unwrap();
    let last = lines.lines().last().unwrap();
    assert!(
        last.starts_with(&head.canonicalize().unwrap().display().to_string()),
        "{lines}"
    );
    assert!(last.ends_with(" 2 ") || last.ends_with(" 2"), "{lines}");
    assert!(!head.join("leftover.txt").exists());
    let kept = records(&p);
    assert_eq!(kept[0]["follow_up"], format!("ask:{run_id}:1"));
    // whooper run's stop closes the chat's session, which gives the sandbox back.
    drop(host);
    end_kept(&p);
}

/// PR 12 of a repo with a dependency store, built, whose files ignore target/; and a checkout of
/// its default branch at the folder named.
fn with_store(checkouts: &[&str]) -> OnProvider {
    let base = [
        ("a.txt", "1\n"),
        ("app/deps.lock", "v1\n"),
        (".gitignore", "target/\n"),
    ];
    let p = OnProvider::of(
        &base,
        &[("a.txt", "2\n")],
        Some(crate::stores::with_store(&[])),
    );
    keep(&p, 1.0);
    crate::stores::build(&p);
    for name in checkouts {
        let at = p.w.root().join(name);
        p.w.git(
            &p.w.root(),
            &[
                "clone",
                "--quiet",
                p.w.root().join("origin").to_str().unwrap(),
                at.to_str().unwrap(),
            ],
        );
    }
    p
}

/// whooper sandbox's action with args, from the checkout folder named.
fn sandbox(p: &OnProvider, from: &str, action: &str, args: &[&str]) -> std::process::Command {
    let mut all = vec!["sandbox", action, "--repo", REPO];
    all.extend(args);
    let mut command = p.whooper(&all);
    command.current_dir(p.w.root().join(from));
    command
}

/// The command a check runs: prints a.txt, the store's installed file, whether target/cache, which
/// git ignores, is there from a check before, makes it, says something on its error output, and
/// exits 5.
const PROBE: &str = "cat a.txt; cat app/deps/one.txt; [ -f target/cache ] && echo cached; mkdir -p target && echo x > target/cache; echo to-stderr >&2; exit 5";

#[test]
fn sandbox_run_runs_a_checkouts_changes_in_a_sandbox_from_the_store_and_keeps_it_until_deleted() {
    let p = with_store(&["work"]);
    let work = p.w.root().join("work");
    // Changes not committed, and a new file, go with the check.
    fs::write(work.join("a.txt"), "local\n").unwrap();
    fs::write(work.join("new.txt"), "new\n").unwrap();
    // A node_modules linked to another checkout's doesn't, as the store puts its own in place.
    std::os::unix::fs::symlink(p.w.root(), work.join("node_modules")).unwrap();
    let out = sandbox(
        &p,
        "work",
        "run",
        &[
            "--",
            "sh",
            "-c",
            &format!("[ -e node_modules ] && echo linked >&2; {PROBE}; cat new.txt"),
        ],
    )
    .output_locked()
    .unwrap();
    assert_eq!(out.status.code(), Some(5), "{}", err(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "local\npacked\n",
        "{}",
        err(&out)
    );
    assert!(err(&out).contains("to-stderr"), "{}", err(&out));
    assert!(!err(&out).contains("linked"), "{}", err(&out));
    assert!(
        err(&out).contains("opening a check sandbox from sample-org/plain-repo's store"),
        "{}",
        err(&out)
    );
    let created: Vec<Value> = p
        .sent("create")
        .into_iter()
        .filter(|c| c["labels"]["job"] == "check")
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(
        created[0]["definition"]["resources"],
        json!({"cpu": "8", "memory": "16Gi"})
    );
    assert_eq!(
        created[0]["from_snapshot"],
        crate::stores::stores(&p)[0]["snapshot"]
    );
    // The second runs in the same sandbox, where what git ignores, a build cache, stayed.
    fs::write(work.join("a.txt"), "again\n").unwrap();
    let out = sandbox(&p, "work", "run", &["sh", "-c", PROBE])
        .output_locked()
        .unwrap();
    assert_eq!(out.status.code(), Some(5), "{}", err(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "again\npacked\ncached\n"
    );
    assert!(
        err(&out).contains("runs in this checkout's check sandbox"),
        "{}",
        err(&out)
    );
    assert_eq!(creates(&p, "check"), 1);
    let first = records(&p)[0]["id"].as_str().unwrap().to_string();
    // --fresh opens another in its place.
    let out = sandbox(&p, "work", "run", &["--fresh", "--", "sh", "-c", PROBE])
        .output_locked()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "again\npacked\n",
        "{}",
        err(&out)
    );
    assert_eq!(creates(&p, "check"), 2);
    assert!(!p.left().0.contains(&first));
    assert_eq!(records(&p).len(), 1);
    // delete deletes it.
    let out = sandbox(&p, "work", "delete", &[]).output_locked().unwrap();
    assert!(out.status.success(), "{}", err(&out));
    assert!(
        err(&out).contains("deleted this checkout's check sandbox"),
        "{}",
        err(&out)
    );
    assert!(p.left().0.is_empty(), "{:?}", p.left());
    assert!(records(&p).is_empty());
}

#[test]
fn check_sandboxes_share_provider_parallel_with_reviews_and_one_waits_for_a_slot() {
    let p = with_store(&["one", "two"]);
    p.w.set_config("sessions = 1\n", "sessions = 1\nprovider_parallel = 1\n");
    let out = sandbox(&p, "one", "run", &["true"])
        .output_locked()
        .unwrap();
    assert!(out.status.success(), "{}", err(&out));
    // The second checkout's check waits while the first's sandbox holds the one slot.
    let log = p.w.root().join("two.log");
    let file = fs::File::create(&log).unwrap();
    let mut waiting = sandbox(&p, "two", "run", &["true"])
        .stdout(Stdio::null())
        .stderr(file)
        .spawn_locked()
        .unwrap();
    wait_for("the second check to wait", || {
        fs::read_to_string(&log).unwrap_or_default().contains(
            "waiting for a slot on the provider: 0 reviews and 1 check sandbox use [review] provider_parallel = 1",
        )
    });
    std::thread::sleep(Duration::from_secs(1));
    assert!(waiting.try_wait().unwrap().is_none());
    assert_eq!(creates(&p, "check"), 1);
    // Once the first is done, it opens its own.
    assert!(
        sandbox(&p, "one", "delete", &[])
            .output_locked()
            .unwrap()
            .status
            .success()
    );
    let started = Instant::now();
    while waiting.try_wait().unwrap().is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "{}",
            fs::read_to_string(&log).unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        waiting.wait().unwrap().success(),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(creates(&p, "check"), 2);
    // A check sandbox whose record is lost, as a crash as it opened could leave, goes with the
    // sweep whooper run starts as it starts.
    end_kept(&p);
    assert_eq!(p.left().0.len(), 1);
    let out = p
        .whooper(&["sandbox-keeper", "--sweep", "--list"])
        .output_locked()
        .unwrap();
    assert!(out.status.success(), "{}", err(&out));
    assert!(p.left().0.is_empty(), "{:?}", p.left());
}

/// An invented Forge key, which only whooper run's environment holds.
const FORGE_KEY: &str = "forge-key-for-tests-0000";

/// whooper run with key, or none, as its WANDB_API_KEY, outside the [schedule] hours so it starts no
/// round, once it serves whooper sandbox for agents.
fn run_with_key(w: &Whooper, command: std::process::Command, key: Option<&str>) -> Started {
    outside_hours(w);
    let mut command = command;
    match key {
        Some(key) => command.env("WANDB_API_KEY", key),
        None => command.env_remove("WANDB_API_KEY"),
    };
    let log = fs::File::create(w.root().join("run.log")).unwrap();
    let run = Started::spawn(command.stdout(log.try_clone().unwrap()).stderr(log));
    wait_for("whooper run to serve whooper sandbox", || {
        w.state.join("sandbox-host.json").exists()
    });
    run
}

/// command as an agent with no Forge key runs it.
fn as_agent(command: &mut std::process::Command) -> &mut std::process::Command {
    command
        .env("EEVEE_CHAT_AGENT", "chat-1")
        .env_remove("WANDB_API_KEY")
}

#[test]
fn an_agents_sandbox_run_without_a_key_runs_through_whooper_run_whose_key_never_reaches_it() {
    let p = with_store(&["work"]);
    // The provider notes the key it got and drops it, as CoreWeave's sandboxes don't get it.
    let keys = p.w.root().join("provider-keys");
    let provider = p.w.root().join("keyed-provider");
    fs::write(
        &provider,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"${{WANDB_API_KEY:-none}}\" >> '{}'\nunset WANDB_API_KEY\nexec '{}' \"$@\"\n",
            keys.display(),
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();
    fs::set_permissions(&provider, PermissionsExt::from_mode(0o755)).unwrap();
    let eevee = p.w.root().join("eevee.toml");
    let config = fs::read_to_string(&eevee).unwrap().replace(
        env!("CARGO_BIN_EXE_whooper-fake-provider"),
        provider.to_str().unwrap(),
    );
    fs::write(&eevee, config).unwrap();
    let run = run_with_key(&p.w, p.whooper(&["run"]), Some(FORGE_KEY));
    fs::write(p.w.root().join("work/a.txt"), "local\n").unwrap();
    let out = as_agent(&mut sandbox(
        &p,
        "work",
        "run",
        &[
            "--",
            "sh",
            "-c",
            "echo ${WANDB_API_KEY:-no-key}; cat a.txt; echo to-stderr >&2; exit 5",
        ],
    ))
    .output_locked()
    .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), err(&out));
    assert_eq!(out.status.code(), Some(5), "{stderr}");
    assert_eq!(stdout, "no-key\nlocal\n", "{stderr}");
    assert!(stderr.contains("to-stderr"), "{stderr}");
    assert!(
        stderr.contains("opening a check sandbox from sample-org/plain-repo's store"),
        "{stderr}"
    );
    // Only the provider whooper run started got the key; nothing the agent sees holds it.
    let noted = fs::read_to_string(&keys).unwrap();
    assert!(
        !noted.is_empty() && noted.lines().all(|k| k == FORGE_KEY),
        "{noted}"
    );
    let log = fs::read_to_string(p.w.root().join("run.log")).unwrap();
    for text in [&*stdout, &stderr, &log] {
        assert!(!text.contains(FORGE_KEY), "{text}");
    }
    drop(run);
    let out = sandbox(&p, "work", "delete", &[]).output_locked().unwrap();
    assert!(out.status.success(), "{}", err(&out));
    assert!(p.left().0.is_empty(), "{:?}", p.left());
}

#[test]
fn an_agents_sandbox_run_without_a_key_says_what_to_do_when_whooper_run_has_none_or_isnt_running() {
    let w = Whooper::new();
    let check = || {
        let out = as_agent(&mut w.command(&["sandbox", "run", "--", "true"]))
            .output_locked()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", err(&out));
        err(&out)
    };
    let run = run_with_key(&w, w.command(&["run"]), None);
    let said = check();
    assert!(
        said.contains("Allow Whooper your Forge key in Prompting Time → Settings → Access"),
        "{said}"
    );
    drop(run);
    let said = check();
    assert!(said.contains("whooper run isn't running"), "{said}");
}
