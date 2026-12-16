//! Black-box tests of re-reviews: when the author pushes commits that change a PR's code after a review
//! the user has not posted, skipped, or removed, whooper sync puts a review of the new head on the
//! recheck list, once per head. The PRs live in a local origin (rebases::Rebases), and the helpers
//! come from follow_ups.rs, whose follow-ups cover the reviews the user posted as a comment.

use std::fs;

use crate::common::*;
use crate::follow_ups::{LIST, changed_pr, listed, on_github, posted, sync};
use crate::rebases::{REPO, lines};
use serde_json::{Value, json};

const REASON: &str = "New commits changed the code since this PR's last review, which you have not posted, so this run reviews the PR again.";

#[test]
fn a_sync_queues_one_re_review_for_each_new_head_that_changes_the_code_of_an_unposted_review() {
    let (r, run, _first, second) = changed_pr();
    // A request's parent head and Review anyway's full review hold only at the head they were asked at.
    let mut ran = read_json(&run.join("run.json"));
    ran["base_sha"] = json!("0".repeat(40));
    ran["force_full"] = json!(true);
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    let entry = &synced["prs"][0];
    assert_eq!(
        (
            &entry["outcome"],
            &entry["code_change"],
            &entry["rereview_queued"],
            &entry["follow_up_queued"]
        ),
        (
            &json!("new_commits"),
            &json!(true),
            &json!(true),
            &Value::Null
        )
    );
    assert_eq!(synced["message"], "1 with new commits, 1 re-review queued");
    assert_eq!(
        listed(&r).unwrap(),
        json!({"kind": "first_review", "repo": REPO, "pr": 12, "head_sha": second, "base_ref": "main",
               "source": "github_request", "slack": null, "reason": REASON, "queued_by": "sync"})
    );

    // A later sync finds the same head listed and lists nothing again.
    let again = sync(&r);
    assert_eq!(again["prs"][0]["rereview_queued"], Value::Null);
    assert_eq!(again["message"], "1 with new commits");

    // The next round reviews it, even with no poll item for the PR.
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");

    // Once a review of that head ran, the head gets none again.
    let record = r.w.state.join(format!(
        "prs/sample-org-plain-repo-12/{second}.first_review.json"
    ));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"status": "done", "failures": 0}"#).unwrap();
    fs::remove_file(r.w.state.join(LIST)).unwrap();
    assert_eq!(sync(&r)["prs"][0]["rereview_queued"], Value::Null);
    assert_eq!(listed(&r), None);

    // A newer head with another change replaces a re-review that still waits.
    fs::remove_file(&record).unwrap();
    sync(&r);
    let third = r.commit(
        "pr-12",
        &[("a.txt", &lines().replace("line 15\n", "line 15c\n"))],
        "again",
    );
    on_github(&r, "OPEN", &third);
    assert_eq!(sync(&r)["prs"][0]["rereview_queued"], true);
    assert_eq!(listed(&r).unwrap()["head_sha"], third);
}

#[test]
fn a_review_whooper_request_queued_gets_a_re_review_only_when_queued_with_rereview() {
    let (r, run, _first, second) = changed_pr();
    let mut ran = read_json(&run.join("run.json"));
    ran["source"] = json!("request");
    ran["rereview"] = json!(false);
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["outcome"], "new_commits");
    assert_eq!(synced["prs"][0]["rereview_queued"], Value::Null);
    assert_eq!(listed(&r), None);

    // Asked with --rereview, its new commits queue a re-review that keeps asking for the next.
    ran["rereview"] = json!(true);
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    assert_eq!(sync(&r)["prs"][0]["rereview_queued"], true);
    let item = listed(&r).unwrap();
    assert_eq!(
        (&item["source"], &item["rereview"]),
        (&json!("request"), &json!(true))
    );
}

#[test]
fn a_review_requested_before_requests_could_run_once_keeps_its_re_reviews() {
    let (r, run, _first, second) = changed_pr();
    // Whooper's page queued it before whooper request wrote rereview, when every request re-reviewed.
    let mut ran = read_json(&run.join("run.json"));
    ran["source"] = json!("request");
    ran.as_object_mut().unwrap().remove("rereview");
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    on_github(&r, "OPEN", &second);
    assert_eq!(sync(&r)["prs"][0]["rereview_queued"], true);
}

#[test]
fn no_re_review_for_a_rebase_a_posted_skipped_or_removed_review_a_merged_pr_or_a_listed_pr() {
    // A rebase that changes no code.
    let (r, _run, head) = crate::rebases::rebased_pr();
    on_github(&r, "OPEN", &head);
    assert_eq!(sync(&r)["prs"][0]["outcome"], "rebased");
    assert_eq!(listed(&r), None);

    type Setup = fn(&crate::rebases::Rebases, &std::path::Path, &str, &str);
    let cases: [(&str, &str, Setup); 6] = [
        ("an approval", "OPEN", |_, run, first, _| {
            posted(run, first, "APPROVE")
        }),
        ("a review the user skipped", "OPEN", |_, run, _, _| {
            fs::write(run.join("skipped-by-user"), "").unwrap()
        }),
        ("a review the user removed", "OPEN", |_, run, _, _| {
            fs::write(run.join("removed-by-user"), "").unwrap()
        }),
        ("a merged PR", "MERGED", |_, _, _, _| {}),
        ("a head reviewed already", "OPEN", |r, _, _, second| {
            let record = r.w.state.join(format!(
                "prs/sample-org-plain-repo-12/{second}.first_review.json"
            ));
            fs::create_dir_all(record.parent().unwrap()).unwrap();
            fs::write(&record, r#"{"status": "failed", "failures": 3}"#).unwrap();
        }),
        (
            "a PR the recheck list holds for a follow-up",
            "OPEN",
            |r, _, first, _| {
                let follow_up = json!({"kind": "follow_up", "repo": REPO, "pr": 12, "head_sha": first,
                                   "base_ref": "main", "source": "follow_up", "slack": null, "reason": "r"});
                fs::create_dir_all(r.w.state.join("rechecks")).unwrap();
                fs::write(r.w.state.join(LIST), follow_up.to_string()).unwrap();
            },
        ),
    ];
    for (what, state, setup) in cases {
        let (r, run, first, second) = changed_pr();
        setup(&r, &run, &first, &second);
        let before = listed(&r);
        on_github(&r, state, &second);
        let synced = sync(&r);
        assert_eq!(listed(&r), before, "{what}: {synced}");
        assert!(
            !synced["message"].as_str().unwrap().contains("re-review"),
            "{what}: {synced}"
        );
    }

    // A comment the user posted gets a follow-up, and no re-review besides.
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(synced["message"], "1 with new commits, 1 follow-up queued");
    assert_eq!(listed(&r).unwrap()["kind"], "follow_up");
}
