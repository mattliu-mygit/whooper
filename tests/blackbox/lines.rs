//! Black-box tests of whooper show --file, which prints lines of a review's changed file at its head or
//! merge base from the git objects of the repo's clone, for the page's Show more lines.

use std::fs;
use std::process::Output;

use crate::common::*;
use serde_json::{Value, json};

const RUN: &str = "20310727T010246Z-12";

/// A finished review of PR 12, whose clone and diff.patch are real: app.go's line 15 changes, old.txt
/// is renamed to new.txt with a change, and data.bin, a binary file, changes. Returns the Whooper, the
/// head commit, and the merge base.
fn review() -> (Whooper, String, String) {
    let w = Whooper::new();
    let lines = |word: &str| {
        (1..=30)
            .map(|n| {
                if n == 15 {
                    format!("{word} 15\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>()
    };
    let (base_app, head_app) = (lines("old"), lines("new"));
    let notes = "a\nb\nc\nd\ne\n";
    let (_, merge_base) = w.pull_request(
        &[
            ("app.go", &base_app),
            ("old.txt", notes),
            ("data.bin", "\0one"),
        ],
        &[("app.go", &head_app), ("data.bin", "\0two")],
    );
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "pr-12"]);
    w.git(&origin, &["mv", "old.txt", "new.txt"]);
    fs::write(origin.join("new.txt"), "a\nb\nc\nd\nE\n").unwrap();
    w.git(&origin, &["commit", "--quiet", "--all", "-m", "rename"]);
    let head = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    w.git(&clone, &["fetch", "--quiet", "origin", "pr-12"]);
    let run = w.finished_run(
        RUN,
        "sample-org/plain-repo",
        12,
        findings(vec![], "approve"),
    );
    let mut item = read_json(&run.join("run.json"));
    item["head_sha"] = json!(head);
    item["merge_base"] = json!(merge_base);
    fs::write(run.join("run.json"), item.to_string()).unwrap();
    let patch = w.git(&origin, &["diff", "--find-renames", &merge_base, &head]);
    fs::write(run.join("diff.patch"), patch + "\n").unwrap();
    (w, head, merge_base)
}

fn lines(w: &Whooper, args: &[&str]) -> Value {
    let mut all = vec!["show", RUN];
    all.extend_from_slice(args);
    serde_json::from_str(&w.ok(&all)).unwrap()
}

fn refusal(w: &Whooper, args: &[&str]) -> String {
    let mut all = vec!["show", RUN];
    all.extend_from_slice(args);
    let out: Output = w.run(&all);
    assert_eq!(out.status.code(), Some(1), "{all:?} succeeded");
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

#[test]
fn show_file_prints_a_range_of_lines_at_the_head_or_the_merge_base() {
    let (w, head, merge_base) = review();
    assert_eq!(
        lines(&w, &["--file", "app.go", "--lines", "14-16"]),
        json!({"path": "app.go", "side": "head", "commit": head, "start": 14, "end": 16, "total": 30,
            "lines": ["line 14", "new 15", "line 16"]})
    );
    assert_eq!(
        lines(
            &w,
            &["--file", "app.go", "--side", "base", "--lines", "15-15"]
        ),
        json!({"path": "app.go", "side": "base", "commit": merge_base, "start": 15, "end": 15, "total": 30,
            "lines": ["old 15"]})
    );
    // Past the end it prints what the file has, and nothing from beyond it.
    let tail = lines(&w, &["--file", "app.go", "--lines", "29-60"]);
    assert_eq!(
        (tail["end"].clone(), tail["lines"].clone()),
        (json!(30), json!(["line 29", "line 30"]))
    );
    let beyond = lines(&w, &["--file", "app.go", "--lines", "31-40"]);
    assert_eq!(
        (beyond["lines"].clone(), beyond["total"].clone()),
        (json!([]), json!(30))
    );
    // Without --lines, the whole file.
    assert_eq!(
        lines(&w, &["--file", "new.txt"])["lines"],
        json!(["a", "b", "c", "d", "E"])
    );
    // A renamed file goes by its old path at the merge base and its new one at the head.
    assert_eq!(
        lines(
            &w,
            &["--file", "old.txt", "--side", "base", "--lines", "5-5"]
        )["lines"],
        json!(["e"])
    );
    assert!(
        refusal(&w, &["--file", "old.txt"])
            .contains("old.txt is not a file the review's diff changes, at its head")
    );
}

#[test]
fn show_file_refuses_paths_outside_the_diff_bad_ranges_and_binary_files() {
    let (w, _, _) = review();
    for path in [
        "../../etc/passwd",
        "/etc/passwd",
        "./app.go",
        "app.go/../app.go",
        "README.md",
    ] {
        let said = refusal(&w, &["--file", path]);
        assert!(
            said.contains("is not a file the review's diff changes"),
            "{path}: {said}"
        );
    }
    for range in ["0-3", "5-2", "3", "a-b", "-3"] {
        let said = refusal(&w, &["--file", "app.go", &format!("--lines={range}")]);
        assert!(
            said.contains("--lines takes <first>-<last>"),
            "{range}: {said}"
        );
    }
    assert!(refusal(&w, &["--file", "data.bin"]).contains("data.bin at "));
    assert!(refusal(&w, &["--file", "data.bin"]).ends_with("is a binary file"));
    assert!(refusal(&w, &["--file", "app.go", "--asks"]).starts_with(
        "usage: whooper show <run-id> [--asks [--chat <id> [--before <seq>]] [--limit <n>] | --activity | --versions | --diff <parts> | --image <n> | --capture"
    ));
}

#[test]
fn show_file_says_why_it_cant_load_lines_of_an_old_or_pruned_review() {
    let (w, _, _) = review();
    let run_json = w.state.join("runs").join(RUN).join("run.json");
    let item = read_json(&run_json);
    // A commit the clone no longer has, as after a gc of a review's refs.
    let mut pruned = item.clone();
    pruned["head_sha"] = json!("c".repeat(40));
    fs::write(&run_json, pruned.to_string()).unwrap();
    assert_eq!(
        refusal(&w, &["--file", "app.go", "--lines", "1-3"]),
        "whooper-show: can't load more lines: commit cccccccccccc is not in the local copy of sample-org/plain-repo"
    );
    // A review from before run.json named its merge base.
    let mut old = item.clone();
    old.as_object_mut().unwrap().remove("merge_base");
    fs::write(&run_json, old.to_string()).unwrap();
    assert_eq!(
        refusal(&w, &["--file", "app.go", "--side", "base"]),
        "whooper-show: can't load more lines: the review saved no base commit"
    );
    // No clone at all.
    fs::write(&run_json, item.to_string()).unwrap();
    fs::remove_dir_all(w.root().join("cache/whooper/repos")).unwrap();
    assert!(
        refusal(&w, &["--file", "app.go"])
            .contains("is not in the local copy of sample-org/plain-repo")
    );
    assert!(
        refusal(&w, &["--file", "app.go"])
            .starts_with("whooper-show: can't load more lines: commit")
    );
    // An unknown run.
    let out = w.run(&["show", "20310727T010246Z-99", "--file", "app.go"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("no run 20310727T010246Z-99"));
}
