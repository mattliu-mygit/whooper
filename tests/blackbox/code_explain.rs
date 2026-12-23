//! Black-box tests of whooper explain-code on a finished review, with a fake claude that answers with
//! the file result, the last line of a stream-json transcript, and, while fakes/slow exists, first
//! names a tool call and waits for fakes/go.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-14";

const PATCH: &str = "diff --git a/page.ts b/page.ts\n--- a/page.ts\n+++ b/page.ts\n@@ -1,3 +1,4 @@\n export function header(name: string) {\n+  const title = name.trim();\n   return name;\n }\n";

/// The explanation the agent writes.
fn explanation() -> Value {
    json!({
        "does": "Draws the Evaluation page's header from its `name`.",
        "changed": "Trims the name first, so a name with spaces shows without them.",
        "callers": [{"path": "app.ts", "line": 12, "name": "App", "effect": "Shows the trimmed name."}],
        "questions": ["What does an empty name show?", "Does anything else read `title`?"]
    })
}

struct Code {
    w: Whooper,
    run: PathBuf,
}

impl Code {
    fn new() -> Code {
        let w = Whooper::new();
        w.fake(
            "claude",
            r#"fakes="${0%/*}"
printf '%s\n' "$@" > "$fakes/args"
echo run >> "$fakes/runs"
if [ -e "$fakes/slow" ]; then
  echo '{"type": "assistant", "parent_tool_use_id": null, "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": "'"$WHOOPER_RUN"'/github.json"}}]}}'
  i=0
  while [ ! -e "$fakes/go" ] && [ $i -lt 3000 ]; do sleep 0.05; i=$((i+1)); done
fi
cat "$fakes/result""#,
        );
        w.set_config(
            "poll_model = \"poll-model\"",
            "poll_model = \"poll-model\"\nask_model = \"ask-model\"",
        );
        let run = w.finished_run(
            RUN_ID,
            "example-org/example-repo",
            14,
            findings(vec![], "approve_once_ci_passes"),
        );
        fs::write(run.join("diff.patch"), PATCH).unwrap();
        fs::write(
            run.join("github.json"),
            r#"{"title": "Trim names", "body": "Names had spaces."}"#,
        )
        .unwrap();
        fs::write(
            run.join("connections.json"),
            json!({
                "nodes": [
                    {"id": "page.ts:header", "name": "header", "kind": "func", "path": "page.ts", "line": 1, "change": "changed", "lines_changed": 1},
                    {"id": "app.ts:App", "name": "App", "kind": "func", "path": "app.ts", "line": 10, "change": "unchanged", "lines_changed": 0}
                ],
                "edges": [{"from": "app.ts:App", "to": "page.ts:header", "kind": "calls", "found_by": "typescript"}],
                "limits": []
            })
            .to_string(),
        )
        .unwrap();
        Code { w, run }
    }

    fn answer_text(&self, text: &str) {
        fs::write(
            self.w.fakes.join("result"),
            json!({"type": "result", "subtype": "success", "result": text}).to_string() + "\n",
        )
        .unwrap();
    }

    fn records(&self) -> Value {
        let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap();
        shown["code_explains"].clone()
    }

    fn runs(&self) -> usize {
        fs::read_to_string(self.w.fakes.join("runs"))
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }
}

const HEADER: [&str; 7] = [
    "explain-code",
    RUN_ID,
    "--file",
    "page.ts",
    "--name",
    "header",
    "--lines",
];

fn header(lines: &str) -> Vec<&str> {
    let mut args = HEADER.to_vec();
    args.push(lines);
    args
}

fn out(o: &std::process::Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn explain_code_saves_the_explanation_and_shows_the_saved_one_without_the_agent() {
    let c = Code::new();
    assert_eq!(c.records(), json!([]));
    let mut written = explanation();
    written["callers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": "/etc/passwd", "line": 1, "name": "x", "effect": "y"}));
    c.answer_text(&format!("Here:\n```json\n{written}\n```"));

    let printed = c.w.ok(&header("1-4"));
    assert_eq!(
        printed.trim(),
        "Explained header at aaaaaaa. Left out caller 2: its path is not a file of the repository."
    );
    let records = c.records();
    let record = &records[0];
    assert_eq!(record["status"], "explained");
    assert_eq!(record["explanation"], explanation());
    assert_eq!(
        (
            &record["path"],
            &record["name"],
            &record["lines"],
            &record["head"]
        ),
        (
            &json!("page.ts"),
            &json!("header"),
            &json!([1, 4]),
            &json!("a".repeat(40))
        )
    );
    // The agent ran read-only on the ask model, and got the code, the callers Whooper found, the
    // record, and why it has no checkout, with the one command it may run instead.
    let args = fs::read_to_string(c.w.fakes.join("args")).unwrap();
    assert!(
        args.contains("dontAsk") && args.contains("ask-model"),
        "{args}"
    );
    let prompt = fs::read_dir(c.run.join("code-explain"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".prompt.md"))
        .unwrap();
    let prompt = fs::read_to_string(prompt).unwrap();
    for want in [
        "`header` in `page.ts`, lines 1 to 4",
        "App calls it, at app.ts:10 (found by typescript)",
        "github.json: the PR's title",
        "Whooper couldn't check out the head (",
        "ask-read git example-org/example-repo show aaaa",
        "+  const title = name.trim();",
        // A Devin run ends without an answer at a shell command its config doesn't allow.
        "Run no shell command at all",
    ] {
        assert!(prompt.contains(want), "{want}");
    }
    // Asking again shows the saved explanation at once, even for other lines of the same function.
    assert_eq!(c.runs(), 1);
    assert_eq!(
        c.w.ok(&header("2-3")).trim(),
        "Explained header at aaaaaaa before; this is the saved explanation."
    );
    assert_eq!(c.runs(), 1);
    // Another function gets its own record.
    c.w.ok(&[
        "explain-code",
        RUN_ID,
        "--file",
        "page.ts",
        "--name",
        "lines 1–4",
        "--lines",
        "1-4",
    ]);
    assert_eq!(c.runs(), 2);
    assert_eq!(c.records().as_array().unwrap().len(), 2);
}

#[test]
fn explain_code_refuses_a_file_outside_the_diff_and_saves_why_an_answer_breaks_the_rules() {
    let c = Code::new();
    let mut args = HEADER.to_vec();
    args[3] = "other.ts";
    args.push("1-2");
    let (code, _, stderr) = out(&c.w.run(&args));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("whooper-explain-code: other.ts is not a file the review's diff changes"),
        "{stderr}"
    );
    let (code, _, stderr) = out(&c.w.run(&header("4-1")));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("--lines takes <first>-<last>"), "{stderr}");
    assert_eq!(c.runs(), 0);
    for (answer, why) in [
        (
            json!({"changed": "x"}).to_string(),
            "the agent's answer has no `does`",
        ),
        (
            "I could not do it.".into(),
            "the agent's answer holds no JSON object",
        ),
    ] {
        c.answer_text(&answer);
        let (code, _, stderr) = out(&c.w.run(&header("1-4")));
        assert_eq!(code, Some(1), "{stderr}");
        assert!(
            stderr.contains(&format!("whooper-explain-code: {why}")),
            "{stderr}"
        );
        let record = &c.records()[0];
        assert_eq!(record["status"], "failed");
        assert_eq!(record["error"], why);
        assert!(record.get("explanation").is_none());
    }
    // A failed explanation runs again on the next click.
    c.answer_text(&explanation().to_string());
    c.w.ok(&header("1-4"));
    assert_eq!(c.records()[0]["status"], "explained");

    // A test's name is its title, which can run long; a name of two lines is no name.
    let long = format!(
        "Test \"{}\"",
        "gives the point, why, and what to check ".repeat(4)
    );
    let mut args = HEADER.to_vec();
    args[5] = &long;
    args.push("1-4");
    c.w.ok(&args);
    let mut args = HEADER.to_vec();
    args[5] = "header\nsecond";
    args.push("1-4");
    let (code, _, stderr) = out(&c.w.run(&args));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("--name takes one line"), "{stderr}");
}

#[test]
fn explain_code_shows_its_steps_while_it_runs_and_stop_keeps_no_explanation() {
    let c = Code::new();
    c.answer_text(&explanation().to_string());
    fs::write(c.w.fakes.join("slow"), "").unwrap();
    let log = c.w.fakes.join("explain.log");
    let mut child = c.w.start(&header("1-4"), &log);
    wait_for("the step", || {
        c.records()[0]["steps"] == json!(["Reading github.json"])
    });
    assert_eq!(c.records()[0]["status"], "explaining");
    let (code, _, stderr) = out(&c.w.run(&header("1-4")));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("header is already being explained, by process"),
        "{stderr}"
    );
    let mut stop = HEADER[..6].to_vec();
    stop.push("--stop");
    assert_eq!(
        c.w.ok(&stop).trim(),
        "stopped the explanation; nothing was saved"
    );
    assert_eq!(ends(&mut child, 10), Some(1));
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("whooper-explain-code: stopped; no explanation was saved")
    );
    let record = &c.records()[0];
    assert_eq!(record["status"], "stopped");
    assert!(record.get("steps").is_none() && record.get("explanation").is_none());
    fs::write(c.w.fakes.join("go"), "").unwrap();
    let (code, _, stderr) = out(&c.w.run(&stop));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("the explanation is not running; it is stopped"),
        "{stderr}"
    );
}
