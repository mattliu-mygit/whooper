//! Black-box tests of a review's permission level, `[agents.<cli>] review_level`: auto, Devin's smart
//! mode, unless the config says ask, where each approval the agent asks for waits on the review's page
//! for the user's answer, or full, Devin's dangerous mode, which eevee runs on this Mac only because the
//! setting says so (allow_full_locally).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::Digest;

use crate::common::*;

/// The findings each stand-in writes, which fit Whooper's findings schema.
fn findings(w: &Whooper) {
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(w.fakes.join("findings.json"), findings.to_string()).unwrap();
}

/// A Whooper whose reviews run on Devin, with a PR to review, and its work item.
fn on_devin() -> (Whooper, PathBuf) {
    let w = Whooper::new();
    w.set_config("review = \"claude\"", "review = \"devin\"");
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    findings(&w);
    (w, item)
}

/// A `devin -p` that saves its arguments in fakes/args, writes the findings, and exports its session.
fn devin_print(w: &Whooper) {
    w.fake(
        "devin",
        r#"fakes="${0%/*}"
if [ "$1" = rm ]; then exit 0; fi
printf '%s\n' "$@" > "$fakes/args"
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
cp "$fakes/findings.json" "$WHOOPER_RUN/findings.json"
echo '{"session_id": "s", "steps": []}' > "$export""#,
    );
}

/// The word after flag in the stand-in's saved arguments.
fn after(w: &Whooper, flag: &str) -> String {
    let args = fs::read_to_string(w.fakes.join("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let at = args
        .iter()
        .position(|a| *a == flag)
        .unwrap_or_else(|| panic!("no {flag} in {args:?}"));
    args[at + 1].to_string()
}

fn reviewed(out: &std::process::Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_devin_review_defaults_to_smart_mode() {
    let (w, item) = on_devin();
    devin_print(&w);
    let out = w.run(&["review", item.to_str().unwrap()]);
    reviewed(&out);
    assert_eq!(after(&w, "--permission-mode"), "smart");
    // Nothing warns about a level the user did not choose.
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("review_level"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn review_level_full_sets_allow_full_locally() {
    let (w, item) = on_devin();
    devin_print(&w);
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nreview_level = \"full\"\n",
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    reviewed(&out);
    // eevee runs Devin's dangerous mode on this Mac only with allow_full_locally.
    assert_eq!(after(&w, "--permission-mode"), "dangerous");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .matches("whooper: warning: [agents.devin] review_level is full")
            .count(),
        1,
        "{stderr}"
    );
    // Claude's review returns its findings as a structured answer, which eevee runs at full only on a
    // provider, so the config check refuses it here, naming the setting.
    w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nreview_level = \"full\"\n",
    );
    let out = w.run(&["status"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "[agents.claude] review_level is full, but Claude Code reviews run only at auto"
        ),
        "{stderr}"
    );
}

/// The stand-in ACP agent: `devin acp` answers eevee's session, and its one prompt asks for one
/// approval, saves the answer eevee sends in fakes/permission, writes the findings, and ends the turn.
/// It saves its arguments in fakes/args and each line eevee sends in fakes/received.
fn devin_acp(w: &Whooper) {
    let permission =
        json!({"jsonrpc": "2.0", "id": "perm-1", "method": "session/request_permission",
        "params": {"sessionId": "s1",
            "toolCall": {"toolCallId": "t1", "title": "Run make test", "kind": "execute",
                         "rawInput": {"command": "make test"}},
            "options": [
                {"optionId": "no", "kind": "reject_once", "name": "No"},
                {"optionId": "yes-once", "kind": "allow_once", "name": "Yes"},
                {"optionId": "yes-always", "kind": "allow_always", "name": "Always"}]}})
        .to_string();
    w.fake(
        "devin",
        &format!(
            r#"fakes="${{0%/*}}"
case "$1" in rm) echo "$@" >> "$fakes/removed"; exit 0 ;; list) echo '[]'; exit 0 ;; esac
n=$(($(cat "$fakes/calls" 2>/dev/null || echo 0) + 1))
echo "$n" > "$fakes/calls"
printf '%s\n' "$@" > "$fakes/args"
reply() {{ printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$1" "$2"; }}
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$fakes/received"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply "$id" '{{"protocolVersion":1}}' ;;
    *'"method":"session/new"'*) reply "$id" '{{"sessionId":"s1"}}' ;;
    *'"method":"session/set_mode"'*) printf '%s\n' "$line" > "$fakes/mode"; reply "$id" null ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{permission}'
      IFS= read -r answer
      printf '%s\n' "$answer" > "$fakes/permission"
      cp "$fakes/findings.json" "$WHOOPER_RUN/findings.json"
      reply "$id" '{{"stopReason":"end_turn"}}' ;;
  esac
done"#
        ),
    );
}

/// The review status lists as running, with its progress.
fn running(w: &Whooper) -> Option<Value> {
    let status = w.status();
    status["reviews"]
        .as_array()?
        .iter()
        .find(|r| r["outcome"] == "running")
        .cloned()
}

fn only_run(w: &Whooper) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs[0].clone()
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn an_ask_level_review_shows_its_approval_and_continues_after_the_answer() {
    let (w, item) = on_devin();
    devin_acp(&w);
    // A stall time of 2.4 seconds: waiting on the user is no stall.
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nreview_level = \"ask\"\n",
    );
    w.set_config("[review]\n", "[review]\nstall_minutes = 0.04\n");
    let log = w.root().join("log");
    let mut review = w.start(&["review", item.to_str().unwrap()], &log);
    wait_for("the review to wait on an approval", || {
        running(&w).is_some_and(|r| {
            r["progress"]["approvals"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
    });
    // Devin's default mode at ask, which asks before what its rules don't allow.
    let mode = fs::read_to_string(w.fakes.join("mode")).unwrap();
    assert!(mode.contains(r#""modeId":"accept-edits""#), "{mode}");
    let args = fs::read_to_string(w.fakes.join("args")).unwrap();
    assert!(args.lines().any(|a| a == "acp"), "{args}");
    let approval = running(&w).unwrap()["progress"]["approvals"][0].clone();
    assert_eq!(approval["title"], "Run make test", "{approval}");
    assert_eq!(
        approval["options"],
        json!([
            {"option_id": "no", "label": "No", "kind": "reject_once"},
            {"option_id": "yes-once", "label": "Yes", "kind": "allow_once"},
            {"option_id": "yes-always", "label": "Always", "kind": "allow_always"}
        ]),
        "{approval}"
    );
    // The queue's row says the review waits on the user.
    let status = w.status();
    let row = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["group"] == "reviewing")
        .cloned()
        .unwrap();
    let words = row["progress_words"].as_str().unwrap();
    assert!(
        words.starts_with("Waiting on your approval since ") && words.ends_with(" · Run make test"),
        "{row}"
    );
    // Past the stall time, the review that waits on the user has not stalled, and its agent was not
    // started again.
    std::thread::sleep(std::time::Duration::from_secs(4));
    let progress = running(&w).unwrap()["progress"].clone();
    assert!(progress["stalled_since"].is_null(), "{progress}");
    assert_eq!(
        fs::read_to_string(w.fakes.join("calls")).unwrap().trim(),
        "1"
    );
    // An option the approval does not offer is refused.
    let run_id = name(&only_run(&w));
    let id = approval["id"].as_str().unwrap();
    let out = w.run(&["approval", &run_id, id, "maybe"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no option maybe"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Prompting Time confirms an approval as it does a submit: --print saves the request, which says
    // the review, what the agent asks to run, and the answer, and answers nothing; --expect answers
    // only the request whose fingerprint the confirmation showed.
    let printed = w.ok(&["approval", &run_id, id, "yes-once", "--print"]);
    let fingerprint = printed
        .lines()
        .last()
        .unwrap()
        .strip_prefix("fingerprint: ")
        .unwrap()
        .to_string();
    let text = fs::read_to_string(only_run(&w).join("approval-request.json")).unwrap();
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(text.as_bytes())),
        fingerprint
    );
    let request: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        request,
        json!({"review": "sample-org/plain-repo#12", "run_id": run_id,
               "agent_asks": "Run make test", "detail": "make test",
               "answer": "Yes", "option_id": "yes-once", "kind": "allow_once"}),
        "{request}"
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!w.fakes.join("permission").exists(), "--print answered");
    assert!(running(&w).is_some());
    // A request that is not the one the confirmation showed answers nothing.
    let out = w.run(&["approval", &run_id, id, "yes-once", "--expect", "0000"]);
    assert_eq!(
        out.status.code(),
        Some(13),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("nothing answered"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    w.ok(&[
        "approval",
        &run_id,
        id,
        "yes-once",
        "--expect",
        &fingerprint,
    ]);
    assert_eq!(
        ends(&mut review, 30),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let answer: Value =
        serde_json::from_str(&fs::read_to_string(w.fakes.join("permission")).unwrap()).unwrap();
    assert_eq!(answer["id"], "perm-1", "{answer}");
    assert_eq!(
        answer["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "yes-once"}),
        "{answer}"
    );
    let run = only_run(&w);
    assert!(run.join("findings.json").exists());
    assert!(fsx_empty(&run.join("approvals")));
    let review = w.status()["reviews"][0].clone();
    assert_eq!(review["outcome"], "reviewed", "{review}");
}

/// Whether folder holds nothing, or is gone.
fn fsx_empty(folder: &Path) -> bool {
    fs::read_dir(folder).map_or(true, |mut d| d.next().is_none())
}
