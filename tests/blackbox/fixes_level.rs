//! Black-box tests of a fix agent's permission level, `[agents.<cli>] fixes_level`: on Devin full by
//! default, Devin's bypass mode with Whooper's deny list, which eevee runs on this Mac only because
//! Whooper's setting or its default says so; ask, where each command the agent asks for waits on the
//! review's page for the user's answer, as a review's does at review_level ask; or auto, Devin's smart
//! mode on Whooper's own ACP client, which rejects what it asks. The fix agent is a stand-in
//! `devin acp` that asks to commit its fix of comment 1.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use sha2::Digest;

use crate::common::*;
use crate::fixes::{RUN_ID, answered, review};
use eevee_os::spawn::Spawn;

/// A finished review whose fix agent runs on Devin, its stand-in answering the session; with ask, its
/// prompt asks to run `git commit` and, approved, commits the fix of comment 1 in its working
/// directory. It writes .whooper-fixes/fixes.json either way and answers "Fixed 1." or "Declined 1.".
/// It saves each mode it is set to in fakes/modes, the answer to its request in fakes/permission, the
/// config it runs with in fakes/config.json, and the EEVEE_CHAT_AGENT its commands get in fakes/marker.
fn on_devin(ask: bool) -> (Whooper, std::path::PathBuf) {
    let (w, run) = review();
    w.set_config("[jobs]\n", "[jobs]\nswarm = \"devin\"\n");
    let permission =
        json!({"jsonrpc": "2.0", "id": "perm-1", "method": "session/request_permission",
        "params": {"sessionId": "s1",
            "toolCall": {"toolCallId": "t1", "title": "Run git commit", "kind": "execute",
                         "rawInput": {"command": "git commit -qam Fix"}},
            "options": [
                {"optionId": "no", "kind": "reject_once", "name": "No"},
                {"optionId": "yes-once", "kind": "allow_once", "name": "Yes"}]}})
        .to_string();
    let asks = if ask {
        format!(
            r#"printf '%s\n' '{permission}'
      while IFS= read -r answer; do case "$answer" in *'"id":"perm-1"'*) break ;; esac; done
      printf '%s\n' "$answer" > "$fakes/permission""#
        )
    } else {
        "answer='\"yes-once\"'".to_string()
    };
    let chunk = |text: &str| {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
        .to_string()
    };
    let (fixed, declined) = (chunk("Fixed 1."), chunk("Declined 1."));
    w.fake(
        "devin",
        &format!(
            r#"fakes="${{0%/*}}"
case "$1" in rm) exit 0 ;; list) echo '[]'; exit 0 ;; esac
while [ $# -gt 1 ]; do case "$1" in --config) cp "$2" "$fakes/config.json"; cp "${{2%/*}}/devin-reject.pl" "$fakes/" 2>/dev/null ;; esac; shift; done
reply() {{ printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$1" "$2"; }}
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply "$id" '{{"protocolVersion":1}}' ;;
    *'"method":"session/new"'*) reply "$id" '{{"sessionId":"s1"}}' ;;
    *'"method":"session/set_mode"'*) printf '%s\n' "$line" >> "$fakes/modes"; reply "$id" null ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' "$line" >> "$fakes/prompts"
      printf '%s' "$EEVEE_CHAT_AGENT" > "$fakes/marker"
      {asks}
      mkdir -p .whooper-fixes
      case "$answer" in
        *'"yes-once"'*)
          perl -pi -e 's/^one$/ONE/' a.txt
          git -c user.name=t -c user.email=t@example.com commit -qam 'Fix: Line 1'
          printf '[{{"comment": "1", "status": "fixed", "reason": "Capitalized it.", "commit": "%s"}}]\n' "$(git rev-parse HEAD)" > .whooper-fixes/fixes.json
          printf '%s\n' '{fixed}' ;;
        *)
          echo '[{{"comment": "1", "status": "declined", "reason": "git commit was refused"}}]' > .whooper-fixes/fixes.json
          printf '%s\n' '{declined}' ;;
      esac
      reply "$id" '{{"stopReason":"end_turn"}}' ;;
  esac
done"#
        ),
    );
    (w, run)
}

/// What whooper show says of the run's fixes.
fn fixes(w: &Whooper) -> Value {
    serde_json::from_str::<Value>(&w.ok(&["show", RUN_ID])).unwrap()["fixes"].clone()
}

/// Starts the fix agent and returns its ask's number.
fn start(w: &Whooper) -> u64 {
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    started["ask"].as_u64().unwrap()
}

/// Starts the fix agent at fixes_level ask and waits until its job shows the approval it waits on.
fn waiting(w: &Whooper) -> (u64, Value) {
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nfixes_level = \"ask\"\n",
    );
    let ask = start(w);
    let mut job = Value::Null;
    wait_for("the fix agent to wait on an approval", || {
        job = fixes(w)["jobs"][0].clone();
        job["approvals"].as_array().is_some_and(|a| !a.is_empty())
    });
    assert_eq!(job["status"], "fixing", "{job}");
    // Devin's default mode at ask, which asks before what its rules don't allow.
    let modes = fs::read_to_string(w.fakes.join("modes")).unwrap();
    assert!(modes.contains(r#""modeId":"accept-edits""#), "{modes}");
    (ask, job["approvals"][0].clone())
}

fn modes(w: &Whooper) -> String {
    fs::read_to_string(w.fakes.join("modes")).unwrap()
}

fn gone(folder: &Path) -> bool {
    fs::read_dir(folder).map_or(true, |mut d| d.next().is_none())
}

#[test]
fn a_fix_agent_at_fixes_level_ask_waits_on_your_approval_and_commits_once_you_approve() {
    let (w, run) = on_devin(true);
    let (ask, approval) = waiting(&w);
    assert_eq!(approval["title"], "Run git commit", "{approval}");
    let id = approval["id"].as_str().unwrap();
    // Prompting Time confirms the answer as it does a review's: --print saves what the confirmation
    // shows, which names the fix agent, and --expect answers only that request.
    let printed = w.ok(&["approval", RUN_ID, id, "yes-once", "--print"]);
    let fingerprint = printed
        .lines()
        .last()
        .unwrap()
        .strip_prefix("fingerprint: ")
        .unwrap();
    let text = fs::read_to_string(
        w.state
            .join("approvals/.shown")
            .join(RUN_ID)
            .join(format!("{id}.json")),
    )
    .unwrap();
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(text.as_bytes())),
        fingerprint
    );
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"job": RUN_ID, "context": "Whooper fix agent: sample-org/plain-repo#12",
               "request": id, "agent_asks": "Run git commit", "detail": "git commit -qam Fix",
               "answer": "Yes", "option_id": "yes-once", "kind": "allow_once"})
    );
    assert!(!w.fakes.join("permission").exists(), "--print answered");
    // The fix agent's commands carry its job's marker, so the answer it ran itself is refused.
    let marker = fs::read_to_string(w.fakes.join("marker")).unwrap();
    assert_eq!(marker, format!("fix:{RUN_ID}/{ask}"));
    let answer = ["approval", RUN_ID, id, "yes-once", "--expect", fingerprint];
    let out = w
        .command(&answer)
        .env("EEVEE_CHAT_AGENT", &marker)
        .output_locked()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.contains(&format!(
            "refused: an agent Whooper started ran this (EEVEE_CHAT_AGENT={marker})"
        )),
        "{said}"
    );
    assert!(!w.fakes.join("permission").exists(), "the agent answered");
    w.ok(&answer);
    let record = answered(&run, ask);
    assert_eq!(record["answer"], "Fixed 1.", "{record}");
    let answer: Value =
        serde_json::from_str(&fs::read_to_string(w.fakes.join("permission")).unwrap()).unwrap();
    assert_eq!(
        answer["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "yes-once"}),
        "{answer}"
    );
    let fixes = fixes(&w);
    assert_eq!(fixes["jobs"][0]["status"], "done", "{fixes}");
    assert_eq!(fixes["jobs"][0]["approvals"], json!([]), "{fixes}");
    assert_eq!(fixes["comments"]["1"]["status"], "fixed", "{fixes}");
    assert!(
        fixes["comments"]["1"]["patch"]
            .as_str()
            .unwrap()
            .contains("+ONE")
    );
    assert!(gone(&w.state.join("approvals").join(RUN_ID)));
}

#[test]
fn a_fix_agent_stopped_with_a_confirmation_open_leaves_no_saved_confirmation() {
    let (w, _run) = on_devin(true);
    let (ask, approval) = waiting(&w);
    let id = approval["id"].as_str().unwrap();
    w.ok(&["approval", RUN_ID, id, "yes-once", "--print"]);
    let shown = w
        .state
        .join("approvals/.shown")
        .join(RUN_ID)
        .join(format!("{id}.json"));
    assert!(shown.exists());
    w.ok(&["ask", RUN_ID, "--stop", &ask.to_string()]);
    wait_for("the stopped fix agent's saved confirmation to go", || {
        !shown.exists()
    });
    // The stop cancels what the agent waits on, which denies it.
    wait_for("the stopped fix agent's request to be answered", || {
        w.fakes.join("permission").exists()
    });
    let answer = fs::read_to_string(w.fakes.join("permission")).unwrap();
    assert!(answer.contains(r#""outcome":"cancelled""#), "{answer}");
}

#[test]
fn a_fix_agent_whose_commit_you_deny_declines_the_fix() {
    let (w, run) = on_devin(true);
    let (ask, approval) = waiting(&w);
    let id = approval["id"].as_str().unwrap();
    let printed = w.ok(&["approval", RUN_ID, id, "no", "--print"]);
    let fingerprint = printed
        .lines()
        .last()
        .unwrap()
        .strip_prefix("fingerprint: ")
        .unwrap();
    w.ok(&["approval", RUN_ID, id, "no", "--expect", fingerprint]);
    assert_eq!(answered(&run, ask)["answer"], "Declined 1.");
    let fixes = fixes(&w);
    assert_eq!(fixes["comments"]["1"]["status"], "declined", "{fixes}");
    assert_eq!(fixes["comments"]["1"]["patch"], Value::Null, "{fixes}");
}

#[test]
fn a_fix_agent_at_fixes_level_auto_runs_in_smart_mode_where_what_it_asks_is_rejected() {
    let (w, run) = on_devin(true);
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nfixes_level = \"auto\"\n",
    );
    let ask = start(&w);
    assert_eq!(answered(&run, ask)["answer"], "Declined 1.");
    // Whooper's own ACP client, as for every other ask: smart mode, and the request rejected at once.
    assert!(modes(&w).contains(r#""modeId":"smart""#), "{}", modes(&w));
    let answer: Value =
        serde_json::from_str(&fs::read_to_string(w.fakes.join("permission")).unwrap()).unwrap();
    assert_eq!(
        answer["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "no"}),
        "{answer}"
    );
    assert!(!w.state.join("approvals").exists());
    // Whooper's own ACP client gives the agent its job's marker too.
    let marker = fs::read_to_string(w.fakes.join("marker")).unwrap();
    assert_eq!(marker, format!("fix:{RUN_ID}/{ask}"));
    // Whooper's deny list holds at auto too.
    assert!(denied(&w).iter().any(|r| r == "Exec(sudo)"));
    // So does its reject hook, in the config Whooper's own ACP client writes, whose command names
    // the script it keeps beside the config, so Devin's notice of a rejected call shows a path.
    assert!(
        reject_hook(&w).starts_with(&format!(
            "exec perl '{}",
            w.state.join("runs").join(RUN_ID).join("asks").display()
        )) && reject_hook(&w).contains(".devin-reject.pl' -- "),
        "{}",
        reject_hook(&w)
    );
    assert!(
        reject_hook(&w).contains(" 'Exec(sudo)'"),
        "{}",
        reject_hook(&w)
    );
}

/// The deny rules of the Devin config the stand-in saved last.
fn denied(w: &Whooper) -> Vec<String> {
    let config = read_json(&w.fakes.join("config.json"));
    config["permissions"]["deny"]
        .as_array()
        .unwrap_or_else(|| panic!("{config}"))
        .iter()
        .map(|rule| rule.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_fix_agent_defaults_to_bypass_mode_with_the_deny_list_and_warns_once() {
    let (w, run) = on_devin(false);
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nfixes_deny = [\"Exec(terraform apply)\"]\n",
    );
    let out = w.run(&["fixes", RUN_ID, "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Starting it prints no warning, as the page's reads print none.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("dangerous mode"), "{stderr}");
    let ask = serde_json::from_str::<Value>(&String::from_utf8_lossy(&out.stdout)).unwrap()["ask"]
        .as_u64()
        .unwrap();
    assert_eq!(answered(&run, ask)["answer"], "Fixed 1.");
    // eevee runs Devin's bypass mode on this Mac only with allow_full_locally.
    assert!(modes(&w).contains(r#""modeId":"bypass""#), "{}", modes(&w));
    assert_eq!(fixes(&w)["comments"]["1"]["status"], "fixed");
    assert!(!w.state.join("approvals").exists());
    // What would harm is denied, Whooper's rules with the config's, and every Slack tool.
    let deny = denied(&w);
    for rule in [
        "Exec(sudo)",
        "Exec(git push)",
        "Exec(pkill)",
        "Write(~/.ssh/**)",
        "Write(~/.zshrc)",
        "Exec(terraform apply)",
        "mcp__slack__*",
    ] {
        assert!(deny.iter().any(|r| r == rule), "no {rule} in {deny:#?}");
    }
    // The command and path rules are rejected by eevee's hook too, which lets the turn go on.
    assert!(
        reject_hook(&w).contains(" 'Exec(pkill)'"),
        "{}",
        reject_hook(&w)
    );
    // Its prompt names them too, since a denied call can end Devin's turn with no answer.
    let prompts = fs::read_to_string(w.fakes.join("prompts")).unwrap();
    for word in [
        "`pkill`",
        "`git push`",
        "`~/.ssh/`",
        "`Exec(terraform apply)`",
    ] {
        assert!(prompts.contains(word), "no {word} in {prompts}");
    }
    // The agent's run warns once, in its log.
    let log = fs::read_to_string(run.join("asks").join(format!("{ask}.whooper.log"))).unwrap();
    assert_eq!(
        log.matches("whooper: warning: Devin reviews and fixes run in dangerous mode")
            .count(),
        1,
        "{log}"
    );
    // A follow-up in the fix conversation runs at fixes_level too, with the deny list.
    fs::remove_file(w.fakes.join("config.json")).unwrap();
    let out = w.run(&[
        "ask",
        RUN_ID,
        "Keep the old name.",
        "--thread",
        &ask.to_string(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        modes(&w).matches(r#""modeId":"bypass""#).count(),
        2,
        "{}",
        modes(&w)
    );
    assert!(denied(&w).iter().any(|r| r == "Exec(sudo)"));
}

#[test]
fn fixes_deny_replace_drops_whoopers_rules() {
    let (w, run) = on_devin(false);
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nfixes_deny = [\"Exec(terraform apply)\"]\nfixes_deny_replace = true\n",
    );
    let ask = start(&w);
    assert_eq!(answered(&run, ask)["answer"], "Fixed 1.");
    let deny = denied(&w);
    assert!(
        deny.iter().any(|r| r == "Exec(terraform apply)"),
        "{deny:#?}"
    );
    assert!(deny.iter().any(|r| r == "mcp__slack__*"), "{deny:#?}");
    assert!(!deny.iter().any(|r| r == "Exec(sudo)"), "{deny:#?}");
}

#[test]
fn a_claude_fix_agent_defaults_to_bypass_permissions_with_the_deny_list() {
    let (w, _) = review();
    w.set_config("fixes_level = \"auto\"\n", "");
    // A stand-in that saves its arguments and fails, as Claude's session command line says enough.
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
printf '%s\n' "$@" > "$fakes/claude-args"
exit 1"#,
    );
    let out = w.run(&["fixes", RUN_ID, "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait_for("the fix agent to end", || {
        fixes(&w)["jobs"][0]["status"]
            .as_str()
            .is_some_and(|s| s != "fixing")
    });
    let args = fs::read_to_string(w.fakes.join("claude-args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"bypassPermissions"), "{args:#?}");
    let denied = &args[args.iter().position(|a| *a == "--disallowedTools").unwrap() + 1..];
    for rule in [
        "mcp__claude_ai_Slack__*",
        "Bash(sudo *)",
        "Bash(git push *)",
        "Edit(~/.ssh/**)",
    ] {
        assert!(denied.contains(&rule), "no {rule} in {args:#?}");
    }
}
