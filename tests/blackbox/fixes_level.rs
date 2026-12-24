//! Black-box tests of a fix agent's permission level, `[agents.<cli>] fixes_level`, in its chat
//! (src/ask_chat.rs): on Claude and Devin full by default, Claude's bypassPermissions mode or Devin's
//! bypass mode with Whooper's deny list, which eevee runs on this Mac only because Whooper's setting or
//! its default says so; ask, where what the agent asks waits in the chat for the user's confirmed
//! answer; or auto, the mode every other ask runs in. The fix agent is eevee's stand-in for the CLI's
//! session.

use std::fs;

use serde_json::Value;

use crate::common::*;
use crate::fixes::{RUN_ID, fixed, fixer, review};

/// What whooper show says of the run's fixes.
fn fixes(w: &Whooper) -> Value {
    serde_json::from_str::<Value>(&w.ok(&["show", RUN_ID])).unwrap()["fixes"].clone()
}

/// Starts the fix agent and returns its chat's id.
fn start(w: &Whooper) -> String {
    let out = w.run(&["fixes", RUN_ID, "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Starting it prints no warning, as the page's reads print none.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("dangerous mode"), "{stderr}");
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    started["chat"].as_str().unwrap().to_string()
}

/// The arguments the stand-in recorded in fakes/args, one start a line of NUL-free words.
fn claude_args(w: &Whooper) -> Vec<String> {
    fs::read_to_string(w.fakes.join("args"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn a_claude_fix_agent_defaults_to_bypass_permissions_with_the_deny_list() {
    let (w, _) = review();
    w.set_config("fixes_level = \"auto\"\n", "");
    w.session_stand_in("claude", r#"printf '%s\n' "$@" > "${0%/*}/args""#);
    start(&w);
    fixed(&w);
    let args = claude_args(&w);
    let after = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
    assert_eq!(after("--permission-mode"), "bypassPermissions", "{args:#?}");
    let denied = &args[args.iter().position(|a| a == "--disallowedTools").unwrap() + 1..];
    for rule in [
        "mcp__claude_ai_Slack__*",
        "Bash(sudo *)",
        "Bash(git push *)",
        "Edit(~/.ssh/**)",
    ] {
        assert!(denied.iter().any(|a| a == rule), "no {rule} in {args:#?}");
    }
    // A follow-up in the fix agent's chat runs at fixes_level too, with the deny list.
    fs::remove_file(w.fakes.join("args")).unwrap();
    let chat = fixer(&w)["id"].as_str().unwrap().to_string();
    w.ok(&[
        "ask",
        RUN_ID,
        "--chat",
        &chat,
        "Keep the old name.",
        "--wait",
    ]);
    let args = claude_args(&w);
    assert!(args.iter().any(|a| a == "bypassPermissions"), "{args:#?}");
    assert!(args.iter().any(|a| a == "Bash(sudo *)"), "{args:#?}");
}

#[test]
fn fixes_deny_replace_drops_whoopers_rules() {
    let (w, _) = review();
    w.set_config(
        "fixes_level = \"auto\"\n",
        "fixes_deny = [\"Bash(terraform apply *)\"]\nfixes_deny_replace = true\n",
    );
    w.session_stand_in("claude", r#"printf '%s\n' "$@" > "${0%/*}/args""#);
    start(&w);
    fixed(&w);
    let args = claude_args(&w);
    assert!(
        args.iter().any(|a| a == "Bash(terraform apply *)"),
        "{args:#?}"
    );
    assert!(
        args.iter().any(|a| a == "mcp__claude_ai_Slack__*"),
        "{args:#?}"
    );
    assert!(!args.iter().any(|a| a == "Bash(sudo *)"), "{args:#?}");
}

#[test]
fn a_fix_agent_at_fixes_level_ask_waits_in_its_chat_for_your_confirmed_answer() {
    let (w, _) = review();
    w.set_config("fixes_level = \"auto\"\n", "fixes_level = \"ask\"\n");
    w.session_stand_in("claude", "");
    let chat = start(&w);
    fixed(&w);
    // eevee's stand-in asks to write a file when a message says "approve".
    w.ok(&["ask", RUN_ID, "--chat", &chat, "approve"]);
    let mut job = Value::Null;
    wait_for("the fix agent to wait on you", || {
        job = fixes(&w)["jobs"][0].clone();
        job["needs_you"] == true
    });
    assert_eq!(job["status"], "fixing", "{job}");
    let shown = fixer(&w);
    assert_eq!(shown["chat"]["status"], "needs_you");
    let approval = shown["chat"]["items"]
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
    // Prompting Time confirms the answer as it does an Ask conversation's.
    let printed = w.ok(&[
        "approval", RUN_ID, request, &allow, "--chat", &chat, "--print",
    ]);
    let fingerprint = printed
        .lines()
        .find_map(|l| l.strip_prefix("fingerprint: "))
        .unwrap()
        .to_string();
    w.ok(&[
        "approval",
        RUN_ID,
        request,
        &allow,
        "--chat",
        &chat,
        "--expect",
        &fingerprint,
    ]);
    let fixes = fixed(&w);
    assert_eq!(fixes["jobs"][0]["needs_you"], false, "{fixes}");
    let approval = fixer(&w)["chat"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "approval")
        .cloned()
        .unwrap();
    assert_eq!(approval["status"], "answered");
}

#[test]
fn a_devin_fix_agent_runs_in_bypass_mode_by_default_and_in_smart_mode_at_auto() {
    for (level, mode) in [(None, "bypass"), (Some("auto"), "smart")] {
        let (w, _) = review();
        w.set_config("fixes_level = \"auto\"\n", "");
        w.set_config("[jobs]\n", "[jobs]\nswarm = \"devin\"\n");
        if let Some(level) = level {
            w.set_config(
                "[agents.devin]\n",
                &format!("[agents.devin]\nfixes_level = \"{level}\"\n"),
            );
        }
        w.session_stand_in("devin", r#"pwd > "${0%/*}/cwd""#);
        start(&w);
        fixed(&w);
        let cwd = fs::read_to_string(w.fakes.join("cwd")).unwrap();
        let log =
            fs::read_to_string(std::path::Path::new(cwd.trim()).join("agent-log.jsonl")).unwrap();
        assert!(
            log.contains(&format!("\"modeId\": \"{mode}\""))
                || log.contains(&format!("\"modeId\":\"{mode}\"")),
            "{level:?}: {log}"
        );
    }
}

#[test]
fn a_fix_agent_stopped_with_a_confirmation_open_denies_it_and_leaves_none_saved() {
    let (w, _) = review();
    w.set_config("fixes_level = \"auto\"\n", "fixes_level = \"ask\"\n");
    w.session_stand_in("claude", "");
    let chat = start(&w);
    fixed(&w);
    // eevee's stand-in asks to write a file when a message says "approve".
    w.ok(&["ask", RUN_ID, "--chat", &chat, "approve"]);
    wait_for("the fix agent to wait on you", || {
        fixes(&w)["jobs"][0]["needs_you"] == true
    });
    let approval = |w: &Whooper| {
        fixer(w)["chat"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "approval")
            .cloned()
            .unwrap()
    };
    let asked = approval(&w);
    let request = asked["id"].as_str().unwrap();
    let allow = asked["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["kind"] == "allow_once")
        .unwrap()["option_id"]
        .as_str()
        .unwrap()
        .to_string();
    // Prompting Time's dialog is open: --print saved what it shows.
    w.ok(&[
        "approval", RUN_ID, request, &allow, "--chat", &chat, "--print",
    ]);
    let shown = w.state.join("approvals/.shown");
    assert!(shown.exists());
    w.ok(&["ask", RUN_ID, "--chat", &chat, "--stop"]);
    wait_for("the stopped fix agent's saved confirmation to go", || {
        !shown.exists()
    });
    // The stop cancels what the agent waited on, which denies it, and nothing approved it.
    let asked = approval(&w);
    assert_eq!(asked["status"], "cancelled", "{asked}");
    assert_eq!(asked["answer"], Value::Null, "{asked}");
}
