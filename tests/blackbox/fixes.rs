//! Black-box tests of whooper fixes on a finished review of sample-org/plain-repo#12, with a fake
//! claude that, as the fix agent, commits fixes in its working directory and writes
//! .whooper-fixes/fixes.json there.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

/// A finished review whose head changes a.txt to eight lines, with five comments on it, each included:
/// 1 and 3 nits, 2 a bug, 4 a question, 5 a design change; returns the Whooper and the run folder.
fn review() -> (Whooper, PathBuf) {
    let w = Whooper::new();
    let lines = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    let (_, base) = w.pull_request(&[("a.txt", "one\n")], &[("a.txt", lines)]);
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
    let finding = |id: &str, line: i64, kind: &str| {
        json!({"id": id, "path": "a.txt", "line": line, "side": "RIGHT", "title": format!("Line {line}"),
               "draft": format!("Line {line} is wrong."), "kind": kind})
    };
    fs::write(
        run.join("findings.json"),
        json!({"status": "reviewed", "skip_reason": "",
               "approval": {"verdict": "look_first", "reason": "Bugs."},
               "findings": [finding("1", 1, "nit"), finding("2", 8, "caller_visible_bug"),
                            finding("3", 2, "nit"), finding("4", 3, "question"),
                            finding("5", 4, "other")]})
        .to_string(),
    )
    .unwrap();
    let included: serde_json::Map<String, Value> = ["1", "2", "3", "4", "5"]
        .iter()
        .map(|id| (id.to_string(), json!({"included": true})))
        .collect();
    fs::write(
        run.join("drafts.json"),
        json!({"event": "COMMENT", "message": "", "findings": included}).to_string(),
    )
    .unwrap();
    for name in ["log.md", "github.json", "diff.patch", "prompt.md"] {
        fs::write(run.join(name), "").unwrap();
    }
    // On its first ask: fixes 1 on line 1, 2 on line 8, and 3 on line 2, beside 1's fix, so 3's patch
    // needs 1's; declines 5; lists a comment it was not asked about and an entry that breaks the
    // schema. Later asks change nothing.
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
pwd >> "$fakes/cwds"
if [ ! -f .whooper-fixes/fixes.json ]; then
  fix() { perl -pi -e "s/^$1\$/$2/" a.txt; git -c user.name=t -c user.email=t@example.com commit -qam "Fix: $1"; git rev-parse HEAD; }
  c1=$(fix one ONE); c2=$(fix eight EIGHT); c3=$(fix two TWO)
  mkdir -p .whooper-fixes
  cat > .whooper-fixes/fixes.json <<EOF
[{"comment": "1", "status": "fixed", "reason": "Capitalized it.", "commit": "$c1", "tests_run": ["make test: passed"]},
 {"comment": "2", "status": "fixed", "reason": "Capitalized it.", "commit": "$c2", "tests_run": []},
 {"comment": "3", "status": "fixed", "reason": "Capitalized it.", "commit": "$c3"},
 {"comment": "5", "status": "declined", "reason": "needs a schema change"},
 {"comment": "9", "status": "declined", "reason": "not asked"},
 {"comment": "1", "status": "fixed", "reason": "no commit"}]
EOF
fi
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Fixed 3.""#,
    );
    (w, run)
}

/// Ask n's record once it has its answer.
fn answered(run: &std::path::Path, n: u64) -> Value {
    let path = run.join(format!("asks/{n}.json"));
    let mut record = Value::Null;
    wait_for(&format!("ask {n}'s answer"), || {
        record = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        record["status"] == "answered"
    });
    record
}

#[test]
fn fixes_are_saved_as_patches_under_their_comments() {
    let (w, run) = review();
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    assert_eq!(started["fixes"], 1);
    // The question has no fix to make.
    assert_eq!(started["comments"], 4);
    let record = answered(&run, started["ask"].as_u64().unwrap());
    assert_eq!(record["fixes"], 1);
    assert_eq!(record["swarm"]["title"], "Fixes");
    assert_eq!(record["swarm"]["timeout_minutes"], 30.0);
    let question = record["question"].as_str().unwrap();
    assert!(question.starts_with("Fixes: make the fix"), "{question}");
    assert!(
        question.contains("- 2 at a.txt:8 (issue):\n  Line 8 is wrong."),
        "{question}"
    );
    assert!(!question.contains("- 4 at"), "{question}");

    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    let fixes = &shown["fixes"];
    assert_eq!(fixes["jobs"][0]["status"], "done", "{fixes}");
    assert_eq!(
        fixes["jobs"][0]["dropped"].as_array().unwrap().len(),
        2,
        "{fixes}"
    );
    let comments = &fixes["comments"];
    for id in ["1", "2"] {
        assert_eq!(comments[id]["status"], "fixed");
        assert_eq!(comments[id]["applies_alone"], true, "{id}");
        assert_eq!(comments[id]["included"], true, "{id}");
        assert!(
            comments[id]["patch"]
                .as_str()
                .unwrap()
                .contains("Subject: [PATCH] Fix:")
        );
    }
    assert!(comments["1"]["patch"].as_str().unwrap().contains("+ONE"));
    assert_eq!(comments["1"]["tests_run"], json!(["make test: passed"]));
    // 3's patch needs 1's, so it starts left out.
    assert_eq!(comments["3"]["applies_alone"], false);
    assert_eq!(comments["3"]["depends_on"], json!(["1"]));
    assert_eq!(comments["3"]["included"], false);
    assert_eq!(comments["5"]["status"], "declined");
    assert_eq!(comments["5"]["reason"], "needs a schema change");
    assert_eq!(comments["5"]["patch"], Value::Null);
    assert!(comments.get("4").is_none() && comments.get("9").is_none());

    // The user leaves 2's fix out.
    w.ok(&["draft", RUN_ID, "leave-out-fix", "2"]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["2"]["included"], false);
}

#[test]
fn generating_again_asks_the_same_conversation_about_comments_without_a_fix() {
    let (w, run) = review();
    let first: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = first["ask"].as_u64().unwrap();
    answered(&run, n);
    // The user changes 1's text, so its fix no longer matches it.
    w.ok(&["draft", RUN_ID, "text", "1", "Line 1 should shout."]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["1"]["stale"], true);
    assert_eq!(shown["fixes"]["comments"]["1"]["included"], false);

    let again: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    assert_eq!(again["fixes"], 2);
    let record = answered(&run, again["ask"].as_u64().unwrap());
    assert_eq!(record["thread"], n);
    let question = record["question"].as_str().unwrap();
    assert!(question.starts_with("Fixes again:"), "{question}");
    assert!(
        question.contains("- 1 at a.txt:1 (nit):\n  Line 1 should shout."),
        "{question}"
    );
    assert!(question.contains("- 5 at"), "{question}");
    assert!(
        !question.contains("- 2 at") && !question.contains("- 3 at"),
        "{question}"
    );
    // Both asks worked in the conversation's one folder, whose commits the second still has.
    let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    let cwds: Vec<&str> = cwds.lines().collect();
    assert_eq!(cwds.len(), 2);
    assert_eq!(cwds[0], cwds[1]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["jobs"][1]["status"], "done");
    assert_eq!(shown["fixes"]["comments"]["2"]["generation"], 2);
}

#[test]
fn fixes_refuses_a_review_with_nothing_to_fix_and_one_submitted() {
    let (w, run) = review();
    fs::write(
        run.join("drafts.json"),
        json!({"event": "COMMENT", "message": "", "findings": {"4": {"included": true}}})
            .to_string(),
    )
    .unwrap();
    let out = w.run(&["fixes", RUN_ID]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no included comment needs a fix"));
    fs::write(run.join("submit.json"), "{}").unwrap();
    let out = w.run(&["fixes", RUN_ID]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("the review was submitted"));
    assert!(!run.join("fixes").exists());
}
