//! Black-box tests of how a failed review is retried on its own: a review that fails goes on the
//! recheck list, whatever brought its PR in, so later rounds' selects pick it up until a review at its
//! head succeeds or has failed 3 times there, unless the user skipped or removed it or GitHub merged
//! or closed the PR. A Slack ask, which only the poll that read its post lists, is the case these
//! check. Each review fails when the fake claude, its agent, exits 1.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use serde_json::{Value, json};

const LISTED: &str = "rechecks/sample-org-plain-repo-12.json";

struct Asked {
    w: Whooper,
    ask: Value,
    item: PathBuf,
    polls: usize,
}

impl Asked {
    /// sample-org/plain-repo#12, asked for in Slack, as the newest poll lists it.
    fn new() -> Asked {
        let w = Whooper::new();
        let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
        let mut ask = read_json(&item);
        ask["source"] = json!("slack_ask");
        ask["slack"] = json!({"ts": "1943194837.000100", "tagged_user": true,
            "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"});
        ask["reason"] = json!("Alex asked for a review.");
        let mut asked = Asked {
            w,
            ask,
            item,
            polls: 0,
        };
        asked.poll(vec![asked.ask.clone()]);
        asked
    }

    /// Writes the next poll output, newer than the last, listing items.
    fn poll(&mut self, items: Vec<Value>) {
        self.polls += 1;
        fs::create_dir_all(self.w.state.join("poll")).unwrap();
        fs::write(
            self.w
                .state
                .join(format!("poll/20310727T{:02}0000Z.json", self.polls)),
            json!({"items": items}).to_string(),
        )
        .unwrap();
    }

    fn select(&self) -> (Vec<Value>, String) {
        let out = self.w.run(&["select"]);
        assert!(out.status.success());
        let items = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| without_asked(serde_json::from_str(l).unwrap()))
            .collect();
        (items, String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// Runs whooper review on the item, which fails, and returns its run directory.
    fn review_fails(&self, item: &Value) -> PathBuf {
        fs::write(&self.item, item.to_string()).unwrap();
        let out = self.w.run(&["review", self.item.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1));
        let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        assert!(run.join("failure.txt").exists());
        run
    }

    fn listed(&self) -> bool {
        self.w.state.join(LISTED).exists()
    }

    /// The PR's newest review as whooper-status gives it, with its row's line.
    fn status(&self) -> (Value, String) {
        let status = self.w.status();
        let review = status["reviews"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        let detail = status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["title"] == "sample-org/plain-repo#12")
            .map(|i| i["detail"].as_str().unwrap().to_string())
            .unwrap_or_default();
        (review, detail)
    }
}

fn run_id(run: &Path) -> String {
    run.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_failed_review_a_slack_ask_brought_in_is_retried_until_it_failed_3_times_at_its_head() {
    let mut a = Asked::new();
    let (work, _) = a.select();
    assert_eq!(work, [a.ask.clone()]);
    a.review_fails(&work[0]);
    // The failure put the ask's item on the recheck list, so the next round, whose poll no longer
    // lists the post, reviews it again.
    assert_eq!(without_asked(read_json(&a.w.state.join(LISTED))), a.ask);
    let (review, detail) = a.status();
    assert_eq!(review["retry"]["next_round"], true);
    assert_eq!(review["retry"]["failures"], 1);
    assert!(
        detail.ends_with(" · retries next round (1 of 3)"),
        "{detail}"
    );
    a.poll(vec![]);
    for failures in 2..=3 {
        let (work, _) = a.select();
        assert_eq!(work, [a.ask.clone()], "before failure {failures}");
        a.review_fails(&work[0]);
        assert!(a.listed());
    }
    let (review, detail) = a.status();
    assert_eq!(review["retry"]["next_round"], false);
    assert!(
        detail.ends_with(" · failed 3 times at this head"),
        "{detail}"
    );
    let (work, err) = a.select();
    assert_eq!(work, Vec::<Value>::new());
    assert!(err.contains("failed 3 times at this head"), "{err}");
    assert!(!a.listed());
}

#[test]
fn a_failed_review_parked_or_removed_is_not_retried() {
    for command in ["park", "remove"] {
        let mut a = Asked::new();
        let run = a.review_fails(&a.ask.clone());
        a.w.ok(&[command, &run_id(&run)]);
        a.poll(vec![]);
        let (review, _) = a.status();
        assert_eq!(review["retry"]["next_round"], false, "{command}");
        let (work, err) = a.select();
        assert_eq!(work, Vec::<Value>::new(), "{command}");
        let why = if command == "park" {
            "parked by you"
        } else {
            "taken off the list by you"
        };
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn a_review_parked_while_it_runs_does_not_go_on_the_recheck_list() {
    let a = Asked::new();
    // The fake claude parks the PR, as whooper park does before its TERM, and fails.
    let folder = a.w.state.join("prs/sample-org-plain-repo-12");
    a.w.fake(
        "claude",
        &format!(
            "mkdir -p '{0}' && echo '{{\"state\": \"parked\", \"at\": 1}}' > '{0}/intent.json'; exit 1",
            folder.display()
        ),
    );
    a.review_fails(&a.ask.clone());
    assert_eq!(a.w.intent("sample-org/plain-repo", 12)["state"], "parked");
    assert!(!a.listed());
}

#[test]
fn a_failed_review_of_a_pr_github_merged_is_dropped_not_retried() {
    let mut a = Asked::new();
    a.review_fails(&a.ask.clone());
    assert!(a.listed());
    // The fetch looked up the recheck list's PR and found it merged.
    fs::write(
        a.w.state.join("poll/recheck-prs.json"),
        json!([{"url": "https://github.com/sample-org/plain-repo/pull/12", "state": "MERGED"}])
            .to_string(),
    )
    .unwrap();
    a.poll(vec![]);
    let (review, detail) = a.status();
    assert_eq!(review["retry"]["next_round"], false);
    assert!(detail.ends_with(" · won't retry on its own"), "{detail}");
    let (work, err) = a.select();
    assert_eq!(work, Vec::<Value>::new());
    assert!(err.contains("merged on GitHub"), "{err}");
    assert!(!a.listed());
}
