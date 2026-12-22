//! Black-box tests of a review's activity.jsonl, its steps and their lines (src/activity.rs), and of
//! whooper show's list of them while the review runs and after.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::Value;

/// What the fake Claude prints before its result: a Read of diff.patch, as stream-json says it.
const READ_DIFF: &str = r#"echo '{"type": "assistant", "parent_tool_use_id": null, "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": "'"$WHOOPER_RUN"'/diff.patch"}}]}}';"#;

fn entries(run: &std::path::Path) -> Vec<Value> {
    fs::read_to_string(run.join("activity.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn shown_steps(w: &Whooper, run_id: &str, args: &[&str]) -> Vec<Value> {
    let out = w.run(&[&["show", run_id], args].concat());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let shown: Value = serde_json::from_slice(&out.stdout).unwrap();
    shown["activity"].as_array().unwrap().clone()
}

fn step<'a>(steps: &'a [Value], name: &str) -> &'a Value {
    steps
        .iter()
        .find(|s| s["step"] == name)
        .unwrap_or_else(|| panic!("no step {name} in {steps:?}"))
}

#[test]
fn a_review_logs_a_start_and_an_end_for_each_step_it_ran_and_a_line_per_tool_call() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude(READ_DIFF);
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let entries = entries(&run);
    let events = |event: &str| -> Vec<String> {
        entries
            .iter()
            .filter(|e| e["event"] == event)
            .map(|e| e["step"].as_str().unwrap().to_string())
            .collect()
    };
    let (started, mut ended) = (events("start"), events("end"));
    for name in ["fetch", "prepare", "agent", "cleanup"] {
        assert!(started.contains(&name.to_string()), "{entries:?}");
    }
    let mut sorted = started.clone();
    sorted.sort();
    ended.sort();
    assert_eq!(sorted, ended, "{entries:?}");
    assert!(events("fail").is_empty(), "{entries:?}");
    // The repo has no setup script.
    assert_eq!(events("skip").first().map(String::as_str), Some("setup"));
    let agent_end = entries
        .iter()
        .find(|e| e["step"] == "agent" && e["event"] == "end")
        .unwrap();
    assert_eq!(agent_end["summary"], "0 findings");
    let lines: Vec<&Value> = entries.iter().filter(|e| e.get("line").is_some()).collect();
    assert_eq!(lines.len(), 1, "{entries:?}");
    assert_eq!(
        (&lines[0]["step"], &lines[0]["line"]),
        (&Value::from("agent"), &Value::from("Reading diff.patch"))
    );
    // whooper show of the ended review leaves its steps to --activity, which lists each step done.
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_slice(&w.run(&["show", run_id]).stdout).unwrap();
    assert!(shown.get("activity").is_none() && shown.get("setup_tail").is_none());
    let steps = shown_steps(&w, run_id, &["--activity"]);
    assert_eq!(step(&steps, "agent")["status"], "done");
    assert_eq!(step(&steps, "setup")["status"], "skipped");
    assert_eq!(step(&steps, "fetch")["label"], "Fetching");
    // A cleanup whose end was lost as the process exited is done, not failed: the review ended well.
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(run.join("activity.jsonl"))
        .unwrap();
    std::io::Write::write_all(
        &mut file,
        b"{\"at\": 1, \"step\": \"cleanup\", \"event\": \"start\"}\n",
    )
    .unwrap();
    let steps = shown_steps(&w, run_id, &["--activity"]);
    assert_eq!(step(&steps, "cleanup")["status"], "done", "{steps:?}");
}

#[test]
fn whooper_show_of_a_review_held_in_its_agent_step_lists_that_step_running() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let go = w.fakes.join("go");
    w.fake_claude(&format!(
        "{READ_DIFF} until [ -e '{}' ]; do /bin/sleep 0.05; done;",
        go.display()
    ));
    let log = fs::File::create(w.root().join("log")).unwrap();
    let mut review = Started::spawn(
        w.command(&["review", item.to_str().unwrap()])
            .stdout(log.try_clone().unwrap())
            .stderr(log),
    );
    let runs = w.state.join("runs");
    wait_for("the agent's tool call in activity.jsonl", || {
        fs::read_dir(&runs)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                entries(&e.path())
                    .iter()
                    .any(|l| l["line"] == "Reading diff.patch")
            })
    });
    let run_id = fs::read_dir(&runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name();
    let run_id = run_id.to_str().unwrap();
    for args in [&[][..], &["--activity"][..]] {
        let steps = shown_steps(&w, run_id, args);
        assert_eq!(step(&steps, "fetch")["status"], "done", "{steps:?}");
        let agent = step(&steps, "agent");
        assert_eq!(agent["status"], "running", "{agent}");
        assert!(agent["ended_at"].is_null() && agent["started_at"].is_i64());
        assert_eq!(agent["lines"][0]["line"], "Reading diff.patch");
    }
    fs::write(&go, "").unwrap();
    assert_eq!(ends(&mut review, 60), Some(0));
    assert_eq!(
        step(&shown_steps(&w, run_id, &["--activity"]), "agent")["status"],
        "done"
    );
}
