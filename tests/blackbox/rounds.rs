//! Black-box tests of follow-ups across rounds: once the user posted a second review of a PR, a
//! follow-up still checks the comments of the first that are not settled, a reply in one of the first
//! review's threads queues a follow-up, and the counts and the list's row cover every round. The PRs
//! live in rebases::Rebases's local origin; gh is its fake.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::follow_ups::{FOLLOW_UP_ID, conversation, listed, on_github, posted, sync};
use crate::rebases::{REPO, RUN_ID, Rebases, lines};
use crate::thread_replies::{ALICE, quiet_pr, threads_and_comments};
use serde_json::{Value, json};

/// Marks run's review as the user's second round, posted on head as a comment with one comment on
/// a.txt line 16; GitHub gave it ID 12.
fn posted_round_2(run: &Path, head: &str) {
    let submit = json!({"status": "posted", "request": {"commit_id": head, "event": "COMMENT", "body": "",
        "comments": [{"path": "a.txt", "line": 16, "side": "RIGHT", "body": "And line 16?"}]},
        "response": {"id": 12, "html_url": format!("https://github.com/{REPO}/pull/12#pullrequestreview-12"),
                     "submitted_at": "2031-07-27T04:00:00Z"}});
    fs::write(run.join("submit.json"), submit.to_string()).unwrap();
}

/// The follow-up FOLLOW_UP_ID of round 1 at head, from before rounds: it named comment 70 c1 and
/// found it open, and comment 71 c2 and found it fixed. The user posted it as round 2.
fn judged_round_1(r: &Rebases, head: &str) -> PathBuf {
    let mut item = r.item(12, head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "head_sha": head, "since_head": head});
    let run = r.review(FOLLOW_UP_ID, &item, "main", "a.txt", 16);
    let follow_up = json!({"run_id": RUN_ID, "reviewed_head": head, "since_head": head, "head_sha": head,
        "message": "", "threads_read": true, "since": "same_base", "comments": [
            {"id": "c1", "github_id": 70, "path": "a.txt", "line": 16, "body": "Why 15?", "replies": []},
            {"id": "c2", "github_id": 71, "path": "b.txt", "line": 16, "body": "Typo.", "replies": []}]});
    fs::write(run.join("follow-up.json"), follow_up.to_string()).unwrap();
    let entry = |id: &str, status: &str| json!({"id": id, "summary": format!("{id} asked"), "status": status, "evidence": "e"});
    write_overview(&run, vec![entry("c1", "open"), entry("c2", "fixed")]);
    posted_round_2(&run, head);
    run
}

fn write_overview(run: &Path, entries: Vec<Value>) {
    let overview = json!({"summary": "s", "verdict_reason": "r", "before_after": [], "places": [], "layers": [],
        "flow": null, "checked": [], "not_checked": [], "follow_up": {"summary": "s", "comments": entries}});
    fs::write(run.join("overview.json"), overview.to_string()).unwrap();
}

#[test]
fn a_reply_in_a_round_1_thread_queues_a_follow_up_after_round_2_is_posted() {
    let (r, _, head) = quiet_pr();
    judged_round_1(&r, &head);
    on_github(&r, "OPEN", &head);
    // alice answers comment 70, of round 1's review 7, which the newest posted review (12) is not.
    threads_and_comments(&r, &[ALICE], &[]);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["new_replies"], 1, "{synced}");
    let follow = &listed(&r).unwrap()["follow_up"];
    assert_eq!(
        (&follow["run_id"], &follow["reply_id"]),
        (&json!(FOLLOW_UP_ID), &json!(80))
    );
}

/// GitHub's conversation of PR 12 after two rounds: conversation()'s round 1 (review 7, comment 70
/// with alice's reply) gains comment 71 on b.txt, and round 2 (review 12) has comment 120. GitHub
/// shows 70's thread resolved.
fn two_rounds() -> Value {
    let mut github = conversation();
    let pr = &mut github["data"]["repository"]["pullRequest"];
    let comment = |id: i64, path: &str, at: &str, body: &str| {
        json!({"databaseId": id, "url": format!("https://github.com/{REPO}/pull/12#discussion_r{id}"),
               "replyTo": null, "author": {"login": LOGIN}, "createdAt": at, "lastEditedAt": null,
               "path": path, "originalLine": 16, "originalStartLine": null, "originalCommit": {"oid": "c"},
               "diffHunk": "@@", "body": body})
    };
    let round_1 = &mut pr["reviews"]["nodes"][0]["comments"];
    round_1["nodes"].as_array_mut().unwrap().push(comment(
        71,
        "b.txt",
        "2031-07-27T01:00:00Z",
        "Typo.",
    ));
    round_1["totalCount"] = json!(2);
    let reviews = pr["reviews"]["nodes"].as_array_mut().unwrap();
    reviews.push(json!({"databaseId": 12, "author": {"login": LOGIN}, "state": "COMMENTED",
        "submittedAt": "2031-07-27T04:00:00Z", "body": "", "commit": {"oid": "c2"},
        "comments": {"totalCount": 1, "nodes": [comment(120, "a.txt", "2031-07-27T04:00:00Z", "And line 16?")]}}));
    pr["reviews"]["totalCount"] = json!(reviews.len());
    let thread = |id: i64, resolved: bool| json!({"isResolved": resolved, "isOutdated": false, "comments": {"nodes": [{"databaseId": id}]}});
    pr["reviewThreads"] = json!({"nodes": [thread(70, true), thread(71, false)]});
    github
}

/// Runs whooper review of the follow-up of round 2 at head, whose diff starts at since, with gh
/// answering two_rounds; returns its run folder.
fn follow_up_of_round_2(r: &Rebases, head: &str, since: &str) -> PathBuf {
    r.w.fake_claude("");
    r.w.fake(
        "gh",
        r#"case "$*" in
  *conversation.graphql*) cat "${0%/*}/conversation.json" ;;
  *" --jq .head.sha") cat "${0%/*}/head" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
    );
    fs::write(
        r.w.fakes.join("conversation.json"),
        two_rounds().to_string(),
    )
    .unwrap();
    let mut item = r.item(12, head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": FOLLOW_UP_ID, "head_sha": since, "since_head": since});
    let item_path = r.w.root().join("item.json");
    fs::write(&item_path, item.to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

/// Each item of run's follow-up.json as (ID, settled, the last check's status, why it is checked again).
fn items_of(run: &Path) -> Vec<(String, bool, Value, Value)> {
    read_json(&run.join("follow-up.json"))["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["id"].as_str().unwrap().to_string(),
                i["settled"] == true,
                i["earlier"]["status"].clone(),
                i["why"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_follow_up_after_round_2_checks_round_1s_open_comment_and_settles_its_fixed_one() {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    posted(&run, &first, "COMMENT");
    judged_round_1(&r, &first);
    // The author changes a.txt, not b.txt, where round 1's fixed comment is.
    let second = r.commit(
        "pr-12",
        &[(
            "a.txt",
            &changed.replace("line 15b\n", "line 15b, explained\n"),
        )],
        "answer round 2",
    );
    let follow = follow_up_of_round_2(&r, &second, &first);
    let s = |text: &str| json!(text);
    assert_eq!(
        items_of(&follow),
        [
            ("r1-c1".into(), false, s("open"), Value::Null),
            ("r1-c2".into(), true, s("fixed"), Value::Null),
            ("r2-c1".into(), false, Value::Null, Value::Null),
        ]
    );
    let prompt = fs::read_to_string(follow.join("prompt.md")).unwrap();
    for line in [
        "Sam reviewed this PR in 2 rounds and posted each on GitHub: round 1 at `c` on 2031-07-27 (2 comments), round 2 at `c2` on 2031-07-27 (1 comment).",
        "#### r1-c1: `a.txt` line 16 at `c`",
        &format!(
            "The last check, the follow-up {FOLLOW_UP_ID} at head `{}`, said `open`: e",
            &first[..12]
        ),
        "GitHub shows its thread resolved.",
        "#### r2-c1: `a.txt` line 16 at `c`",
        &format!(
            "- r1-c2, `b.txt` line 16: fixed at the follow-up {FOLLOW_UP_ID} (head `{}`): c2 asked",
            &first[..12]
        ),
    ] {
        assert!(prompt.contains(line), "{line}\n---\n{prompt}");
    }
    assert!(!prompt.contains("#### r1-c2"), "{prompt}");

    // A reply drafted in round 1's thread posts there.
    let mut result = read_json(&follow.join("findings.json"));
    result["thread_replies"] =
        json!([{"comment": "r1-c1", "body": "**question:** Is 15 still right?"}]);
    fs::write(follow.join("findings.json"), result.to_string()).unwrap();
    let run_id = follow.file_name().unwrap().to_str().unwrap().to_string();
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", &run_id])).unwrap();
    let kept = &shown["findings"]["thread_replies"][0];
    assert_eq!(
        (&kept["id"], &kept["github_id"], &kept["title"]),
        (
            &json!("reply-r1-c1"),
            &json!(70),
            &json!("a reply in the thread of your round 1 comment c1")
        ),
        "{shown}"
    );
    fs::write(r.w.fakes.join("head"), format!("{second}\n")).unwrap();
    r.w.ok(&["submit", &run_id, "--print"]);
    let request = read_json(&follow.join("submit-request.json"));
    assert_eq!(request["replies"][0]["comment_id"], 70, "{request}");

    // Once the author changes b.txt too, round 1's fixed comment is checked again, and round 2's
    // comment, which this follow-up found fixed in a.txt, is settled.
    let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "e"});
    write_overview(
        &follow,
        vec![entry("r1-c1", "open"), entry("r2-c1", "fixed")],
    );
    let third = r.commit("pr-12", &[("b.txt", "typo fixed\n")], "touch b.txt");
    let again = follow_up_of_round_2(&r, &third, &second);
    assert_eq!(
        items_of(&again),
        [
            ("r1-c1".into(), false, s("open"), Value::Null),
            (
                "r1-c2".into(),
                false,
                s("fixed"),
                s("`b.txt` changed since the last check")
            ),
            ("r2-c1".into(), true, s("fixed"), Value::Null),
        ]
    );

    // The counts take in round 1: its settled comment counts as fixed, its open one says its round,
    // and GitHub resolved its thread without a fix. The reviews dated 2031 would list as the PR's
    // newest, so they go first.
    write_overview(
        &again,
        vec![entry("r1-c1", "open"), entry("r1-c2", "fixed")],
    );
    fs::remove_dir_all(&run).unwrap();
    fs::remove_dir_all(r.w.state.join("runs").join(FOLLOW_UP_ID)).unwrap();
    let run_id = again.file_name().unwrap().to_str().unwrap().to_string();
    let detail = r.item_of(&run_id)["detail"].as_str().unwrap().to_string();
    assert!(detail.contains(" · follow-up · 1 of 3 open · "), "{detail}");
}

/// The retractions whooper show drafts for run, as (ID, body).
fn retractions(r: &Rebases, run: &Path) -> Vec<(Value, Value)> {
    let id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    shown["findings"]["thread_replies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["kind"] == "retraction")
        .map(|t| (t["id"].clone(), t["body"].clone()))
        .collect()
}

/// A commit to PR 12 that leaves a.txt alone, the nth push: its head.
fn push(r: &Rebases, n: usize) -> String {
    r.commit("pr-12", &[("c.txt", &format!("{n}\n"))], "touch c.txt")
}

/// PR 12 after two posted rounds, and a follow-up at a second push, which the user doesn't submit, that
/// finds round 2's comment on a.txt was wrong: (r, the follow-up, its head).
fn found_wrong() -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    posted(&run, &first, "COMMENT");
    judged_round_1(&r, &first);
    let second = push(&r, 2);
    let follow = follow_up_of_round_2(&r, &second, &first);
    let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "a.txt is right."});
    write_overview(
        &follow,
        vec![
            entry("r1-c1", "open"),
            entry("r1-c2", "open"),
            entry("r2-c1", "doesnt_hold"),
        ],
    );
    (r, follow, second)
}

#[test]
fn a_comment_found_wrong_keeps_its_retraction_until_a_submitted_follow_up_offered_it() {
    let (r, follow, second) = found_wrong();
    let push = |n: usize| push(&r, n);
    let retraction = vec![(
        json!("retract-r2-c1"),
        json!("Retracting this: a.txt is right."),
    )];
    assert_eq!(retractions(&r, &follow), retraction);

    // After a push that leaves a.txt alone, the comment is settled, and the next follow-up drafts the
    // retraction again, with the evidence of the one that found it.
    let third = push(3);
    let again = follow_up_of_round_2(&r, &third, &second);
    assert!(items_of(&again)[2].1);
    assert_eq!(retractions(&r, &again), retraction);

    // Once the user submits a follow-up that offered it, posted or left out, no later one drafts it.
    // This one posts only its replies, so it is no review GitHub lists.
    let submitted = json!({"status": "posted", "request": {"commit_id": third, "event": "COMMENT", "body": "",
        "comments": [], "replies": []}, "response": null, "replies": []});
    fs::write(again.join("submit.json"), submitted.to_string()).unwrap();
    let fourth = push(4);
    let last = follow_up_of_round_2(&r, &fourth, &third);
    assert!(items_of(&last)[2].1);
    assert_eq!(retractions(&r, &last), vec![]);
    fs::remove_file(again.join("submit.json")).unwrap();
    assert_eq!(retractions(&r, &last), retraction);

    // Nor once its thread is resolved.
    let mut saved = read_json(&last.join("follow-up.json"));
    saved["items"][2]["resolved"] = json!(true);
    fs::write(last.join("follow-up.json"), saved.to_string()).unwrap();
    assert_eq!(retractions(&r, &last), vec![]);
}

/// Whether whooper draft gives run's retraction of r2-c1 included, and whether it lists it discarded.
fn retraction_choice(r: &Rebases, run: &Path) -> (Value, bool) {
    let id = run.file_name().unwrap().to_str().unwrap();
    let drafts: Value = serde_json::from_str(&r.w.ok(&["draft", id])).unwrap();
    let discarded = drafts["discarded"]
        .as_array()
        .is_some_and(|d| d.contains(&json!("retract-r2-c1")));
    (
        drafts["findings"]["retract-r2-c1"]["included"].clone(),
        discarded,
    )
}

#[test]
fn a_retraction_left_out_in_an_unsubmitted_follow_up_starts_left_out_in_the_next() {
    // Untouched, the next follow-up's retraction starts included.
    let (r, follow, second) = found_wrong();
    let third = push(&r, 3);
    let again = follow_up_of_round_2(&r, &third, &second);
    assert_eq!(retraction_choice(&r, &again), (json!(true), false));

    // Left out in the first, it starts left out in the next, and in the one after that the user left
    // untouched.
    let first_id = follow.file_name().unwrap().to_str().unwrap();
    r.w.ok(&["draft", first_id, "leave-out", "retract-r2-c1"]);
    assert_eq!(retractions(&r, &again).len(), 1);
    assert_eq!(retraction_choice(&r, &again), (json!(false), false));
    let last = follow_up_of_round_2(&r, &push(&r, 4), &third);
    assert_eq!(retraction_choice(&r, &last), (json!(false), false));
}

#[test]
fn a_retraction_discarded_in_an_unsubmitted_follow_up_starts_discarded_in_the_next() {
    let (r, follow, second) = found_wrong();
    let first_id = follow.file_name().unwrap().to_str().unwrap();
    r.w.ok(&["draft", first_id, "remove", "retract-r2-c1"]);
    let again = follow_up_of_round_2(&r, &push(&r, 3), &second);
    assert_eq!(retraction_choice(&r, &again), (Value::Null, true));
}
