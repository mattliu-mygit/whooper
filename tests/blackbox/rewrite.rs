//! Black-box tests of whooper rewrite-places on a finished review whose places have only a title and a
//! reason, with a fake claude that answers with the file result, the last line of a stream-json
//! transcript, and, while fakes/slow exists, first names a tool call and waits for fakes/go.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

/// A new file of 12 lines, so a place may name any of them.
const PATCH: &str = "diff --git a/app.go b/app.go\nnew file mode 100644\n--- /dev/null\n+++ b/app.go\n@@ -0,0 +1,12 @@\n+l1\n+l2\n+l3\n+l4\n+l5\n+l6\n+l7\n+l8\n+l9\n+l10\n+l11\n+l12\n";

fn old_place(id: &str, start: i64, end: i64) -> Value {
    json!({"id": id, "title": format!("{id} code name"), "reason": format!("{id} can drift."),
           "evidence": {"kind": "read", "detail": "Read app.go."},
           "path": "app.go", "start_line": start, "end_line": end})
}

fn old_places() -> Value {
    json!([
        old_place("p1", 2, 4),
        old_place("p2", 6, 8),
        old_place("p3", 10, 12)
    ])
}

/// Plain words for place id, as the agent writes them.
fn words(id: &str) -> Value {
    json!({"id": id, "title": format!("{id} breaks for users"),
           "context": format!("The {id} part lists runs."), "does": "Before, it did A. Now it does B.",
           "risk": "With 3 runs, the page shows 2.", "check": "At line 3, does it count all runs?"})
}

struct Rewrite {
    w: Whooper,
    run: PathBuf,
}

impl Rewrite {
    fn new() -> Rewrite {
        let w = Whooper::new();
        w.fake(
            "claude",
            r#"fakes="${0%/*}"
printf '%s\n' "$@" > "$fakes/args"
echo $$ > "$fakes/claude.pid"
if [ -e "$fakes/slow" ]; then
  echo '{"type": "assistant", "parent_tool_use_id": null, "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": "'"$WHOOPER_RUN"'/places.patch"}}]}}'
  i=0
  while [ ! -e "$fakes/go" ] && [ $i -lt 3000 ]; do sleep 0.05; i=$((i+1)); done
fi
cat "$fakes/result""#,
        );
        let run = w.finished_run(
            RUN_ID,
            "example-org/example-repo",
            12,
            findings(vec![], "look_first"),
        );
        fs::write(run.join("diff.patch"), PATCH).unwrap();
        fs::write(run.join("places.patch"), PATCH).unwrap();
        fs::write(
            run.join("overview.json"),
            fsx_pretty(&json!({
                "summary": "Lists runs.", "verdict_reason": "One place needs a look.",
                "before_after": [], "places": old_places(),
                "layers": [{"id": "l1", "title": "All", "intent": "The change.", "read_hint": "read",
                            "ranges": [{"path": "app.go", "start_line": 1, "end_line": 12}]}],
                "flow": null, "checked": ["Read app.go."], "not_checked": []})),
        )
        .unwrap();
        Rewrite { w, run }
    }

    /// The agent's answer: text as the run's result.
    fn answer_text(&self, text: &str) {
        fs::write(
            self.w.fakes.join("result"),
            json!({"type": "result", "subtype": "success", "result": text}).to_string() + "\n",
        )
        .unwrap();
    }

    fn answer(&self, places: Value) {
        self.answer_text(&json!({ "places": places }).to_string());
    }

    fn places(&self) -> Value {
        read_json(&self.run.join("overview.json"))["places"].clone()
    }

    fn record(&self) -> Value {
        let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap();
        shown["places_rewrite"].clone()
    }

    fn actions(&self) -> Value {
        let status = self.w.status();
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == RUN_ID)
            .unwrap()["actions"]
            .clone()
    }
}

fn fsx_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

fn out(o: &std::process::Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_rewrite_saves_each_places_new_words_on_its_old_lines_and_keeps_the_old_places() {
    let r = Rewrite::new();
    assert!(
        r.actions()
            .as_array()
            .unwrap()
            .contains(&json!("rewrite-places"))
    );
    // The agent tries to move p1 to other lines and another file, and suggests a comment on p2.
    let mut moved = words("p1");
    moved["path"] = json!("other.go");
    moved["start_line"] = json!(9);
    moved["end_line"] = json!(9);
    moved["evidence"] = json!({"kind": "ran", "detail": "Made up."});
    let mut suggested = words("p2");
    suggested["suggested_comment"] = json!({"body": "Could this count all runs?", "line": 7});
    r.answer(json!([moved, suggested, words("p3")]));

    let printed = r.w.ok(&["rewrite-places", RUN_ID]);
    assert_eq!(printed.trim(), "Rewrote 3 places in plain words.");

    let mut want = Vec::new();
    for (old, new) in
        old_places()
            .as_array()
            .unwrap()
            .iter()
            .zip([words("p1"), words("p2"), words("p3")])
    {
        let mut place = old.clone();
        let fields = place.as_object_mut().unwrap();
        fields.remove("reason");
        for key in ["title", "context", "does", "risk", "check"] {
            fields.insert(key.into(), new[key].clone());
        }
        want.push(place);
    }
    want[1]["suggested_comment"] = json!({"body": "Could this count all runs?", "line": 7});
    assert_eq!(r.places(), json!(want));
    // The rest of the overview is as the review wrote it, and the old places are kept beside it.
    assert_eq!(
        read_json(&r.run.join("overview.json"))["summary"],
        "Lists runs."
    );
    assert_eq!(
        read_json(&r.run.join("overview.places-before-rewrite.json"))["places"],
        old_places()
    );
    let record = r.record();
    assert_eq!(
        (
            &record["status"],
            &record["agent"],
            &record["rewritten"],
            &record["problems"]
        ),
        (&json!("rewritten"), &json!("claude"), &json!(3), &json!([]))
    );
    assert!(record["started_at"].is_string() && record["ended_at"].is_string());
    // The agent got the places and the rules for a place, and runs with an ask's read-only tools.
    let prompt = fs::read_to_string(r.run.join("places-rewrite.prompt.md")).unwrap();
    for want in [
        "\"reason\": \"p2 can drift.\"",
        "places.patch",
        // A Devin run ends without an answer at a shell command its config doesn't allow.
        "run no shell command",
    ] {
        assert!(prompt.contains(want), "{want}");
    }
    let args = fs::read_to_string(r.w.fakes.join("args")).unwrap();
    assert!(
        args.contains("dontAsk") && args.contains("Bash(git *)"),
        "{args}"
    );
    // None of an ask's full access: only the project's settings, no MCP server, and no bypass.
    assert!(
        args.contains("--setting-sources\nproject\n--strict-mcp-config\n")
            && !args.contains("bypassPermissions"),
        "{args}"
    );
    // Its places are plain now, so the list no longer offers the rewrite.
    assert!(
        !r.actions()
            .as_array()
            .unwrap()
            .contains(&json!("rewrite-places"))
    );
}

#[test]
fn a_codex_rewrite_reads_in_the_read_only_sandbox_and_answers_with_its_last_message() {
    let r = Rewrite::new();
    r.w.set_config("[jobs]\n", "[jobs]\nrewrite_places = \"codex\"\n");
    r.w.set_config(
        "[agents.devin]",
        "[agents.codex]\nreview_model = \"review-model-codex\"\n\n[agents.devin]",
    );
    fs::write(
        r.w.fakes.join("last-message"),
        json!({"places": [words("p1"), words("p2"), words("p3")]}).to_string(),
    )
    .unwrap();
    r.w.fake(
        "codex",
        r#"f="${0%/*}"
printf '%s\n' "$@" > "$f/codex-args"
prev=
for arg in "$@"; do [ "$prev" = -o ] && cp "$f/last-message" "$arg"; prev="$arg"; done
echo '{"type":"thread.started","thread_id":"t"}'"#,
    );
    let printed = r.w.ok(&["rewrite-places", RUN_ID]);
    assert_eq!(printed.trim(), "Rewrote 3 places in plain words.");
    assert_eq!(r.places()[0]["title"], "p1 breaks for users");
    assert_eq!(r.record()["agent"], "codex");
    let args = fs::read_to_string(r.w.fakes.join("codex-args")).unwrap();
    assert!(
        args.starts_with("exec\n--json\n-m\nreview-model-codex\n-c\nmodel_reasoning_effort=\"medium\"\n--ephemeral\n--skip-git-repo-check\n--sandbox\nread-only\n--ignore-user-config\n--ignore-rules\n-c\napproval_policy=\"never\"\n-c\nweb_search=\"live\"\n-o\n"),
        "{args}"
    );
    assert!(args.contains("gh and ask-read can't run in it"), "{args}");
}

#[test]
fn a_place_whose_new_words_break_a_rule_keeps_its_old_words_and_says_why() {
    let r = Rewrite::new();
    let mut no_check = words("p1");
    no_check.as_object_mut().unwrap().remove("check");
    let mut far = words("p2");
    far["suggested_comment"] = json!({"body": "Why?", "line": 11});
    // In a fence, with a line before it, as an agent may answer; p3 left out, and a place the review
    // has not.
    r.answer_text(&format!(
        "Here they are:\n```json\n{}\n```",
        json!({"places": [no_check, far, words("p9")]})
    ));

    let printed = r.w.ok(&["rewrite-places", RUN_ID]);
    assert!(
        printed.starts_with("Rewrote 1 of 3 places in plain words. “p1 code name”: kept the old words: it needs does, risk, and check, or a reason"),
        "{printed}"
    );
    let places = r.places();
    assert_eq!(places[0], old_place("p1", 2, 4));
    assert_eq!(places[1]["title"], "p2 breaks for users");
    assert!(places[1].get("suggested_comment").is_none());
    assert_eq!(places[2], old_place("p3", 10, 12));
    let problems: Vec<(Value, Value)> = r.record()["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].clone(), p["reason"].clone()))
        .collect();
    assert_eq!(
        problems,
        [
            (
                json!("p1"),
                json!("kept the old words: it needs does, risk, and check, or a reason")
            ),
            (
                json!("p2"),
                json!(
                    "its suggested comment was left out: its line 11 is outside the place's lines 6–8"
                )
            ),
            (
                json!("p9"),
                json!("the answer names a place the review has not")
            ),
            (
                json!("p3"),
                json!("kept the old words: the answer left this place out")
            ),
        ]
    );
}

#[test]
fn a_rewrite_that_keeps_no_place_or_is_not_json_changes_nothing() {
    let r = Rewrite::new();
    let before = fs::read_to_string(r.run.join("overview.json")).unwrap();
    let mut long = words("p1");
    long["risk"] = json!("a".repeat(1001));
    for (answer, why) in [
        (
            json!({"places": [long]}).to_string(),
            "no rewritten place keeps the rules, so the places are as they were: kept the old words: places[0].risk is longer than 1000 characters; kept the old words: the answer left this place out; kept the old words: the answer left this place out",
        ),
        (
            "I could not do it.".into(),
            "the agent's answer holds no JSON object",
        ),
        ("{\"places\": [}".into(), "the agent's answer is not JSON"),
    ] {
        r.answer_text(&answer);
        let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID]));
        assert_eq!(code, Some(1), "{stderr}");
        assert!(
            stderr.contains(&format!("whooper-rewrite-places: {why}")),
            "{stderr}"
        );
        assert_eq!(
            fs::read_to_string(r.run.join("overview.json")).unwrap(),
            before
        );
        assert!(!r.run.join("overview.places-before-rewrite.json").exists());
        let record = r.record();
        assert_eq!(record["status"], "failed");
        assert!(
            record["error"].as_str().unwrap().starts_with(why),
            "{record}"
        );
    }
}

#[test]
fn a_second_rewrite_keeps_the_places_the_review_wrote() {
    let r = Rewrite::new();
    r.answer(json!([words("p1"), words("p2"), words("p3")]));
    r.w.ok(&["rewrite-places", RUN_ID]);
    let mut again = words("p1");
    again["title"] = json!("p1 again");
    r.answer(json!([again]));
    let printed = r.w.ok(&["rewrite-places", RUN_ID]);
    assert!(printed.starts_with("Rewrote 1 of 3 places"), "{printed}");
    assert_eq!(r.places()[0]["title"], "p1 again");
    assert_eq!(r.places()[1]["title"], "p2 breaks for users");
    assert_eq!(
        read_json(&r.run.join("overview.places-before-rewrite.json"))["places"],
        old_places()
    );
}

#[test]
fn a_rewrite_shows_its_steps_while_it_runs_and_stop_ends_it_with_the_places_as_they_were() {
    let r = Rewrite::new();
    r.answer(json!([words("p1"), words("p2"), words("p3")]));
    fs::write(r.w.fakes.join("slow"), "").unwrap();
    let before = fs::read_to_string(r.run.join("overview.json")).unwrap();
    let child =
        r.w.command(&["rewrite-places", RUN_ID])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn_locked()
            .unwrap();
    wait_for("the step", || {
        r.run.join("places-rewrite.json").exists()
            && r.record()["steps"] == json!(["Reading places.patch"])
    });
    assert_eq!(r.record()["status"], "rewriting");
    // A second rewrite of the same review is refused while the first runs.
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("are already being rewritten by process"),
        "{stderr}"
    );

    assert_eq!(
        r.w.ok(&["rewrite-places", RUN_ID, "--stop"]).trim(),
        "stopped the rewrite; the places are as they were"
    );
    let ended = child.wait_with_output().unwrap();
    assert_eq!(ended.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&ended.stderr).contains("stopped; its places are as they were")
    );
    let record = r.record();
    assert_eq!(record["status"], "stopped");
    assert!(record.get("steps").is_none());
    assert_eq!(
        fs::read_to_string(r.run.join("overview.json")).unwrap(),
        before
    );
    if let Ok(pid) = fs::read_to_string(r.w.fakes.join("claude.pid")) {
        let _ = std::process::Command::new("kill")
            .arg(pid.trim())
            .status_locked();
    }
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID, "--stop"]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("the rewrite is not running; it is stopped"),
        "{stderr}"
    );
}

#[test]
fn several_items_rewrite_each_and_say_which_could_not() {
    let r = Rewrite::new();
    r.answer(json!([words("p1"), words("p2"), words("p3")]));
    // A second review with the same places, and a third with no overview.
    let second = "20310727T020246Z-13";
    let other = r.w.state.join("runs").join(second);
    fs::create_dir_all(&other).unwrap();
    for name in [
        "run.json",
        "findings.json",
        "diff.patch",
        "places.patch",
        "overview.json",
    ] {
        fs::copy(r.run.join(name), other.join(name)).unwrap();
    }
    let bare = "20310727T030246Z-14";
    r.w.finished_run(
        bare,
        "example-org/example-repo",
        14,
        findings(vec![], "look_first"),
    );

    let printed: Value = serde_json::from_str(&r.w.ok(&[
        "rewrite-places",
        "--item",
        RUN_ID,
        "--item",
        second,
        "--item",
        bare,
    ]))
    .unwrap();
    assert_eq!(
        printed,
        json!({"format": 1, "results": [
            {"item": RUN_ID, "result": "Rewrote 3 places in plain words."},
            {"item": second, "result": "Rewrote 3 places in plain words."},
            {"item": bare, "error": format!("whooper-rewrite-places: {bare} has no overview.json Whooper can read")},
        ]})
    );
    assert_eq!(
        read_json(&other.join("overview.json"))["places"][2]["title"],
        "p3 breaks for users"
    );
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", bare])).unwrap();
    assert_eq!(shown["places_rewrite"]["status"], "failed");
}

#[test]
fn a_queued_rewrite_that_is_stopped_never_starts() {
    let r = Rewrite::new();
    r.w.set_config(
        "timeout_minutes = 45",
        "timeout_minutes = 45\nlocal_parallel = 1",
    );
    r.answer(json!([words("p1"), words("p2"), words("p3")]));
    let second = "20310727T020246Z-13";
    let other = r.w.state.join("runs").join(second);
    fs::create_dir_all(&other).unwrap();
    for name in [
        "run.json",
        "findings.json",
        "diff.patch",
        "places.patch",
        "overview.json",
    ] {
        fs::copy(r.run.join(name), other.join(name)).unwrap();
    }
    fs::write(r.w.fakes.join("slow"), "").unwrap();
    let child =
        r.w.command(&["rewrite-places", "--item", RUN_ID, "--item", second])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn_locked()
            .unwrap();
    // One runs at a time, so the second waits, queued.
    wait_for("the first rewrite", || r.record()["status"] == "rewriting");
    let queued = |at: &str| {
        let shown: Value = serde_json::from_str(&r.w.ok(&["show", at])).unwrap();
        shown["places_rewrite"]["status"].clone()
    };
    assert_eq!(queued(second), "queued");
    assert_eq!(
        r.w.ok(&["rewrite-places", second, "--stop"]).trim(),
        "stopped the queued rewrite"
    );
    fs::write(r.w.fakes.join("go"), "").unwrap();
    let printed: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(
        printed["results"],
        json!([
            {"item": RUN_ID, "result": "Rewrote 3 places in plain words."},
            {"item": second, "error": "whooper-rewrite-places: stopped before it started"},
        ])
    );
    assert_eq!(queued(second), "stopped");
    assert_eq!(
        read_json(&other.join("overview.json"))["places"],
        old_places()
    );
}

#[test]
fn a_queued_record_whose_process_is_gone_reads_as_interrupted_and_a_new_rewrite_replaces_it() {
    let r = Rewrite::new();
    r.answer(json!([words("p1"), words("p2"), words("p3")]));
    // This test's process is no whooper rewrite-places.
    fs::write(
        r.run.join("places-rewrite.json"),
        json!({"status": "queued", "pid": std::process::id(), "queued_at": "2031-07-27T01:00:00Z"})
            .to_string(),
    )
    .unwrap();
    assert_eq!(r.record()["status"], "interrupted");
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID, "--stop"]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("the rewrite is not running; it is interrupted"),
        "{stderr}"
    );
    r.w.ok(&["rewrite-places", RUN_ID]);
    assert_eq!(r.record()["status"], "rewritten");
}

#[test]
fn a_review_without_places_or_run_json_is_refused() {
    let r = Rewrite::new();
    let mut overview = read_json(&r.run.join("overview.json"));
    overview["places"] = json!([]);
    fs::write(r.run.join("overview.json"), overview.to_string()).unwrap();
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains(&format!("the overview of {RUN_ID} has no places")),
        "{stderr}"
    );
    fs::remove_file(r.run.join("run.json")).unwrap();
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places", RUN_ID]));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("has no run.json"), "{stderr}");
    let (code, _, stderr) = out(&r.w.run(&["rewrite-places"]));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("usage: whooper rewrite-places"), "{stderr}");
}
