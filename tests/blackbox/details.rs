//! Black-box tests of a review's PR details (src/details.rs): whooper details <run-id> reads them with
//! one GraphQL read, saves pr-details.json in the run folder, and prints it; whooper show gives them
//! to the page with the description; a review saves them as it starts. gh is a fake that saves each
//! call's arguments in calls and answers a details read with reply.json and the exit code in code.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010000Z-12";
const REPO: &str = "example-org/example-repo";

/// The fake gh: a details read, the one query that asks for checksAt, gets reply.json, printed as it
/// is, and exits with code; anything else fails as an unexpected call.
const GH: &str = r#"dir="${0%/*}"
printf '%s\n' "$*" >> "$dir/calls"
for a in "$@"; do case "$a" in query=*checksAt*)
  cat "$dir/reply.json"; exit "$(cat "$dir/code" 2>/dev/null || echo 0)" ;;
esac; done
echo "fake gh: unexpected call: gh $*" >&2; exit 1"#;

/// GitHub's answer for PR 12 with a failed, a pending, a passed, and a skipped check, two labels, a
/// review that approved, a requested team, and the body in Markdown.
fn answer() -> Value {
    json!({"data": {"p0": {"pullRequest": {
        "body": "## Why\n\nRetries **failed** uploads.",
        "labels": {"nodes": [{"name": "backend"}, {"name": "needs-qa"}]},
        "baseRefName": "main",
        "headRefName": "sam/retry",
        "reviewRequests": {"nodes": [{"requestedReviewer": {"__typename": "Team", "combinedSlug": "example-org/storage"}}]},
        "latestReviews": {"nodes": [{"author": {"login": "ana"}, "state": "APPROVED"}, {"author": {"login": "sam-example"}, "state": "PENDING"}]},
        "checksAt": {"nodes": [{"commit": {"oid": "c".repeat(40), "statusCheckRollup": {"state": "FAILURE", "contexts": {"totalCount": 4, "nodes": [
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
             "detailsUrl": "https://github.com/example-org/example-repo/actions/runs/1", "title": "1 test failed",
             "summary": "TestRetryBackoff: want 5 attempts, got 3", "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}},
            {"__typename": "CheckRun", "name": "lint", "status": "IN_PROGRESS", "conclusion": null,
             "detailsUrl": "https://github.com/example-org/example-repo/actions/runs/2", "title": null, "summary": null,
             "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}},
            {"__typename": "StatusContext", "context": "ci/build", "state": "SUCCESS", "targetUrl": "https://ci.example/3", "description": "Built"},
            {"__typename": "CheckRun", "name": "deploy-preview", "status": "COMPLETED", "conclusion": "SKIPPED",
             "detailsUrl": null, "title": null, "summary": null, "checkSuite": null}
        ]}}}}]}
    }}}})
}

struct Details {
    w: Whooper,
    run: PathBuf,
}

impl Details {
    fn new() -> Details {
        let w = Whooper::new();
        let run = w.finished_run(RUN_ID, REPO, 12, findings(vec![], "look_first"));
        w.fake("gh", GH);
        Details { w, run }
    }

    fn reply(&self, out: &str, code: i32) {
        fs::write(self.w.fakes.join("reply.json"), out).unwrap();
        fs::write(self.w.fakes.join("code"), code.to_string()).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.w.fakes.join("calls")).unwrap_or_default()
    }

    fn show(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap()
    }
}

#[test]
fn details_reads_the_pr_once_saves_its_details_in_the_run_folder_and_show_gives_them_to_the_page() {
    let d = Details::new();
    d.reply(&answer().to_string(), 0);
    let printed: Value = serde_json::from_str(&d.w.ok(&["details", RUN_ID])).unwrap();

    // One read-only GraphQL read of the run's PR.
    let calls = d.calls();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.starts_with("api graphql -f query=query { p0: repository(owner: \"example-org\", name: \"example-repo\") { pullRequest(number: 12) {"), "{calls}");
    assert!(!calls.contains("mutation"), "{calls}");

    let saved = read_json(&d.run.join("pr-details.json"));
    assert_eq!(saved, printed);
    assert_eq!(saved["labels"], json!(["backend", "needs-qa"]));
    assert_eq!(saved["base_ref"], "main");
    assert_eq!(saved["head_ref"], "sam/retry");
    assert_eq!(saved["head_sha"], "c".repeat(40));
    // The user's own pending review is no review yet.
    assert_eq!(
        saved["reviewers"],
        json!([{"login": "ana", "state": "approved"}])
    );
    assert_eq!(saved["requested_reviewers"], json!(["example-org/storage"]));
    assert_eq!(saved["checks"]["state"], "failure");
    assert_eq!(saved["checks"]["total"], 4);
    assert_eq!(
        saved["checks"]["items"],
        json!([
            {"name": "test", "workflow": "CI", "state": "failed", "url": "https://github.com/example-org/example-repo/actions/runs/1",
             "summary": "1 test failed\nTestRetryBackoff: want 5 attempts, got 3"},
            {"name": "lint", "workflow": "CI", "state": "pending", "url": "https://github.com/example-org/example-repo/actions/runs/2", "summary": null},
            {"name": "ci/build", "workflow": null, "state": "passed", "url": "https://ci.example/3", "summary": null},
            {"name": "deploy-preview", "workflow": null, "state": "skipped", "url": null, "summary": null}
        ])
    );
    assert!(saved["fetched_at"].is_string());

    // show gives the page the body as the description, once, and the rest as pr_details.
    let shown = d.show();
    assert_eq!(
        shown["description"],
        "## Why\n\nRetries **failed** uploads."
    );
    assert_eq!(shown["pr_details"]["labels"], saved["labels"]);
    assert!(shown["pr_details"].get("body").is_none());
}

#[test]
fn show_takes_the_description_from_github_json_before_any_details_read() {
    let d = Details::new();
    let shown = d.show();
    assert_eq!(shown["description"], Value::Null);
    assert_eq!(shown["pr_details"], Value::Null);
    fs::write(
        d.run.join("github.json"),
        json!({"pr": {"title": "Retry uploads", "author": "sam", "body": "As the review read it."}}).to_string(),
    )
    .unwrap();
    assert_eq!(d.show()["description"], "As the review read it.");
}

#[test]
fn a_failed_read_says_why_and_keeps_the_details_saved_before() {
    let d = Details::new();
    d.reply(&answer().to_string(), 0);
    d.w.ok(&["details", RUN_ID]);
    let before = fs::read_to_string(d.run.join("pr-details.json")).unwrap();

    d.reply(
        &json!({"data": {"p0": null}, "errors": [{"path": ["p0"], "message": "Could not resolve to a PullRequest with the number of 12."}]}).to_string(),
        1,
    );
    let out = d.w.run(&["details", RUN_ID]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        "whooper-details: couldn't read example-org/example-repo#12: Could not resolve to a PullRequest with the number of 12."
    );
    assert_eq!(
        fs::read_to_string(d.run.join("pr-details.json")).unwrap(),
        before
    );

    // A run ID that names no run folder reads nothing.
    let out = d.w.run(&["details", "../x"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(d.calls().lines().count(), 2);
}

#[test]
fn a_review_saves_the_prs_details_as_it_starts_and_goes_on_when_the_read_fails() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    w.fake("gh", GH);
    fs::write(w.fakes.join("reply.json"), answer().to_string()).unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(
        read_json(&run.join("pr-details.json"))["labels"],
        json!(["backend", "needs-qa"])
    );
    let calls = fs::read_to_string(w.fakes.join("calls")).unwrap();
    assert!(calls.contains("pullRequest(number: 12)"), "{calls}");

    // With the read failing, the review still ends, with no details and why on its error output.
    fs::write(w.fakes.join("code"), "1").unwrap();
    fs::write(w.fakes.join("reply.json"), "").unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert!(!run.join("pr-details.json").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("couldn't read the PR's details for the page"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
