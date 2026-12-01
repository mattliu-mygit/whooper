//! Black-box tests of a review's stack (src/stack.rs), which the walkthrough's stack map draws: a
//! review saves stack.json, the PRs below its PR down to the trunk and those built on it, and names it
//! in the prompt; whooper show gives it to the page; a sync reads it again for each review in a stack,
//! one read per stack; and a read stops at 40 PRs. gh is common.rs's fake_github.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use serde_json::{Value, json};

const REPO: &str = "example-org/example-repo";

/// Each PR of the stack saved in run, by number, bottom first.
fn saved(run: &Path) -> Vec<i64> {
    read_json(&run.join("stack.json"))["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["pr"].as_i64().unwrap())
        .collect()
}

/// The lookups by number fake_github answered, as "a<i>:<n>" for a request's read of PR n.
fn number_lookups(w: &Whooper) -> Vec<i64> {
    let log = fs::read_to_string(w.fakes.join("github/reads.log")).unwrap_or_default();
    let re = regex::Regex::new(
        r"(?m)^  a[0-9]+: repository\([^)]*\) \{ pullRequest\(number: ([0-9]+)\)",
    )
    .unwrap();
    re.captures_iter(&log)
        .map(|c| c[1].parse().unwrap())
        .collect()
}

#[test]
fn a_review_saves_its_whole_stack_names_it_in_the_prompt_and_show_gives_it_to_the_page() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    fake_github(&w);
    // 10 on main, 11 on 10, 12 (the review's) on 11, 13 on 12, 14 on 13; 20 is on 11 beside 12, so
    // it neither builds on 12 nor lies under it; 9 merged.
    github(
        &w,
        "sample-org/plain-repo",
        &[
            open(10, "s/10", "main"),
            open(11, "s/11", "s/10"),
            open(12, "pr-12", "s/11"),
            open(13, "s/13", "pr-12"),
            open(14, "s/14", "s/13"),
            open(20, "s/20", "s/11"),
            Pr {
                number: 9,
                head: "s/9",
                base: "main",
                state: "MERGED",
                body: "",
            },
        ],
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(saved(&run), vec![10, 11, 12, 13, 14]);
    let stack = read_json(&run.join("stack.json"));
    assert_eq!(
        stack["prs"][2],
        json!({"pr": 12, "title": "Change 12", "state": "open", "draft": false,
               "base_ref": "s/11", "head_ref": "pr-12"})
    );
    assert_eq!(stack["cut"], false);
    assert!(stack["fetched_at"].is_string());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!(
            "- stack.json: {}, the 5 pull requests of this PR's stack, bottom first",
            run.join("stack.json").display()
        )),
        "{prompt}"
    );
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
    assert_eq!(shown["stack"]["prs"], stack["prs"]);

    // A PR alone saves a stack of one, which the prompt doesn't name; a read that fails saves none
    // and says why, and the review goes on.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    github(&w, "sample-org/plain-repo", &[open(12, "pr-12", "main")]);
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(saved(&run), vec![12]);
    assert!(
        !fs::read_to_string(run.join("prompt.md"))
            .unwrap()
            .contains("stack.json:")
    );
    w.fake("gh", "echo 'HTTP 502' >&2; exit 1");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(out.status.success());
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert!(!run.join("stack.json").exists());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("couldn't read the PR's stack for the page, so the run has no stack.json: sample-org/plain-repo#12: gh api graphql failed: HTTP 502"),
        "{err}"
    );
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["stack"], Value::Null);
}

fn run_id(pr: i64) -> String {
    format!("20310727T010000Z-{pr}")
}

/// Has each PR file in fake_github give the head every finished_run reviewed, so a sync finds no new
/// commits.
fn reviewed_heads(w: &Whooper) {
    for entry in fs::read_dir(w.fakes.join("github/pr")).unwrap() {
        let path = entry.unwrap().path();
        let mut pr = read_json(&path);
        pr["headRefOid"] = json!("a".repeat(40));
        fs::write(&path, pr.to_string()).unwrap();
    }
}

#[test]
fn a_sync_reads_again_each_stack_its_reviews_are_in_once_and_leaves_a_lone_pr_alone() {
    let w = Whooper::new();
    let runs: Vec<PathBuf> = [11, 12, 30]
        .iter()
        .map(|&pr| w.finished_run(&run_id(pr), REPO, pr, findings(vec![], "look_first")))
        .collect();
    fake_github(&w);
    // 11 <- 12 <- 13 by branch, with 11 and 12 reviewed; 30 alone on main.
    let prs = vec![
        open(11, "s/11", "main"),
        open(12, "s/12", "s/11"),
        open(13, "s/13", "s/12"),
        open(30, "s/30", "main"),
    ];
    github(&w, REPO, &prs);
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[0]), vec![11, 12, 13]);
    assert_eq!(saved(&runs[1]), vec![11, 12, 13]);
    // One read of the stack, from 11, found 12 too; 30, in no stack the lists show, is not read.
    assert_eq!(number_lookups(&w), vec![11]);
    assert!(!runs[2].join("stack.json").exists());

    // 14 lands on 13, and the next sync finds it.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    fake_github(&w);
    let mut more = prs;
    more.push(open(14, "s/14", "s/13"));
    github(&w, REPO, &more);
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[1]), vec![11, 12, 13, 14]);

    // 11 merged and 12 now sits on main: 12 is in no stack the lists show, but its saved stack has
    // more than one PR, so the sync reads it again.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    fake_github(&w);
    github(
        &w,
        REPO,
        &[
            Pr {
                number: 11,
                head: "s/11",
                base: "main",
                state: "MERGED",
                body: "",
            },
            open(12, "s/12", "main"),
            open(13, "s/13", "s/12"),
            open(30, "s/30", "main"),
        ],
    );
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[1]), vec![12, 13]);
    assert_eq!(
        saved(&runs[0]),
        vec![11, 12, 13, 14],
        "a merged PR's review keeps its stack"
    );
}

#[test]
fn a_stack_read_stops_at_40_prs_and_says_so() {
    let w = Whooper::new();
    let run = w.finished_run(&run_id(120), REPO, 120, findings(vec![], "look_first"));
    fake_github(&w);
    // A chain of 60, 101 on main up to 160, with the reviewed 120 in it.
    let heads: Vec<String> = (101..=160).map(|n| format!("s/{n}")).collect();
    let prs: Vec<Pr> = (101..=160)
        .map(|n| {
            let i = (n - 101) as usize;
            open(n, &heads[i], if i == 0 { "main" } else { &heads[i - 1] })
        })
        .collect();
    github(&w, REPO, &prs);
    reviewed_heads(&w);
    // A saved stack of two makes the sync read it again.
    fs::write(
        run.join("stack.json"),
        json!({"prs": [{"pr": 119}, {"pr": 120}], "cut": false}).to_string(),
    )
    .unwrap();
    w.ok(&["sync"]);
    let stack = read_json(&run.join("stack.json"));
    assert_eq!(stack["cut"], true);
    let found = saved(&run);
    assert!(found.len() <= 40 && found.contains(&120), "{found:?}");
    let at = found.iter().position(|&n| n == 120).unwrap();
    assert!(found.windows(2).all(|p| p[1] == p[0] + 1), "{found:?}");
    assert!(at > 0 && at < found.len() - 1, "{found:?}");
}
