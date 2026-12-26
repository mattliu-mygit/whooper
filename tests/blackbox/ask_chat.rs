//! Black-box tests of Ask conversations on eevee-chat (src/ask_chat.rs): wooper run's host keeps
//! each conversation about a review that ran on this Mac on an eevee session, with eevee's own
//! stand-ins as the CLIs (`eevee::fake`: `claude-session` as `claude`, `acp-agent` as `devin`), each
//! logging what it saw to agent-log.jsonl in its working folder, the conversation's checkout. A question runs
//! as a chat whose follow-ups resume its session in the same checkout, at the level an ask always
//! ran at, with no GitHub login and Wooper's GitHub reads as tools; a stop holds the queue; what the
//! mode asks about waits for the confirmed answer-approval; and the old asks of a review convert
//! once into chats, swarm agents' staying as they were.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

/// The fields drop in order: wooper run stops before the Wooper checks that nothing it started
/// is left.
struct Chat {
    _host: Option<Started>,
    w: Wooper,
    log: PathBuf,
}

impl Chat {
    /// A finished Claude review of sample-org/plain-repo#12 that a conversation can check out, and
    /// wooper run, outside the schedule's hours, so it runs no round.
    fn new() -> Chat {
        let mut chat = Chat::without_run();
        let host = chat.w.start(&["run"], &chat.log);
        wait_for("wooper run to wait for the next round", || {
            fs::read_to_string(&chat.log)
                .unwrap_or_default()
                .contains("outside the [schedule] hours")
        });
        chat._host = Some(host);
        chat
    }

    /// The same review with no wooper run, so the commands' own hosts run the turns.
    fn without_run() -> Chat {
        let w = Wooper::new();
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
        let stand_ins = stand_ins(&w);
        stand_in(&w, "claude", &stand_ins.claude_session);
        stand_in(&w, "devin", &stand_ins.acp_agent);
        crate::run_now::outside_hours(&w);
        let log = w.root().join("run.log");
        Chat {
            _host: None,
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

    /// The review's chats as wooper show --asks lists them.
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

    /// Makes the review's agent agent, and [jobs] ask the same, which its new conversations run on.
    fn on(&self, agent: &str) {
        let run = self.w.state.join("runs").join(RUN_ID);
        let mut ran = read_json(&run.join("run.json"));
        ran["agent"] = json!(agent);
        fs::write(run.join("run.json"), ran.to_string()).unwrap();
        // An ask runs on [jobs] ask's AI, not the review's.
        self.w
            .set_config("[jobs]\n", &format!("[jobs]\nask = \"{agent}\"\n"));
    }

    /// Sets [ask] timeout_minutes, which wooper run reads as each session opens.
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
            .join("cache/wooper/checkouts/sample-org-plain-repo/ask-0")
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

/// eevee's stand-ins, written into the test's folder.
fn stand_ins(w: &Wooper) -> eevee::fake::StandIns {
    eevee::fake::stand_ins(&w.root().join("stand-ins")).unwrap()
}

/// name, which runs eevee's stand-in script with python3.
fn stand_in(w: &Wooper, name: &str, script: &Path) {
    w.fake(name, &format!("exec python3 '{}' \"$@\"", script.display()));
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
        "Wooper review: sample-org/plain-repo#12"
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
fn show_asks_reads_a_window_of_each_chat_and_older_items_by_seq() {
    let c = Chat::new();
    c.ok(&["hi there", "--wait"]);
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    c.ok(&["--chat", &id, "and then?", "--wait"]);
    let show = |args: &[&str]| -> Value {
        let mut all = vec!["show", RUN_ID, "--asks"];
        all.extend(args);
        serde_json::from_str(&c.w.ok(&all)).unwrap()
    };
    let kinds = |chat: &Value| -> Vec<String> {
        chat["chat"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["kind"].as_str().unwrap().to_string())
            .collect()
    };
    // The newest 2 of its 6 items, seqs 4 and 5, with the question that started it, which they
    // leave out.
    let newest = &show(&["--limit", "2"])["chats"][0];
    assert_eq!(kinds(newest), ["assistant", "ended"]);
    assert_eq!(newest["chat"]["first_seq"], 4);
    assert_eq!(newest["chat"]["has_older"], true);
    assert_eq!(newest["chat"]["has_newer"], false);
    assert_eq!(newest["chat"]["total"], 6);
    assert_eq!(newest["chat"]["status"], "idle");
    assert_eq!(newest["first_message"], "hi there");
    // The 3 before seq 4, which the page reads as the reader scrolls up.
    let older = show(&["--chat", &id, "--before", "4", "--limit", "3"]);
    let older = &older["chats"].as_array().unwrap()[..];
    assert_eq!(older.len(), 1);
    assert_eq!(kinds(&older[0]), ["assistant", "ended", "user"]);
    assert_eq!(older[0]["chat"]["first_seq"], 1);
    assert_eq!(older[0]["chat"]["has_newer"], true);
    // Without --limit, the newest 80: all 6, and no first_message beside the question itself.
    let whole = &show(&[])["chats"][0];
    assert_eq!(kinds(whole).len(), 6);
    assert_eq!(whole["chat"]["has_older"], false);
    assert!(whole.get("first_message").is_none(), "{whole}");
    // The review's show holds its chats, each its newest 80 items, as the page opens it.
    let review: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(review["chats"][0]["id"], id.as_str());
    assert_eq!(kinds(&review["chats"][0]).len(), 6);
    assert_eq!(review["chats"][0]["chat"]["first_seq"], 0);
    // A chat the run doesn't have, and --before without --chat, are refused.
    let out =
        c.w.run(&["show", RUN_ID, "--asks", "--chat", &"0".repeat(32)]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("has no chat"),
        "{out:?}"
    );
    let out = c.w.run(&["show", RUN_ID, "--asks", "--before", "4"]);
    assert!(!out.status.success());
}

#[test]
fn without_wooper_run_the_command_hosts_the_chat_until_it_has_no_work() {
    let c = Chat::without_run();
    let answer = c.ok(&["hi there", "--wait"]);
    assert_eq!(answer, "Hello.\n");
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    // A follow-up that doesn't wait is answered too, by the host its command started.
    c.ok(&["--chat", &id, "and then?"]);
    c.until(&id, "idle");
    wait_for("the answer", || c.kinds(&id).len() == 6);
    // That host lets the store's lock go once no chat has work, and exits.
    let lock = c.w.state.join("chats/.host");
    wait_for("the command's host to end", || {
        fs::File::open(&lock).is_ok_and(|f| f.try_lock().is_ok())
    });
}

#[test]
fn a_chats_agent_holds_no_github_login_and_reads_github_through_woopers_tools() {
    let c = Chat::new();
    c.w.fake(
        "gh",
        r#"printf '%s\n' "$*" >> "${0%/*}/gh-calls"
case "$*" in *"pr view --repo=sample-org/plain-repo -- 12"*) echo "PR 12 adds a second line" ;; *) exit 1 ;; esac"#,
    );
    let tool =
        r#"mcp wooper github_read {"args": ["pr", "view", "12", "-R", "sample-org/plain-repo"]}"#;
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
    // Wooper's tools run without asking, and the server is wooper mcp.
    assert!(
        after(first, "--allowedTools").is_some_and(|a| a.contains("mcp__wooper")),
        "{first:?}"
    );
    let config = after(first, "--mcp-config").unwrap();
    assert!(config.contains("\"mcp\""), "{config}");
    // No GitHub login reaches the agent; its reads go to its broker.
    let env = &c.agent_log()[0]["env"];
    // gh's config is Wooper's own, which holds no login (src/agent/github.rs).
    assert_eq!(
        env["GH_CONFIG_DIR"],
        json!(c.w.state.join("agent-github/gh"))
    );
    assert!(env.get("GH_TOKEN").is_none_or(|t| t == ""), "{env}");
    assert!(
        env["WOOPER_GITHUB_READER"]
            .as_str()
            .is_some_and(|r| r.contains('@')),
        "{env}"
    );
    // And its file tools may not write Wooper's chats, where answers wait.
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
    let file = c.w.state.join(format!(
        "approvals/.shown/{RUN_ID}/chat-{id}-{request}.json"
    ));
    let shown = fs::read_to_string(&file).unwrap();
    assert!(
        shown.contains("Wooper review: sample-org/plain-repo#12"),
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
                "refused: an agent Wooper started ran this (EEVEE_CHAT_AGENT={id})"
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
    assert_eq!(new["params"]["mcpServers"][0]["name"], "wooper");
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
    wait_for("wooper run to let the folder go", || {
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
    stand_in(&c.w, "codex", &stand_ins(&c.w).codex_app_server);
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

/// A stand-in devin that answers --version and lists one family of models, as `devin models list
/// --format json` does.
fn devin_listing(w: &Wooper) {
    let listed = json!({"families": [{"slug": "claude-opus-5.5", "family_label": "Claude Opus 5.5",
        "aliases": [], "variants": [
            {"model_uid": "claude-opus-5-5-medium", "label": "Claude Opus 5.5 Medium"},
            {"model_uid": "claude-opus-5-5-medium-fast", "label": "Claude Opus 5.5 Medium Fast",
             "max_context_tokens": 1_000_000}]}]});
    let file = w.root().join("models.json");
    fs::write(&file, listed.to_string()).unwrap();
    w.fake(
        "devin",
        &format!(
            "[ \"$*\" = 'models list --format json' ] || exit 2\ncat '{}'\n",
            file.display()
        ),
    );
}

/// What the command printed on its error output, which must fail.
fn refused(w: &Wooper, args: &[&str]) -> String {
    let out = w.run(args);
    assert!(
        !out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn ask_choices_lists_the_ais_models() {
    let w = Wooper::new();
    devin_listing(&w);
    let listed: Value = serde_json::from_str(&w.ok(&["ask-choices", "devin"])).unwrap();
    assert_eq!(listed["ai"], "devin");
    assert_eq!(listed["stale"], false);
    assert_eq!(
        listed["families"][0]["options"][1],
        json!({"model": "claude-opus-5-5-medium-fast", "effort": "medium", "fast": true,
               "label": "Claude Opus 5.5 Medium Fast", "window": 1_000_000})
    );
    // Kept in Wooper's cache, and read again with --refresh.
    assert!(
        w.root()
            .join("cache/wooper/model-choices/devin.json")
            .is_file()
    );
    let again: Value = serde_json::from_str(&w.ok(&["ask-choices", "--refresh", "devin"])).unwrap();
    assert_eq!(again["families"], listed["families"]);
    // Claude Code lists no models: eevee's own list needs no CLI.
    let claude: Value = serde_json::from_str(&w.ok(&["ask-choices", "claude"])).unwrap();
    assert!(
        !claude["families"].as_array().unwrap().is_empty(),
        "{claude}"
    );
    assert!(refused(&w, &["ask-choices", "gemini"]).contains("gemini"));
}

#[test]
fn ask_choose_sets_the_next_messages_model() {
    let c = Chat::new();
    c.ok(&["hi there", "--wait"]);
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    let first = c.starts()[0].clone();
    assert_ne!(after(&first, "--model").as_deref(), Some("sonnet"));

    let chosen =
        json!({"ai": "claude", "model": "sonnet", "effort": "low", "context_budget": 300_000});
    let shown: Value =
        serde_json::from_str(&c.w.ok(&["ask-choose", RUN_ID, "--chat", &id, &chosen.to_string()]))
            .unwrap();
    assert_eq!(shown["id"], id.as_str());
    assert_eq!(shown["choice"], chosen);
    assert_eq!(c.chat(&id)["choice"], chosen);
    // As Trubbish's chat does, it is also what the review's next new conversation starts with.
    let shown: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    assert_eq!(shown["next_choice"], chosen);

    // The next message runs on it, resuming the same session.
    c.ok(&["--chat", &id, "and then?", "--wait"]);
    let log = c.agent_log();
    let started = log.iter().rfind(|e| e["event"] == "started").unwrap();
    let argv: Vec<String> = started["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        after(&argv, "--model").as_deref(),
        Some("sonnet"),
        "{argv:?}"
    );
    assert_eq!(
        after(&argv, "--resume"),
        after(&first, "--session-id"),
        "{argv:?}"
    );
    assert_eq!(started["env"]["CLAUDE_CODE_EFFORT_LEVEL"], "low");
    assert!(started.to_string().contains("300000"), "{started}");
    // Its level stays the ask's.
    assert_eq!(after(&argv, "--permission-mode").as_deref(), Some("auto"));

    // Without --chat, the choice is the one the review's new conversations start with.
    let next = json!({"ai": "claude", "model": "haiku"});
    let remembered: Value =
        serde_json::from_str(&c.w.ok(&["ask-choose", RUN_ID, &next.to_string()])).unwrap();
    assert_eq!(remembered["next_choice"], next);
    let shown: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    assert_eq!(shown["next_choice"], next);
    // The chat it didn't name keeps its own.
    assert_eq!(c.chat(&id)["choice"], chosen);
    let new = c.start(&["a new one"]);
    c.until(&new, "idle");
    assert_eq!(c.chat(&new)["choice"], next);
    assert_eq!(c.chat(&new)["agent"], "claude");
}

#[test]
fn ask_choose_refuses_another_ai() {
    let c = Chat::new();
    c.ok(&["hi there", "--wait"]);
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    let choose = |choice: Value| {
        refused(
            &c.w,
            &["ask-choose", RUN_ID, "--chat", &id, &choice.to_string()],
        )
    };
    assert!(choose(json!({"ai": "devin"})).contains("new chat"));
    // A model or effort Claude doesn't offer, and a budget it doesn't take.
    assert!(choose(json!({"ai": "claude", "model": "gpt-0"})).contains("gpt-0"));
    assert!(choose(json!({"ai": "claude", "effort": "huge"})).contains("huge"));
    assert!(choose(json!({"ai": "claude", "context_budget": 1_000})).contains("context_budget"));
    assert_eq!(
        c.chat(&id)["choice"],
        json!({"ai": "claude", "model": "review-model", "effort": "medium"})
    );
    // Without --chat another AI is fine, as a new conversation may run any; the rest is refused.
    let devin = json!({"ai": "devin"}).to_string();
    c.w.ok(&["ask-choose", RUN_ID, &devin]);
    let effort = json!({"ai": "devin", "effort": "high"}).to_string();
    assert!(refused(&c.w, &["ask-choose", RUN_ID, &effort]).contains("effort"));
    let budget = json!({"ai": "claude", "context_budget": 1_000}).to_string();
    assert!(refused(&c.w, &["ask-choose", RUN_ID, &budget]).contains("context_budget"));
    // A chat of another review, and a choice that isn't one.
    let other = json!({"ai": "claude"}).to_string();
    assert!(
        refused(
            &c.w,
            &["ask-choose", RUN_ID, "--chat", &"0".repeat(32), &other]
        )
        .contains("no chat")
    );
    assert!(
        !c.w.run(&["ask-choose", RUN_ID, "--chat", &id, "{}"])
            .status
            .success()
    );
}

/// Devin's model id carries its effort, so a Devin conversation takes no effort of its own: eevee-chat
/// refuses it, and neither the chat nor the review's next conversation changes.
#[test]
fn ask_choose_refuses_an_effort_for_a_devin_chat() {
    let c = Chat::new();
    c.on("devin");
    c.ok(&["hello", "--wait"]);
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    let before: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    let effort = json!({"ai": "devin", "effort": "high"}).to_string();
    let why = refused(&c.w, &["ask-choose", RUN_ID, "--chat", &id, &effort]);
    assert!(why.contains("effort"), "{why}");
    assert_eq!(
        c.chat(&id)["choice"],
        json!({"ai": "devin", "model": "devin-review-model"})
    );
    let after: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    assert_eq!(after["next_choice"], before["next_choice"]);
}

/// A chat from before Wooper let a conversation choose its model has no `ai` in its settings (129 on
/// Matt's Mac): a choice for the AI Wooper started it on records that AI with the choice, so the
/// page's picker can choose for it from then on; another AI is refused, and leaves it as it was.
#[test]
fn ask_choose_records_the_ai_of_a_chat_from_before_choices() {
    let c = Chat::new();
    c.ok(&["hi there", "--wait"]);
    let id = c.chats()[0]["id"].as_str().unwrap().to_string();
    let first = c.starts()[0].clone();
    // As such a chat's settings were: its AI as `agent` alone, and no kind.
    let head = c.w.state.join("chats").join(&id).join("chat.json");
    let set = |change: &dyn Fn(&mut serde_json::Map<String, Value>)| {
        let mut chat = read_json(&head);
        change(chat["settings"].as_object_mut().unwrap());
        fs::write(&head, chat.to_string()).unwrap();
    };
    set(&|settings| {
        settings.remove("ai");
        settings.remove("kind");
    });
    let old = c.chat(&id);
    assert_eq!(old.get("ai"), None, "{old}");
    assert_eq!(
        old["choice"],
        json!({"ai": "claude", "model": "review-model", "effort": "medium"})
    );

    // Another AI than the one it runs on is refused, and records nothing.
    let devin = json!({"ai": "devin"}).to_string();
    let why = refused(&c.w, &["ask-choose", RUN_ID, "--chat", &id, &devin]);
    assert!(why.contains("runs on claude"), "{why}");
    assert_eq!(c.chat(&id).get("ai"), None);

    // Its own AI's choice records that AI with the model, and the next message runs on it.
    let chosen = json!({"ai": "claude", "model": "sonnet"});
    let shown: Value =
        serde_json::from_str(&c.w.ok(&["ask-choose", RUN_ID, "--chat", &id, &chosen.to_string()]))
            .unwrap();
    assert_eq!(shown["ai"], "claude");
    assert_eq!(shown["agent"], "claude");
    assert_eq!(shown["choice"], chosen);
    c.ok(&["--chat", &id, "and then?", "--wait"]);
    let log = c.agent_log();
    let started = log.iter().rfind(|e| e["event"] == "started").unwrap();
    let argv: Vec<String> = started["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        after(&argv, "--model").as_deref(),
        Some("sonnet"),
        "{argv:?}"
    );
    assert_eq!(
        after(&argv, "--resume"),
        after(&first, "--session-id"),
        "{argv:?}"
    );
    assert_eq!(after(&argv, "--permission-mode").as_deref(), Some("auto"));

    // A chat whose agent names no AI Wooper knows takes no choice.
    set(&|settings| {
        settings.remove("ai");
        settings.insert("agent".into(), json!("gemini"));
    });
    let claude = json!({"ai": "claude"}).to_string();
    let why = refused(&c.w, &["ask-choose", RUN_ID, "--chat", &id, &claude]);
    assert!(why.contains("gemini"), "{why}");
    assert_eq!(c.chat(&id).get("ai"), None);
}

#[test]
fn show_review_asks_carries_choice_level_and_place() {
    let c = Chat::new();
    c.ok(&["hi there", "--wait"]);
    let chat = &c.chats()[0];
    // A Claude conversation on this Mac, in auto mode, on Wooper's ask model for Claude, its
    // review_model when the config names no ask_model, at the effort Wooper runs it at, [agents.claude]
    // effort, else medium.
    assert_eq!(
        chat["choice"],
        json!({"ai": "claude", "model": "review-model", "effort": "medium"})
    );
    assert_eq!(chat["level"], "auto");
    assert_eq!(chat["place"], "mac");
    // The review's show carries the same.
    let review: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID])).unwrap();
    for key in ["choice", "level", "place"] {
        assert_eq!(review["chats"][0][key], chat[key], "{key}");
    }
    // A new conversation starts on [jobs] ask's AI at its ask model until one is chosen, which the
    // review's show says too, for the Ask panel's new question; with each AI's ask model, which
    // the picker names as its Default.
    let shown: Value = serde_json::from_str(&c.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
    assert_eq!(
        shown["next_choice"],
        json!({"ai": "claude", "model": "review-model", "effort": "medium"})
    );
    assert_eq!(review["next_choice"], shown["next_choice"]);
    assert_eq!(
        shown["ask_models"],
        json!({"claude": "review-model", "devin": "devin-review-model"})
    );
    assert_eq!(review["ask_models"], shown["ask_models"]);
}
