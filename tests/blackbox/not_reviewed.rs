//! Black-box tests of reviews the review agent declined, which status lists as Not reviewed, of
//! Review anyway (whooper rerun --force-full), which queues the full review they lack, and of the
//! review prompt, which no longer lets the agent decline an untagged team ask for its size.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const REASON: &str =
    "This untagged team ask is not small or mechanical: it rewrites\nthe publisher.";

/// A run ID of PR pr that started an hour ago, inside the 30 days status lists.
fn recent_id(pr: i64) -> String {
    let ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
    format!("{}-{pr}", ago.strftime("%Y%m%dT%H%M%SZ"))
}

fn declined() -> Value {
    json!({"status": "skipped", "skip_reason": REASON, "findings": [],
           "approval": {"verdict": "look_first", "reason": "Skipped before review."}})
}

fn item_of(status: &Value, run_id: &str) -> Value {
    status["status_v2"]["items"]
        .as_array()
        .or_else(|| status["items"].as_array())
        .unwrap()
        .iter()
        .find(|i| i["id"] == run_id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn read_status(w: &Whooper) -> Value {
    serde_json::from_str(&w.ok(&["status"])).unwrap()
}

#[test]
fn a_review_the_agent_skipped_is_not_reviewed_with_its_reason_and_waits_on_no_one() {
    let w = Whooper::new();
    let id = recent_id(12);
    w.finished_run(&id, "example-org/example-repo", 12, declined());
    let status = read_status(&w);
    let review = &status["reviews"][0];
    assert_eq!(
        (
            &review["skipped"],
            &review["needs_you"],
            &review["not_reviewed_reason"]
        ),
        (&json!(true), &json!(false), &json!(REASON))
    );
    let item = item_of(&status, &id);
    assert_eq!(
        (
            &item["group"],
            &item["dot"],
            &item["detail"],
            &item["actions"]
        ),
        (
            &json!("not-reviewed"),
            &json!("idle"),
            // The reason on one line.
            &json!(
                "example-repo#12 · This untagged team ask is not small or mechanical: it rewrites the publisher."
            ),
            &json!(["review-anyway", "park", "remove"]),
        )
    );
    // Not waiting on you: whooper reviews leaves it out once it is older than the span.
    let listed: Value = serde_json::from_str(&w.ok(&["reviews", "--since", "2099-01-01"])).unwrap();
    assert_eq!(listed["reviews"], json!([]));
    // A park moves it to Parked, as for any review.
    w.ok(&["park", &id]);
    assert_eq!(item_of(&read_status(&w), &id)["group"], "parked");
}

/// A declined review of sample-org/plain-repo#12 at the PR's head, with gh reporting that head.
fn declined_pull_request(w: &Whooper) -> (String, String) {
    let (item, _) = w.pull_request(&[("app.py", "x = 1\n")], &[("app.py", "x = 2\n")]);
    let head = read_json(&item)["head_sha"].as_str().unwrap().to_string();
    w.fake(
        "gh",
        &format!(
            r#"case "$*" in
  "api repos/sample-org/plain-repo/pulls/12 --jq .head.sha") echo {head} ;;
  *) exit 1 ;;
esac"#
        ),
    );
    let id = recent_id(12);
    let run = w.finished_run(&id, "sample-org/plain-repo", 12, declined());
    let mut ran = read_json(&run.join("run.json"));
    ran["head_sha"] = json!(head);
    ran["source"] = json!("slack_ask");
    ran["slack"] = json!({"ts": "1943194837.000100", "tagged_user": false,
        "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"});
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    (id, head)
}

#[test]
fn review_anyway_queues_a_full_review_whose_prompt_says_the_user_asked_for_it() {
    let w = Whooper::new();
    let (id, head) = declined_pull_request(&w);
    // As Prompting Time runs the manifest's review-anyway action for a row.
    assert_eq!(
        w.ok(&["rerun", "--force-full", "--item", &id]),
        format!(
            "queued a full review of sample-org/plain-repo#12 at {}; whooper run is not running, and starts it once it runs\n",
            &head[..12]
        )
    );
    let listed = w.state.join("rechecks/sample-org-plain-repo-12.json");
    let queued = read_json(&listed);
    assert_eq!(
        (&queued["force_full"], &queued["head_sha"]),
        (&json!(true), &json!(head))
    );
    let item = item_of(&read_status(&w), &id);
    assert_eq!(
        (&item["group"], &item["detail"]),
        (
            &json!("reviewing"),
            &json!("plain-repo#12 · Full review queued · Whooper isn't running")
        )
    );
    // The round's select passes the item on with force_full, and the review's prompt honors it.
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(
        w.state.join("poll/20310727T020000Z.json"),
        r#"{"items": []}"#,
    )
    .unwrap();
    let selected: Vec<Value> = w
        .ok(&["select"])
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["force_full"], true);
    let work = w.root().join("forced.json");
    fs::write(&work, selected[0].to_string()).unwrap();
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let out = w.run(&["review", work.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains("- The user asked for a full review of this PR at this head: review it fully whatever its size or where the work came from, and do not return status `skipped`."),
        "{prompt}"
    );
}

#[test]
fn a_plain_rerun_asks_for_no_full_review_and_new_commits_drop_it() {
    let w = Whooper::new();
    let (id, head) = declined_pull_request(&w);
    w.ok(&["rerun", "--force-full", &id]);
    // A plain rerun replaces the forced item with one that asks for nothing more.
    w.ok(&["rerun", &id]);
    let listed = w.state.join("rechecks/sample-org-plain-repo-12.json");
    assert_eq!(read_json(&listed).get("force_full"), None);
    w.ok(&["rerun", "--force-full", &id]);
    // A poll that lists the PR at a new head replaces the item without force_full.
    let mut polled = read_json(&listed);
    polled.as_object_mut().unwrap().remove("force_full");
    polled["head_sha"] = json!("c".repeat(40));
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(
        w.state.join("poll/20310727T020000Z.json"),
        json!({"items": [polled]}).to_string(),
    )
    .unwrap();
    let selected = w.ok(&["select"]);
    let selected: Value = serde_json::from_str(selected.lines().next().unwrap()).unwrap();
    assert_eq!(
        (selected.get("force_full"), &selected["head_sha"]),
        (None, &json!("c".repeat(40)))
    );
    // At the same head, the poll's item keeps it.
    w.ok(&["rerun", "--force-full", &id]);
    polled["head_sha"] = json!(head);
    fs::write(
        w.state.join("poll/20310727T020000Z.json"),
        json!({"items": [polled]}).to_string(),
    )
    .unwrap();
    let selected = w.ok(&["select"]);
    let selected: Value = serde_json::from_str(selected.lines().next().unwrap()).unwrap();
    assert_eq!(selected["force_full"], true);
}

#[test]
fn an_untagged_team_ask_gets_a_full_review_whatever_its_size() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("app.py", "x = 1\n")], &[("app.py", "x = 2\n")]);
    let mut work = read_json(&item);
    work["source"] = json!("slack_ask");
    work["slack"] = json!({"ts": "1943194837.000100", "tagged_user": false,
        "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"});
    fs::write(&item, work.to_string()).unwrap();
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    // Nothing in the prompt lets the agent skip the PR: no size rule, and no word of skipping.
    for words in ["small or mechanical", "untagged", "skipped", "full review"] {
        assert!(!prompt.contains(words), "{words}: {prompt}");
    }
}
