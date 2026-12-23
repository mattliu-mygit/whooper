//! Black-box tests of Ask conversations on eevee-chat (src/ask_chat.rs): whooper run's host keeps
//! each conversation about a review that ran on this Mac on an eevee session, with eevee's own
//! stand-ins as the CLIs, copied from rust-eevee's `crates/eevee/tests/fixtures` at the rev Whooper
//! pins into tests/fixtures/eevee (`claude-session` as `claude`, `acp-agent` as `devin`), each logging
//! what it saw to agent-log.jsonl in its working folder, the conversation's checkout. A question runs
//! as a chat whose follow-ups resume its session in the same checkout, at the level an ask always
//! ran at, with no GitHub login and Whooper's GitHub reads as tools; a stop holds the queue; what the
//! mode asks about waits for the confirmed answer-approval; and the old asks of a review convert
//! once into chats, swarm agents' staying as they were.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

/// tests/fixtures/eevee.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/eevee")
}

/// The fields drop in order: whooper run stops before the Whooper checks that nothing it started
/// is left.
struct Chat {
    _host: Started,
    w: Whooper,
    log: PathBuf,
}

impl Chat {
    /// A finished Claude review of sample-org/plain-repo#12 that a conversation can check out, and
    /// whooper run, outside the schedule's hours, so it runs no round.
    fn new() -> Chat {
        let w = Whooper::new();
        let (_, base) = w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "one\ntwo\n")]);
        let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("run.json"),
            json!({"repo": "sample-org/plain-repo", "pr": 12, "head_sha": head,
                   "merge_base": base, "run_id": RUN_ID, "agent": "claude"})
            .to_string(),
        )
        .unwrap();
        fs::write(
            run.join("findings.json"),
            json!({"status": "reviewed", "skip_reason": "",
                   "approval": {"verdict": "look_first", "reason": "Finding 1 needs the author."},
                   "findings": [{"id": "1", "path": "a.txt", "line": 2, "side": "RIGHT",
                                 "title": "A second line", "draft": "**nit:** Why two?", "kind": "nit"}]})
            .to_string(),
        )
        .unwrap();
        for name in ["log.md", "github.json", "diff.patch", "transcript.jsonl"] {
            fs::write(run.join(name), format!("the review's {name}")).unwrap();
        }
        stand_in(&w, "claude", "claude-session");
        stand_in(&w, "devin", "acp-agent");
        crate::run_now::outside_hours(&w);
        let log = w.root().join("run.log");
        let host = w.start(&["run"], &log);
        wait_for("whooper run to wait for the next round", || {
            fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("outside the [schedule] hours")
        });
        Chat {
            _host: host,
            w,
            log,
        }
    }

    fn ask(&self, args: &[&str]) -> Output {
        let mut all = vec!["ask", RUN_ID];
        all.extend(args);
        self.w.run(&all)
    }

    /// Runs ask args, which must succeed, and returns what it printed.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.ask(args);
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stderr),
            fs::read_to_string(&self.log).unwrap_or_default()
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Starts a conversation with question and returns its chat's id.
    fn start(&self, question: &[&str]) -> String {
        let mut args = question.to_vec();
        args.push("--json");
        let out: Value = serde_json::from_str(&self.ok(&args)).unwrap();
        out["chat"].as_str().unwrap().to_string()
    }

    /// The review's chats as whooper show --asks lists them.
    fn chats(&self) -> Vec<Value> {
        let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
        shown["chats"].as_array().cloned().unwrap_or_default()
    }

    fn chat(&self, id: &str) -> Value {
        self.chats()
            .into_iter()
            .find(|c| c["id"] == id)
            .unwrap_or_else(|| panic!("no chat {id}"))
    }

    /// Waits until the chat's status is status.
    fn until(&self, id: &str, status: &str) -> Value {
        let mut last = Value::Null;
        wait_for(&format!("chat {id} to be {status}"), || {
            last = self.chat(id);
            last["chat"]["status"] == status
        });
        last
    }

    /// The kinds of the chat's items, in order.
    fn kinds(&self, id: &str) -> Vec<String> {
        self.chat(id)["chat"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["kind"].as_str().unwrap().to_string())
            .collect()
    }

    /// Makes the review's agent agent, which its new conversations run on.
    fn on(&self, agent: &str) {
        let run = self.w.state.join("runs").join(RUN_ID);
        let mut ran = read_json(&run.join("run.json"));
        ran["agent"] = json!(agent);
        fs::write(run.join("run.json"), ran.to_string()).unwrap();
    }

    /// Sets [ask] timeout_minutes, which whooper run reads as each session opens.
    fn ask_limit(&self, minutes: &str) {
        fs::write(
            &self.w.config,
            fs::read_to_string(&self.w.config).unwrap()
                + &format!("\n[ask]\ntimeout_minutes = {minutes}\n"),
        )
        .unwrap();
    }

    /// The error the chat's last turn ended with.
    fn ended_error(&self, id: &str) -> Value {
        self.chat(id)["chat"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .rfind(|i| i["kind"] == "ended")
            .unwrap()["error"]
            .clone()
    }

    /// The conversation's checkout folder, ask-0 of the repo's.
    fn folder(&self) -> PathBuf {
        self.w
            .root()
            .join("cache/whooper/checkouts/sample-org-plain-repo/ask-0")
    }

    /// What the stand-in logged in the conversation's checkout, one entry a line.
    fn agent_log(&self) -> Vec<Value> {
        fs::read_to_string(self.folder().join("head/agent-log.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The arguments of each start of the agent, in order.
    fn starts(&self) -> Vec<Vec<String>> {
        self.agent_log()
            .iter()
            .filter(|e| e["event"] == "started")
            .map(|e| {
                e["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_string())
                    .collect()
            })
            .collect()
    }
}

/// name, which runs eevee's stand-in fixture with python3.
fn stand_in(w: &Whooper, name: &str, fixture: &str) {
    w.fake(
        name,
        &format!(
            "exec python3 '{}' \"$@\"",
            fixtures().join(fixture).display()
        ),
    );
}

/// The value after flag in args, given as `flag value` or `flag=value`.
fn after(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    args.iter().enumerate().find_map(|(i, a)| {
        if a == flag {
            args.get(i + 1).cloned()
        } else {
            a.strip_prefix(&prefix).map(str::to_string)
        }
    })
}

#[test]
fn a_question_runs_as_a_chat_whose_follow_ups_resume_its_session_in_its_checkout() {
    let c = Chat::new();
    let answer = c.ok(&["hi there", "--finding", "1", "--wait"]);
    assert_eq!(answer, "Hello.\n");
    let chats = c.chats();
    assert_eq!(chats.len(), 1, "{chats:?}");
    let id = chats[0]["id"].as_str().unwrap().to_string();
    assert_eq!(chats[0]["agent"], "claude");
    assert_eq!(chats[0]["finding"], "1");
    assert_eq!(
        chats[0]["context"],
        "Whooper review: sample-org/plain-repo#12"
    );
    assert_eq!(c.kinds(&id), ["user", "assistant", "ended"]);

    // Claude runs as an ask always did: auto mode, the user's settings, partial messages, and the
    // review's instructions as its appended system prompt, which keeps Claude Code's own; it works
    // in the conversation's checkout of the PR's head.
    let first = &c.starts()[0];
    assert_eq!(after(first, "--permission-mode").as_deref(), Some("auto"));
    assert!(after(first, "--system-prompt").is_none(), "{first:?}");
    let instructions = after(first, "--append-system-prompt").unwrap();
    for part in [
        "## The review's record",
        "## The finding",
        "A second line",
        "## Your workspace",
        "## This conversation",
    ] {
        assert!(instructions.contains(part), "no {part} in {instructions}");
    }
    assert!(!instructions.contains("## The question"), "{instructions}");
    let started = &c.agent_log()[0];
    assert_eq!(
        started["cwd"],
        json!(fs::canonicalize(c.folder()).unwrap().join("head"))
    );
    assert_eq!(
        read_json(&c.folder().join("ask.json"))["conversation"],
        json!(format!("{RUN_ID}/chat-{id}"))
    );

    // A follow-up resumes the session, in the same checkout.
    let session = after(first, "--session-id").expect("a new session's id");
    let again = c.ok(&["--chat", &id, "and then?", "--wait"]);
    assert_eq!(again, "Hello.\n");
    let second = c.starts().last().unwrap().clone();
    assert_eq!(after(&second, "--resume"), Some(session));
    assert_eq!(
        c.kinds(&id),
        ["user", "assistant", "ended", "user", "assistant", "ended"]
    );
    // A chat of another review is refused.
    let out = c.w.run(&["ask", "20310727T010246Z-13", "--chat", &id, "x"]);
    assert!(!out.status.success());
}

#[test]
fn a_chats_agent_holds_no_github_login_and_reads_github_through_whoopers_tools() {
    let c = Chat::new();
    c.w.fake(
        "gh",
        r#"printf '%s\n' "$*" >> "${0%/*}/gh-calls"
case "$*" in *"pr view --repo=sample-org/plain-repo -- 12"*) echo "PR 12 adds a second line" ;; *) exit 1 ;; esac"#,
    );
    let tool =
        r#"mcp whooper github_read {"args": ["pr", "view", "12", "-R", "sample-org/plain-repo"]}"#;
    let answer = c.ok(&[tool, "--wait"]);
    assert_eq!(
        answer.trim_end(),
        "The tool said: PR 12 adds a second line",
        "{}{:?}",
        fs::read_to_string(c.w.fakes.join("gh-calls")).unwrap_or_default(),
        fs::read_dir(c.w.state.join("chats"))
            .unwrap()
            .flatten()
            .map(|e| fs::read_to_string(e.path().join("github-reads.jsonl")).unwrap_or_default())
            .collect::<Vec<_>>()
    );
    let first = &c.starts()[0];
    // Whooper's tools run without asking, and the server is whooper mcp.
    assert!(
        after(first, "--allowedTools").is_some_and(|a| a.contains("mcp__whooper")),
        "{first:?}"
    );
    let config = after(first, "--mcp-config").unwrap();
    assert!(config.contains("\"mcp\""), "{config}");
    // No GitHub login reaches the agent; its reads go to its broker.
    let env = &c.agent_log()[0]["env"];
    // gh's config is Whooper's own, which holds no login (src/agent/github.rs).
    assert_eq!(
        env["GH_CONFIG_DIR"],
        json!(c.w.state.join("agent-github/gh"))
    );
    assert!(env.get("GH_TOKEN").is_none_or(|t| t == ""), "{env}");
    assert!(
        env["WHOOPER_GITHUB_READER"]
            .as_str()
            .is_some_and(|r| r.contains('@')),
        "{env}"
    );
    // And its file tools may not write Whooper's chats, where answers wait.
    let denied = after(first, "--disallowedTools").unwrap_or_default();
    assert!(denied.contains("/chats/**)"), "{denied}");
}

#[test]
fn stop_ends_the_turn_holds_the_queue_and_resume_runs_it() {
    let c = Chat::new();
    let id = c.start(&["slow"]);
    c.until(&id, "running");
    c.ok(&["--chat", &id, "next one"]);
    let chat = c.chat(&id);
    assert_eq!(chat["chat"]["queue"][0]["text"], "next one");
    c.ok(&["--chat", &id, "--stop"]);
    let chat = c.until(&id, "idle");
    assert_eq!(chat["chat"]["queue_held"], true);
    let ended = chat["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|i| i["kind"] == "ended")
        .cloned()
        .unwrap();
    assert_eq!(ended["reason"], "interrupted");
    // Edit, then resume: the queued message runs.
    let queued = chat["chat"]["queue"][0]["id"].as_str().unwrap().to_string();
    c.ok(&["--chat", &id, "--queue-edit", &queued, "edited one"]);
    c.ok(&["--chat", &id, "--queue-resume"]);
    wait_for("the queued message to run", || {
        let chat = c.chat(&id);
        chat["chat"]["status"] == "idle"
            && chat["chat"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["kind"] == "user" && i["text"] == "edited one")
    });
}

#[test]
fn what_the_mode_asks_about_waits_for_the_confirmed_answer() {
    let c = Chat::new();
    let id = c.start(&["approve"]);
    let chat = c.until(&id, "needs_you");
    let approval = chat["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "approval")
        .cloned()
        .unwrap();
    let request = approval["id"].as_str().unwrap();
    let allow = approval["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["kind"] == "allow_once")
        .unwrap()["option_id"]
        .as_str()
        .unwrap()
        .to_string();
    let answer = |extra: &[&str]| {
        let mut args = vec!["approval", RUN_ID, request, &allow, "--chat", &id];
        args.extend(extra);
        c.w.run(&args)
    };
    // --print shows the review and the request, answering nothing.
    let printed = answer(&["--print"]);
    assert!(printed.status.success());
    let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
    let fingerprint = printed
        .lines()
        .find_map(|l| l.strip_prefix("fingerprint: "))
        .unwrap()
        .to_string();
    let file =
        c.w.state
            .join(format!("approvals/{RUN_ID}/chat-{request}.request.json"));
    let shown = fs::read_to_string(&file).unwrap();
    assert!(
        shown.contains("Whooper review: sample-org/plain-repo#12"),
        "{shown}"
    );
    assert_eq!(c.chat(&id)["chat"]["status"], "needs_you");
    // An answer needs the fingerprint, and a wrong one answers nothing.
    assert!(!answer(&[]).status.success());
    assert!(!answer(&["--expect", &"0".repeat(64)]).status.success());
    assert!(answer(&["--expect", &fingerprint]).status.success());
    let chat = c.until(&id, "idle");
    let approval = chat["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "approval")
        .cloned()
        .unwrap();
    assert_eq!(approval["status"], "answered");
}

#[test]
fn the_confirmed_actions_refuse_a_chats_agent() {
    let c = Chat::new();
    let id = c.start(&["approve"]);
    let chat = c.until(&id, "needs_you");
    // The agent's CLI, and so each command it runs, has the chat's id in EEVEE_CHAT_AGENT.
    let started = c.agent_log().into_iter().find(|e| e["event"] == "started");
    assert_eq!(started.unwrap()["env"]["EEVEE_CHAT_AGENT"], id.as_str());
    let approval = chat["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "approval")
        .cloned()
        .unwrap();
    let request = approval["id"].as_str().unwrap();
    let allow = approval["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["kind"] == "allow_once")
        .unwrap()["option_id"]
        .as_str()
        .unwrap()
        .to_string();
    let as_agent = |args: &[&str]| {
        c.w.command(args)
            .env("EEVEE_CHAT_AGENT", &id)
            .output_locked()
            .unwrap()
    };
    let answer = ["approval", RUN_ID, request, &allow, "--chat", &id];
    // --print only shows the request, so the agent may run it.
    let printed = as_agent(&[&answer[..], &["--print"]].concat());
    assert!(printed.status.success());
    let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
    let fingerprint = printed
        .lines()
        .find_map(|l| l.strip_prefix("fingerprint: "))
        .unwrap()
        .to_string();
    // Every action Prompting Time confirms refuses a run that would act, with --expect or without.
    let expect = ["--expect", &fingerprint];
    for args in [
        &[&answer[..], &expect[..]].concat()[..],
        &["approval", RUN_ID, "a1", "allow", "--expect", &fingerprint],
        &["submit", RUN_ID],
        &["submit", RUN_ID, "--expect", &fingerprint],
        &["review-message", "edit", RUN_ID, "new text"],
        &["review-message", "comment", RUN_ID, "a comment"],
        &["review-decision", "approve", RUN_ID],
        &["review-decision", "withdraw", RUN_ID, "--message", "why"],
    ] {
        let out = as_agent(args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {said}");
        assert!(
            said.contains(&format!(
                "refused: an agent Whooper started ran this (EEVEE_CHAT_AGENT={id})"
            )),
            "{args:?}: {said}"
        );
    }
    assert_eq!(c.chat(&id)["chat"]["status"], "needs_you");
    // The user's own run, from Prompting Time's confirmation, answers it.
    c.w.ok(&[&answer[..], &expect[..]].concat());
    c.until(&id, "idle");
}

#[test]
fn a_reviews_old_asks_convert_once_into_chats_and_a_swarms_stay() {
    let w = Whooper::new();
    let run = w.state.join("runs").join(RUN_ID);
    let asks = run.join("asks");
    fs::create_dir_all(&asks).unwrap();
    fs::write(
        run.join("run.json"),
        json!({"repo": "sample-org/plain-repo", "pr": 12, "run_id": RUN_ID, "agent": "claude"})
            .to_string(),
    )
    .unwrap();
    let write = |n: u64, record: Value| {
        fs::write(asks.join(format!("{n}.json")), record.to_string()).unwrap();
        fs::write(asks.join(format!("{n}.prompt.md")), "the prompt").unwrap();
    };
    write(
        1,
        json!({"id": 1, "thread": 1, "question": "Why?", "answer": "Because.", "status": "answered",
               "agent": "claude", "quote": "two", "from": "a.txt:2",
               "started_at": "2031-07-27T01:10:00Z"}),
    );
    write(
        2,
        json!({"id": 2, "thread": 1, "question": "And?", "status": "failed", "error": "no answer",
               "agent": "claude", "started_at": "2031-07-27T01:11:00Z"}),
    );
    write(
        3,
        json!({"id": 3, "thread": 3, "question": "Break it.", "answer": "Broke.", "status": "answered",
               "agent": "claude", "swarm": {"angle": "tests"}}),
    );
    fs::write(
        asks.join("queue.json"),
        json!({"1": ["Later?"]}).to_string(),
    )
    .unwrap();
    crate::run_now::outside_hours(&w);
    let log = w.root().join("run.log");
    let _host = w.start(&["run"], &log);
    let shown = || -> Value { serde_json::from_str(&w.ok(&["show", RUN_ID, "--asks"])).unwrap() };
    wait_for("the old asks to convert", || {
        shown()["chats"].as_array().is_some_and(|c| !c.is_empty())
    });
    let shown = shown();
    let chat = &shown["chats"][0];
    assert_eq!(
        (chat["quote"].clone(), chat["from"].clone()),
        (json!("two"), json!("a.txt:2"))
    );
    let items = chat["chat"]["items"].as_array().unwrap();
    let said: Vec<(String, String)> = items
        .iter()
        .map(|i| {
            let kind = i["kind"].as_str().unwrap().to_string();
            let text = i["text"]
                .as_str()
                .or(i["reason"].as_str())
                .unwrap_or("")
                .to_string();
            (kind, text)
        })
        .collect();
    assert_eq!(
        said[..6],
        [
            ("user".to_string(), "Why?".to_string()),
            ("assistant".into(), "Because.".into()),
            ("ended".into(), "completed".into()),
            ("user".into(), "And?".into()),
            ("ended".into(), "failed".into()),
            ("note".into(), said[5].1.clone()),
        ]
    );
    assert!(said[5].1.contains("Later?"), "{}", said[5].1);
    // The swarm's conversation stays as it was; the converted asks' files leave asks/, and a copy of
    // the whole folder stays beside it.
    let asks_left: Vec<i64> = shown["asks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(asks_left, [3]);
    assert!(!asks.join("1.json").exists() && !asks.join("2.json").exists());
    let backup = fs::read_dir(&run)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("asks.bak-"))
        .unwrap()
        .path();
    assert!(backup.join("1.json").is_file() && backup.join("3.json").is_file());
    assert_eq!(shown["ask_queue"], json!({}));

    // The converted asks' numbers stay taken: a swarm agent started now is ask 4, after the swarm's
    // ask 3, not ask 1 again, which a draft comment added from the old ask 1 still names; and the
    // prompts that keep them taken show as no ask.
    w.fake(
        "claude",
        r#"printf '{"type": "result", "subtype": "success", "result": "Nothing broke."}\n'"#,
    );
    let out = w.run(&["ask", RUN_ID, "--swarm", "inputs", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let swarm: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(swarm["id"], 4, "{swarm}");
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    let ids: Vec<&Value> = shown["asks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["id"])
        .collect();
    assert_eq!(ids, [&json!(3), &json!(4)]);
    assert_eq!(shown["chats"].as_array().unwrap().len(), 1);
}

#[test]
fn a_devin_conversation_runs_in_smart_mode_on_its_ask_model() {
    let c = Chat::new();
    c.on("devin");
    let answer = c.ok(&["hello", "--wait"]);
    assert!(!answer.trim().is_empty(), "{answer}");
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    assert_eq!(c.chat(&id)["agent"], "devin");
    let log = c.agent_log();
    // Smart mode, as an ask on Devin always ran, never bypass; on ask_model, which defaults to
    // review_model; in the conversation's checkout.
    let modes: Vec<&Value> = log
        .iter()
        .filter(|e| e["event"] == "mode")
        .map(|e| &e["params"]["modeId"])
        .collect();
    assert_eq!(modes, [&json!("smart")], "{log:?}");
    assert!(
        log[0]["argv"]
            .as_array()
            .unwrap()
            .contains(&json!("--model=devin-review-model")),
        "{}",
        log[0]["argv"]
    );
    let new = log.iter().find(|e| e["event"] == "new").unwrap();
    assert_eq!(
        new["params"]["cwd"],
        json!(fs::canonicalize(c.folder()).unwrap().join("head"))
    );
    assert_eq!(new["params"]["mcpServers"][0]["name"], "whooper");
    // The review's instructions came with the first message.
    let prompted = log
        .iter()
        .find(|e| e["event"] == "prompt")
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(prompted.contains("The review's record"), "{log:?}");
    // Once the turn ends with nothing waiting, the chat gives up its session, whose process ends,
    // and its folder, whose IDLE time starts; a follow-up loads the session in a new process.
    let pid = log[0]["pid"].as_i64().unwrap() as i32;
    assert!(ends_within(pid, 30), "Devin's process {pid} still runs");
    wait_for("whooper run to let the folder go", || {
        let folder = fs::File::open(c.folder()).unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&folder);
        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
    });
    c.ok(&["--chat", &id, "and then?", "--wait"]);
    let log = c.agent_log();
    let started = log.iter().filter(|e| e["event"] == "started").count();
    assert_eq!(started, 2, "{log:?}");
    assert!(log.iter().any(|e| e["event"] == "load"), "{log:?}");
}

#[test]
fn a_codex_conversation_runs_in_the_workspace_write_sandbox_whose_requests_wait_on_the_user() {
    let c = Chat::new();
    c.w.set_config("[jobs]\n", "[jobs]\nask = \"codex\"\n");
    c.w.set_config(
        "[review]\n",
        "[agents.codex]\nreview_model = \"codex-review-model\"\nask_model = \"codex-ask-model\"\n\n[review]\n",
    );
    stand_in(&c.w, "codex", "codex-app-server");
    // The stand-in asks to run a command, as the review's instructions say "approve"; the sandbox
    // doesn't run it on its own, so it waits on the user, as the chat says.
    let id = c.start(&["hello"]);
    c.until(&id, "needs_you");
    let log = c.agent_log();
    let argv: Vec<String> = log[0]["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert!(
        argv.iter()
            .any(|a| a.contains("sandbox_workspace_write.writable_roots")),
        "{argv:?}"
    );
    assert!(
        argv.contains(&"model=\"codex-ask-model\"".to_string()),
        "{argv:?}"
    );
    for full in ["danger-full-access", "dangerously", "never"] {
        assert!(!argv.iter().any(|a| a.contains(full)), "{full} in {argv:?}");
    }
    c.ok(&["--chat", &id, "--stop"]);
    c.until(&id, "idle");
}

#[test]
fn a_turn_past_the_asks_time_limit_ends_and_says_so() {
    let c = Chat::new();
    // [ask] timeout_minutes bounds each turn, as it bounded each ask.
    c.ask_limit("0.02");
    let id = c.start(&["slow"]);
    c.until(&id, "idle");
    let error = c.ended_error(&id);
    assert!(
        error.as_str().is_some_and(|e| e.contains("timed out")),
        "{error}"
    );
    // A follow-up still runs.
    assert_eq!(c.ok(&["--chat", &id, "hi", "--wait"]), "Hello.\n");
}

/// A chat has no stall watchdog, as an ask had (src/watch.rs): a Devin turn on a dead connection,
/// which Devin itself waits on for minutes, goes silent, and [ask] timeout_minutes ends it with an
/// error the chat shows, after which the user's next message resumes the session.
#[test]
fn a_devin_turn_that_goes_silent_ends_at_the_asks_time_limit_and_a_follow_up_resumes_its_session() {
    let c = Chat::new();
    c.on("devin");
    c.ask_limit("0.02");
    let id = c.start(&["slow"]);
    c.until(&id, "idle");
    let error = c.ended_error(&id);
    assert!(
        error.as_str().is_some_and(|e| e.contains("timed out")),
        "{error}"
    );
    let log = c.agent_log();
    assert!(log.iter().any(|e| e["event"] == "cancel"), "{log:?}");
    assert!(!c.ok(&["--chat", &id, "hi", "--wait"]).trim().is_empty());
    let log = c.agent_log();
    assert!(log.iter().any(|e| e["event"] == "load"), "{log:?}");
}

/// A turn the user stopped stops the services ask-setup started in the conversation's folder, as a
/// stopped ask did; a turn past the time limit doesn't, as a timed-out ask didn't. Either lets the
/// folder go once its session closes, which starts the folder's idle time.
#[test]
fn a_stopped_turn_runs_the_folders_teardown_and_a_timed_out_one_doesnt() {
    let c = Chat::new();
    let log = c.w.root().join("teardown.log");
    c.w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nteardown = \"teardown.sh\"\n",
    );
    script(
        &c.w.config.with_file_name("teardown.sh"),
        &format!("echo teardown >> '{}'", log.display()),
    );
    let record = c.folder().join("ask.json");
    // As ask-setup leaves it once the setup script ran, with the time the folder was let go cleared.
    let set_up = || {
        let mut held = read_json(&record);
        held["setup"] = json!({"env": {}});
        held["used_at"] = Value::Null;
        fs::write(&record, held.to_string()).unwrap();
    };
    let let_go = || read_json(&record)["used_at"].is_i64();
    // Once the agent has started, in the folder the session took.
    let started = |n: usize| wait_for("the agent to start", || c.starts().len() == n);
    let id = c.start(&["slow"]);
    started(1);
    set_up();
    c.ok(&["--chat", &id, "--stop"]);
    c.until(&id, "idle");
    wait_for("the folder to be let go", let_go);
    assert_eq!(fs::read_to_string(&log).unwrap_or_default(), "teardown\n");
    assert_eq!(read_json(&record)["setup"], Value::Null);

    c.ask_limit("0.05");
    c.ok(&["--chat", &id, "slow"]);
    started(2);
    set_up();
    c.until(&id, "idle");
    assert!(
        c.ended_error(&id)
            .as_str()
            .is_some_and(|e| e.contains("timed out")),
        "{}",
        c.ended_error(&id)
    );
    wait_for("the folder to be let go", let_go);
    assert_eq!(fs::read_to_string(&log).unwrap_or_default(), "teardown\n");
    assert_eq!(read_json(&record)["setup"], json!({"env": {}}));
}
