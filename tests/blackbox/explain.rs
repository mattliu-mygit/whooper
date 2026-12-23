//! Black-box tests of whooper explain on a finished review whose overview has only the summary that
//! reviews wrote before the explainer, with a
//! fake claude that answers with the file result, the last line of a stream-json transcript, and,
//! while fakes/slow exists, first names a tool call and waits for fakes/go.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

const PATCH: &str = "diff --git a/app.go b/app.go\nnew file mode 100644\n--- /dev/null\n+++ b/app.go\n@@ -0,0 +1,3 @@\n+l1\n+l2\n+l3\n";

fn term(term: &str) -> Value {
    json!({"term": term, "definition": format!("What {term} means here.")})
}

/// The explainer the agent writes, with one design decision and two terms.
fn explainer() -> Value {
    json!({
        "point": "Lets a researcher keep the runs page's filters as a saved view.",
        "why": "A researcher comparing two model runs sets six filters every morning and loses them.",
        "what": "Lets someone on the runs page save their filters as a saved view, a named copy of them.",
        "before": "Before this PR, closing the tab lost all six filters.",
        "now": "Now a saved view named Nightly brings them back.",
        "how": "`SaveView` in `app.go` writes the filters as one row.",
        "code": [{"name": "SaveView", "path": "app.go", "line": 2}],
        "decisions": [{"choice": "Stores the filters as one JSON column.", "alternative": "A row per filter.",
                       "tradeoff": "One read loads a view, but no query can search the filters.", "inferred": true}],
        "how_it_fits": "The bottom PR of three in the runs service.",
        "glossary": [term("saved view"), term("Case")]
    })
}

struct Explain {
    w: Whooper,
    run: PathBuf,
}

impl Explain {
    fn new() -> Explain {
        let w = Whooper::new();
        w.fake(
            "claude",
            r#"fakes="${0%/*}"
printf '%s\n' "$@" > "$fakes/args"
if [ -e "$fakes/slow" ]; then
  echo '{"type": "assistant", "parent_tool_use_id": null, "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": "'"$WHOOPER_RUN"'/github.json"}}]}}'
  i=0
  while [ ! -e "$fakes/go" ] && [ $i -lt 3000 ]; do sleep 0.05; i=$((i+1)); done
fi
cat "$fakes/result""#,
        );
        let run = w.finished_run(
            RUN_ID,
            "example-org/example-repo",
            12,
            findings(vec![], "approve_once_ci_passes"),
        );
        fs::write(run.join("diff.patch"), PATCH).unwrap();
        fs::write(
            run.join("github.json"),
            r#"{"title": "Save views", "body": "Adds saved views."}"#,
        )
        .unwrap();
        fs::write(
            run.join("overview.json"),
            serde_json::to_string_pretty(&json!({
                "summary": "Adds a table.", "verdict_reason": "Nothing needs the author.",
                "before_after": [], "places": [],
                "layers": [{"id": "l1", "title": "All", "intent": "The change.", "read_hint": "read",
                            "ranges": [{"path": "app.go", "start_line": 1, "end_line": 3}]}],
                "flow": null, "checked": ["Read app.go."], "not_checked": []}))
            .unwrap(),
        )
        .unwrap();
        Explain { w, run }
    }

    fn answer_text(&self, text: &str) {
        fs::write(
            self.w.fakes.join("result"),
            json!({"type": "result", "subtype": "success", "result": text}).to_string() + "\n",
        )
        .unwrap();
    }

    fn overview(&self) -> Value {
        read_json(&self.run.join("overview.json"))
    }

    fn record(&self) -> Value {
        let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap();
        shown["explain"].clone()
    }
}

fn out(o: &std::process::Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn explain_saves_the_explainer_in_the_overview_and_leaves_out_each_term_that_breaks_a_rule() {
    let e = Explain::new();
    assert_eq!(e.record(), Value::Null);
    let mut written = explainer();
    let list = written["glossary"].as_array_mut().unwrap();
    list.push(term("Saved View"));
    list.push(json!({"term": "Keeper"}));
    // In a fence, with a line before it, as an agent may answer.
    e.answer_text(&format!(
        "Here it is:\n```json\n{}\n```",
        json!({ "explainer": written })
    ));

    let printed = e.w.ok(&["explain", RUN_ID]);
    assert_eq!(
        printed.trim(),
        "Wrote About this PR, with 1 design decision and 2 terms. Left out glossary term “Saved View”: an earlier term names it too; glossary term “Keeper”: explainer.glossary[3] lacks definition."
    );
    let overview = e.overview();
    assert_eq!(overview["explainer"], explainer());
    // The rest of the overview is as the review wrote it.
    assert_eq!(overview["summary"], "Adds a table.");
    let record = e.record();
    assert_eq!(
        (&record["status"], &record["agent"]),
        (&json!("explained"), &json!("claude"))
    );
    assert_eq!(record["problems"].as_array().unwrap().len(), 2, "{record}");
    // The agent got the explainer's rules, the record, and the command that checks out the PR's head.
    let prompt = fs::read_to_string(e.run.join("explain.prompt.md")).unwrap();
    for want in [
        "`glossary`",
        "`decisions`",
        "`alternative`",
        "github.json: the PR's title, body",
        "ask-read pr example-org/example-repo 12`",
    ] {
        assert!(prompt.contains(want), "{want}");
    }
    // It runs with an ask's read-only tools, not an ask's full access.
    let args = fs::read_to_string(e.w.fakes.join("args")).unwrap();
    assert!(
        args.contains("dontAsk") && !args.contains("bypassPermissions"),
        "{args}"
    );
    // A second explanation replaces the first.
    let mut again = explainer();
    again["what"] = json!("Says it again.");
    e.answer_text(&json!({ "explainer": again }).to_string());
    assert_eq!(
        e.w.ok(&["explain", RUN_ID]).trim(),
        "Wrote About this PR, with 1 design decision and 2 terms."
    );
    assert_eq!(e.overview()["explainer"]["what"], "Says it again.");
}

#[test]
fn an_explainer_without_point_or_what_or_json_changes_nothing() {
    let e = Explain::new();
    let before = fs::read_to_string(e.run.join("overview.json")).unwrap();
    let mut no_what = explainer();
    no_what.as_object_mut().unwrap().remove("what");
    no_what.as_object_mut().unwrap().remove("point");
    for (answer, why) in [
        (
            json!({ "explainer": no_what }).to_string(),
            "the explainer breaks a rule, so the walkthrough is as it was: explainer: explainer lacks point and what",
        ),
        (
            json!({ "places": [] }).to_string(),
            "the agent's answer has no explainer",
        ),
        (
            "I could not do it.".into(),
            "the agent's answer holds no JSON object",
        ),
    ] {
        e.answer_text(&answer);
        let (code, _, stderr) = out(&e.w.run(&["explain", RUN_ID]));
        assert_eq!(code, Some(1), "{stderr}");
        assert!(
            stderr.contains(&format!("whooper-explain: {why}")),
            "{stderr}"
        );
        assert_eq!(
            fs::read_to_string(e.run.join("overview.json")).unwrap(),
            before
        );
        let record = e.record();
        assert_eq!(record["status"], "failed");
        assert_eq!(record["error"], why);
    }
    let (code, _, stderr) = out(&e.w.run(&["explain"]));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("usage: whooper explain"), "{stderr}");
}

#[test]
fn explain_shows_its_steps_while_it_runs_and_stop_ends_it_with_the_walkthrough_as_it_was() {
    let e = Explain::new();
    e.answer_text(&json!({ "explainer": explainer() }).to_string());
    fs::write(e.w.fakes.join("slow"), "").unwrap();
    let before = fs::read_to_string(e.run.join("overview.json")).unwrap();
    let log = e.w.fakes.join("explain.log");
    let mut child = e.w.start(&["explain", RUN_ID], &log);
    wait_for("the step", || {
        e.run.join("explain.json").exists() && e.record()["steps"] == json!(["Reading github.json"])
    });
    assert_eq!(e.record()["status"], "explaining");
    let (code, _, stderr) = out(&e.w.run(&["explain", RUN_ID]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains(&format!("{RUN_ID} is already being explained by process")),
        "{stderr}"
    );
    assert_eq!(
        e.w.ok(&["explain", RUN_ID, "--stop"]).trim(),
        "stopped the explanation; the walkthrough is as it was"
    );
    assert_eq!(ends(&mut child, 10), Some(1));
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("whooper-explain: stopped; its walkthrough is as it was")
    );
    let record = e.record();
    assert_eq!(record["status"], "stopped");
    assert!(record.get("steps").is_none());
    assert_eq!(
        fs::read_to_string(e.run.join("overview.json")).unwrap(),
        before
    );
    fs::write(e.w.fakes.join("go"), "").unwrap();
    let (code, _, stderr) = out(&e.w.run(&["explain", RUN_ID, "--stop"]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("the explanation is not running; it is stopped"),
        "{stderr}"
    );
}

#[test]
fn a_devin_explanation_refuses_a_command_its_rules_dont_allow_and_goes_on() {
    let e = Explain::new();
    e.w.set_config("[jobs]\n", "[jobs]\nrewrite_places = \"devin\"\n");
    // A command its rules allow, one they leave to an approval no one gives, and git, which they deny.
    e.w.fake_devin_print(
        &["gh pr view 12", "ls /usr", "git log -1"],
        &json!({ "explainer": explainer() }).to_string(),
    );

    let printed = e.w.ok(&["explain", RUN_ID]);
    assert!(printed.starts_with("Wrote About this PR"), "{printed}");
    assert_eq!(e.overview()["explainer"], explainer());
    assert_eq!(e.record()["agent"], "devin");
    let calls = fs::read_to_string(e.w.fakes.join("calls")).unwrap();
    assert_eq!(
        calls,
        "gh pr view 12: ran\n\
         ls /usr: refused: This run allows only the commands its prompt names, so this call is refused. Skip it and continue.\n\
         git log -1: refused: The command `git log -1` is not allowed in this run: Exec(git). Skip it and continue.\n"
    );
    // It may run no more than before: none of the user's allow rules, and git and every Slack tool
    // still denied.
    let config = read_json(&e.w.fakes.join("config.json"));
    let deny = config["permissions"]["deny"].to_string();
    for rule in ["Exec(git)", "mcp__slack__*", "mcp__slack-remote__*"] {
        assert!(deny.contains(rule), "no {rule} in {deny}");
    }
    let allow = config["permissions"]["allow"].as_array().unwrap();
    assert_eq!(allow.len(), 6, "{allow:?}");
}
