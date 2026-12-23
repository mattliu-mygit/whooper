//! Black-box tests of the watchdog (src/watch.rs): a review's step and the command it waits on, a
//! stall's warning and its one notification, the agent started again once the connection is back,
//! at most twice, never after the user's stop, and Offline while the Mac has no connection. The
//! stall time is a few seconds here, and WHOOPER_NET_CHECK points at a fake check that says online
//! while the file fakes/online exists.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";
const QUESTION: &str = "Why is it bad to have invisible characters?";

/// A stall time of 0.04 minutes, 2.4 seconds.
const STALL: &str = "stall_minutes = 0.04";

/// The fake connection check, online while fakes/online exists.
fn net_check(w: &Whooper) -> PathBuf {
    let check = w.fakes.join("net-check");
    script(
        &check,
        &format!("[ -e '{}' ]", w.fakes.join("online").display()),
    );
    check
}

fn online(w: &Whooper, up: bool) {
    let file = w.fakes.join("online");
    if up {
        fs::write(file, "").unwrap();
    } else {
        let _ = fs::remove_file(file);
    }
}

/// whooper args with the fake connection check, as a Started, its output in log.
fn start(w: &Whooper, args: &[&str], log: &Path) -> Started {
    let out = fs::File::create(log).unwrap();
    Started::spawn(
        w.command(args)
            .env("WHOOPER_NET_CHECK", net_check(w))
            .stdout(out.try_clone().unwrap())
            .stderr(out),
    )
}

fn run(w: &Whooper, args: &[&str]) -> std::process::Output {
    let mut command: Command = w.command(args);
    command.env("WHOOPER_NET_CHECK", net_check(w));
    command.output_locked().unwrap()
}

fn notifications(w: &Whooper) -> Vec<String> {
    fs::read_to_string(w.root().join("notifications.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// The step an ask of ask_run's review starts with.
const NOTE: &str = "This answer ran on this Mac, not on provider gone, where the review ran: eevee's config no longer names that provider.";

/// A review run folder an ask can ask about, as ask.rs makes it: one that ran on a provider eevee's
/// config no longer names, so its asks run on this Mac on Whooper's own path (src/ask.rs), whose
/// watchdog these tests are of, rather than as Ask conversations on eevee-chat (src/ask_chat.rs).
fn ask_run(w: &Whooper) -> PathBuf {
    let run = w.state.join("runs").join(RUN_ID);
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("run.json"),
        json!({"repo": "example-org/example-repo", "pr": 12, "head_sha": "h1",
               "run_id": RUN_ID, "agent": "claude",
               "place": {"provider": "gone", "ran": {"agent": "provider"}}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        run.join("findings.json"),
        json!({"status": "reviewed", "skip_reason": "", "findings": [],
               "approval": {"verdict": "look_first", "reason": "Read it."}})
        .to_string(),
    )
    .unwrap();
    run
}

fn stream_line(event: Value) -> String {
    let line = json!({"type": "stream_event", "parent_tool_use_id": null, "session_id": "s1", "event": event});
    format!(
        "printf '%s\\n' '{}'",
        line.to_string().replace('\'', r"'\''")
    )
}

/// A streaming claude in session s1 that writes "Half an answer" and then hangs, until the call
/// numbered in fakes/answer-from, which writes the whole answer and its result. Each call saves its
/// arguments as args.<call>, and its prompt, which it reads on stdin, as prompt.<call>.
fn hanging_claude(w: &Whooper, answer_from: u32) {
    fs::write(w.fakes.join("answer-from"), answer_from.to_string()).unwrap();
    let start = stream_line(json!({"type": "message_start", "message": {"role": "assistant"}}));
    let delta = |text: &str| {
        stream_line(json!({"type": "content_block_delta", "index": 0,
                           "delta": {"type": "text_delta", "text": text}}))
    };
    let result = json!({"type": "result", "subtype": "success", "session_id": "s1", "result": "The whole answer."});
    w.fake(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
n=$(($(cat "$fakes/calls" 2>/dev/null || echo 0) + 1))
echo "$n" > "$fakes/calls"
printf '%s\n' "$@" > "$fakes/args.$n"
cat > "$fakes/prompt.$n"
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s1"}}'
{start}
if [ "$n" -ge "$(cat "$fakes/answer-from")" ]; then
  {whole}
  printf '%s\n' '{result}'
  exit 0
fi
{half}
exec sleep 60"#,
            whole = delta("The whole answer."),
            half = delta("Half an answer"),
            result = result,
        ),
    );
}

fn calls(w: &Whooper) -> u32 {
    fs::read_to_string(w.fakes.join("calls"))
        .map(|t| t.trim().parse().unwrap())
        .unwrap_or(0)
}

fn args_of(w: &Whooper, n: u32) -> Vec<String> {
    fs::read_to_string(w.fakes.join(format!("args.{n}")))
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

fn shown_ask(w: &Whooper) -> Value {
    let shown: Value = serde_json::from_slice(&run(w, &["show", RUN_ID, "--asks"]).stdout).unwrap();
    shown["asks"][0].clone()
}

#[test]
fn an_ask_that_stalls_offline_says_so_once_and_resumes_its_session_when_the_connection_is_back() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[ask]\n{STALL}\n\n[review]\n"));
    let folder = ask_run(&w);
    hanging_claude(&w, 2);
    online(&w, false);
    let log = w.root().join("log");
    let mut ask = start(&w, &["ask", RUN_ID, QUESTION, "--json"], &log);
    // Stalled while offline: the ask says Offline, notifies once, and burns no recovery.
    wait_for("the ask to say it is offline", || {
        shown_ask(&w)["progress"]["offline"] == true
    });
    let progress = shown_ask(&w)["progress"].clone();
    assert!(progress["stalled_since"].is_string(), "{progress}");
    assert_eq!(progress["recoveries"], json!([]), "{progress}");
    assert_eq!(calls(&w), 1);
    assert_eq!(
        notifications(&w),
        [format!(
            "Whooper: answer stalled | ask 1 of {RUN_ID} · no progress for 0 min"
        )]
    );
    assert_eq!(
        fs::read_to_string(folder.join("asks/1.partial.md")).unwrap(),
        "Half an answer"
    );
    // Back online: the agent resumes session s1, told its last turn was cut, and answers.
    online(&w, true);
    assert_eq!(
        ends(&mut ask, 30),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(calls(&w), 2);
    let args = args_of(&w, 2);
    assert!(args.iter().any(|a| a == "--resume=s1"), "{args:?}");
    let prompt = fs::read_to_string(w.fakes.join("prompt.2")).unwrap();
    assert!(prompt.starts_with("Your last turn was cut off"), "{prompt}");
    let record = read_json(&folder.join("asks/1.json"));
    assert_eq!(
        (&record["status"], &record["answer"]),
        (&json!("answered"), &json!("The whole answer."))
    );
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("whooper-ask: Connection dropped · resumed at "),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    // The cut run's transcript stays beside the record, under a name no record names, and the
    // watchdog's files go.
    assert!(folder.join("asks/1.cut-1.transcript.jsonl").is_file());
    assert!(!folder.join("asks/1.progress.json").exists());
    assert_eq!(notifications(&w).len(), 1);
}

#[test]
fn an_ask_whose_agent_waits_on_the_model_restarts_at_most_twice_and_a_stop_is_not_retried() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[ask]\n{STALL}\n\n[review]\n"));
    let folder = ask_run(&w);
    hanging_claude(&w, 99);
    online(&w, true);
    let log = w.root().join("log");
    let mut ask = start(&w, &["ask", RUN_ID, QUESTION, "--json"], &log);
    wait_for("the third run to stall", || {
        let progress = shown_ask(&w)["progress"].clone();
        calls(&w) == 3 && progress["stalled_since"].is_string()
    });
    let progress = shown_ask(&w)["progress"].clone();
    assert_eq!(progress["recoveries_left"], 0, "{progress}");
    let whys: Vec<&str> = progress["recoveries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["why"].as_str().unwrap())
        .collect();
    assert_eq!(whys, ["No progress", "No progress"]);
    // Each resume adds its line to the steps, after the note that the ask ran on this Mac.
    let steps = shown_ask(&w)["steps"].clone();
    assert_eq!(steps.as_array().unwrap().len(), 3, "{steps}");
    assert!(
        steps[2]
            .as_str()
            .unwrap()
            .starts_with("No progress · resumed at "),
        "{steps}"
    );
    // Three stalls, each notified once.
    assert_eq!(notifications(&w).len(), 3, "{:?}", notifications(&w));
    let out = run(&w, &["ask", RUN_ID, "--stop", "1"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(ends(&mut ask, 15), Some(1));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(calls(&w), 3);
    assert_eq!(read_json(&folder.join("asks/1.json"))["status"], "stopped");
}

#[test]
fn retry_on_an_answer_that_runs_resumes_its_session_at_once_without_using_a_recovery() {
    let w = Whooper::new();
    let folder = ask_run(&w);
    hanging_claude(&w, 2);
    online(&w, true);
    let log = w.root().join("log");
    let mut ask = start(&w, &["ask", RUN_ID, QUESTION, "--json"], &log);
    wait_for("the answer so far", || {
        folder.join("asks/1.partial.md").exists()
    });
    let out = run(&w, &["ask", RUN_ID, "--resume", "1"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        ends(&mut ask, 30),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert!(args_of(&w, 2).iter().any(|a| a == "--resume=s1"));
    // An answer that is not being answered cannot resume.
    let out = run(&w, &["ask", RUN_ID, "--resume", "1"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("ask 1 is not being answered; it is answered"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A devin whose ACP server's first turn writes "Cut text", has its connection retried, writes
/// "Whole text", and then gives up with Devin's retryable connection error; a resumed session's turn
/// answers "Resumed answer.".
fn dropping_devin(w: &Whooper) {
    let note = |method: &str, params: Value| {
        format!(
            "printf '%s\\n' '{}'",
            json!({"jsonrpc": "2.0", "method": method, "params": params})
        )
    };
    let chunk = |t: &str| {
        note(
            "session/update",
            json!({"sessionId": "s", "update": {"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": t}}}),
        )
    };
    let retry = note(
        "_cognition.ai/connection_retry",
        json!({"attempt": 1, "maxAttempts": 3, "isStreamRetry": false, "sessionId": "s"}),
    );
    w.fake(
        "devin",
        &format!(
            r#"fakes="${{0%/*}}"
if [ "$1" = rm ]; then exit 0; fi
n=$(($(cat "$fakes/calls" 2>/dev/null || echo 0) + 1))
echo "$n" > "$fakes/calls"
reply() {{ printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$1" "$2"; }}
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$fakes/received.$n"
  id=$(printf '%s' "$line" | sed -n 's/^{{"jsonrpc":"2.0","id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply "$id" '{{"protocolVersion":1}}' ;;
    *'"method":"session/new"'*) reply "$id" '{{"sessionId":"acp-1"}}' ;;
    *'"method":"session/load"'*) reply "$id" '{{}}' ;;
    *'"method":"session/set_mode"'*) reply "$id" null ;;
    *'"method":"session/prompt"'*)
      if [ "$n" = 1 ]; then
        {cut}
        {retry}
        {whole}
        printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{{\"code\":-32010,\"message\":\"Connection error, send a message to continue retrying\",\"data\":{{\"cognition.ai/retryable\":true}}}}}}"
      else
        {resumed}
        reply "$id" '{{"stopReason":"end_turn"}}'
      fi ;;
  esac
done"#,
            cut = chunk("Cut text"),
            retry = retry,
            whole = chunk("Whole text"),
            resumed = chunk("Resumed answer."),
        ),
    );
}

#[test]
fn a_devin_turn_that_gives_up_on_the_connection_resumes_once_online_and_a_retried_stream_starts_its_text_over()
 {
    let w = Whooper::new();
    w.set_config("[jobs]\n", "[jobs]\nask = \"devin\"\n");
    w.set_config("[review]\n", &format!("[ask]\n{STALL}\n\n[review]\n"));
    let folder = ask_run(&w);
    dropping_devin(&w);
    online(&w, false);
    let log = w.root().join("log");
    let mut ask = start(&w, &["ask", RUN_ID, QUESTION, "--json"], &log);
    // Offline after the turn gave up: the ask waits, and its text so far is the retried message's
    // alone, not the cut one's with it.
    wait_for("the ask to wait for the connection", || {
        shown_ask(&w)["progress"]["offline"] == true
    });
    let shown = shown_ask(&w);
    assert_eq!(shown["partial"], "Whole text", "{shown}");
    assert_eq!(
        shown["steps"],
        json!([NOTE, "Connection dropped · the agent is trying again"]),
        "{shown}"
    );
    online(&w, true);
    assert_eq!(
        ends(&mut ask, 30),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let received = fs::read_to_string(w.fakes.join("received.2")).unwrap();
    assert!(
        received.contains(r#""method":"session/load""#),
        "{received}"
    );
    assert!(received.contains(r#""sessionId":"acp-1""#), "{received}");
    let record = read_json(&folder.join("asks/1.json"));
    assert_eq!(record["answer"], "Resumed answer.");
}

/// A pull request of sample-org/plain-repo whose repo has a setup script.
fn with_setup(w: &Whooper, body: &str) -> PathBuf {
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(&w.config.parent().unwrap().join("setup.sh"), body);
    item
}

fn only_run(w: &Whooper) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs[0].clone()
}

#[test]
fn a_review_says_its_step_and_the_command_its_setup_waits_on_and_a_stall_offers_stop_which_is_retried()
 {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    let item = with_setup(&w, "sleep 30");
    online(&w, true);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    let status_item = |status: &Value| {
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["group"] == "reviewing")
            .cloned()
    };
    wait_for("the setup step to stall", || {
        w.status()["reviews"][0]["progress"]["stalled_since"].is_string()
    });
    let status = w.status();
    let progress = &status["reviews"][0]["progress"];
    assert_eq!(
        (&progress["phase"], &progress["label"], &progress["command"]),
        (&json!("setup"), &json!("Setup"), &json!("sleep 30")),
        "{progress}"
    );
    let row = status_item(&status).unwrap();
    assert_eq!(row["dot"], "attention", "{row}");
    assert_eq!(row["actions"], json!(["stop", "retry", "park"]), "{row}");
    let words = row["progress_words"].as_str().unwrap();
    assert!(
        words.starts_with("No progress since ") && words.ends_with(" · waiting on sleep 30"),
        "{row}"
    );
    assert!(row["detail"].as_str().unwrap().contains(words), "{row}");
    // A step the watchdog may not restart only warns: one notification, no restart.
    assert_eq!(
        notifications(&w),
        ["Whooper: review stalled | plain-repo#12 · no progress for 0 min · waiting on sleep 30"]
    );
    let run_id = fsx_name(&only_run(&w));
    let out = run(&w, &["stop", &run_id]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("the next round retries it"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(ends(&mut review, 15), Some(130));
    let run_dir = only_run(&w);
    assert_eq!(
        read_json(&run_dir.join("failure.json"))["id"],
        "stopped_by_user"
    );
    assert!(
        fs::read_to_string(run_dir.join("failure.txt"))
            .unwrap()
            .starts_with("you stopped the review")
    );
    // On the recheck list, so the next round retries it, as any failed review.
    assert_eq!(fs::read_dir(w.state.join("rechecks")).unwrap().count(), 1);
    let row = status_item(&w.status());
    assert!(row.is_none(), "{row:?}");
    let failed = w.status()["items"][0].clone();
    assert_eq!(failed["group"], "failed");
    assert!(
        failed["detail"]
            .as_str()
            .unwrap()
            .contains("You stopped the review · retries next round (1 of 3)"),
        "{failed}"
    );
}

#[test]
fn a_step_that_keeps_the_cpu_busy_without_writing_a_file_does_not_stall() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    // A setup that computes for 6 seconds, past twice the stall time, and writes nothing meanwhile, as
    // a long build or test run can: only its CPU time says it works.
    let done = w.root().join("setup-done");
    let item = with_setup(
        &w,
        &format!(
            "while [ $SECONDS -lt 6 ]; do :; done\ntouch '{}'",
            done.display()
        ),
    );
    online(&w, true);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the setup step to start", || {
        w.status()["reviews"][0]["progress"]["phase"] == "setup"
    });
    while !done.exists() {
        let status = w.status();
        let progress = &status["reviews"][0]["progress"];
        if progress["phase"] == "setup" {
            assert!(progress["stalled_since"].is_null(), "{progress}");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(notifications(&w).is_empty(), "{:?}", notifications(&w));
    assert!(ends(&mut review, 60).is_some());
}

fn fsx_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_review_whose_agent_stalls_offline_starts_it_again_once_online_within_its_time_limit() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    let item = with_setup(&w, "exit 0");
    let calls = w.root().join("agent-calls");
    // The first run hangs; the second answers.
    w.fake_claude(&format!(
        "n=$(($(cat '{c}' 2>/dev/null || echo 0) + 1)); echo $n > '{c}'; [ $n -ge 2 ] || exec sleep 60;",
        c = calls.display()
    ));
    online(&w, false);
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the agent to stall offline", || {
        w.status()["reviews"][0]["progress"]["offline"] == true
    });
    let status = w.status();
    assert_eq!(status["reviews"][0]["progress"]["phase"], "agent");
    assert!(
        status["items"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("Offline · will retry when back"),
        "{status}"
    );
    online(&w, true);
    assert_eq!(
        ends(&mut review, 40),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(fs::read_to_string(&calls).unwrap().trim(), "2");
    let progress = read_json(&only_run(&w).join("progress.json"));
    assert_eq!(
        progress["recoveries"][0]["why"], "Connection dropped",
        "{progress}"
    );
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("whooper-review: started the review agent again: connection dropped")
    );
    assert_eq!(notifications(&w).len(), 1, "{:?}", notifications(&w));
}

#[test]
fn rerun_of_a_stalled_review_stops_it_first_and_rerun_of_a_review_at_work_is_refused() {
    let w = Whooper::new();
    w.set_config("[review]\n", &format!("[review]\n{STALL}\n"));
    w.fake_claude("exit 1;");
    let item = with_setup(&w, "sleep 30");
    online(&w, true);
    w.fake(
        "gh",
        &format!("echo {}", read_json(&item)["head_sha"].as_str().unwrap()),
    );
    let log = w.root().join("log");
    let mut review = start(&w, &["review", item.to_str().unwrap()], &log);
    wait_for("the setup to start", || {
        w.status()["reviews"][0]["progress"]["phase"] == "setup"
    });
    let run_id = fsx_name(&only_run(&w));
    let out = run(&w, &["rerun", &run_id]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("the review is still running"));
    wait_for("the setup step to stall", || {
        w.status()["reviews"][0]["progress"]["stalled_since"].is_string()
    });
    let out = run(&w, &["rerun", &run_id]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(ends(&mut review, 15), Some(130));
    assert_eq!(
        read_json(&only_run(&w).join("failure.json"))["id"],
        "stopped_by_user"
    );
}

#[test]
fn a_reviews_transcript_and_stderr_grow_in_its_run_folder_while_it_runs() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // The agent prints a line to each, and notes when it reads both back from the run folder, where
    // the watchdog of a review with several sessions looks for growth.
    w.fake_claude(
        r#"echo '{"type":"system","subtype":"init"}'; echo working >&2;
    i=0; until grep -q init "$WHOOPER_RUN/transcript.jsonl" 2>/dev/null && grep -q working "$WHOOPER_RUN/stderr.log" 2>/dev/null; do i=$((i+1)); [ $i -gt 200 ] && break; /bin/sleep 0.05; done;
    [ $i -le 200 ] && echo seen > "${0%/*}/live";"#,
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        w.fakes.join("live").exists(),
        "the agent never read its output back"
    );
    // Once the run ends, they are the files, not links.
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    for name in ["transcript.jsonl", "stderr.log"] {
        let meta = fs::symlink_metadata(run.join(name)).unwrap();
        assert!(meta.file_type().is_file(), "{name}");
    }
    assert!(
        fs::read_to_string(run.join("transcript.jsonl"))
            .unwrap()
            .contains("\"init\"")
    );
}
