//! Black-box tests of re-reviews: when the author pushes commits that change a PR's code after a review
//! the user has not posted or removed, of a PR they did not park, whooper sync puts a review of the
//! new head on the recheck list, once per head. The PRs live in a local origin (rebases::Rebases),
//! and the helpers come from follow_ups.rs, whose follow-ups cover the reviews the user posted as a
//! comment. A re-review reviews what changed since the earlier review, unless it can't build on it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::follow_ups::{
    LIST, asked_now, changed_pr, conversation, listed, on_github, posted, sync,
};
use crate::rebases::{REPO, RUN_ID, Rebases, lines};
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
        asked_now(listed(&r).unwrap()),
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
fn no_re_review_for_a_rebase_a_posted_or_removed_review_a_parked_or_merged_pr_or_a_listed_pr() {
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
        ("a PR the user parked", "OPEN", |_, run, _, _| park(run)),
        ("a review the user removed", "OPEN", |_, run, _, _| {
            remove(run)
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

/// Runs whooper-review on item with a fake agent, and gh answering the conversation read; its run.
fn rereview(r: &Rebases, item: &Value) -> PathBuf {
    r.w.fake_claude("");
    r.w.fake(
        "gh",
        r#"case "$*" in
  *conversation.graphql*) cat "${0%/*}/conversation.json" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
    );
    fs::write(
        r.w.fakes.join("conversation.json"),
        conversation().to_string(),
    )
    .unwrap();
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

#[test]
fn a_re_review_reviews_only_what_changed_since_the_earlier_review() {
    let (r, _, first, second) = changed_pr();
    let run = rereview(&r, &r.item(12, &second, "main"));
    assert_eq!(
        read_json(&run.join("run.json"))["scope"],
        json!({"incremental": true, "since_head": first, "reason": null})
    );
    let patch = fs::read_to_string(run.join("since.patch")).unwrap();
    assert!(
        patch.contains("-line 15b\n+line 15b, explained\n"),
        "{patch}"
    );
    assert!(!patch.contains("+line fifteen"), "{patch}");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        "## What this review reads".to_string(),
        format!(
            "Whooper reviewed this PR before, at head `{}`",
            &first[..12]
        ),
        format!("holds `git diff {} {}`", &first[..12], &second[..12]),
        format!(
            "Your task is the change in `{}`",
            run.join("since.patch").display()
        ),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
}

/// A re-review of changed_pr's second head, after setup changed the earlier review's run folder or the
/// item, reads the whole PR for reason, saying the head it would have built on: since_head, else the
/// first head, or none when there is no earlier review.
fn reads_the_whole_pr(reason: &str, setup: fn(&Path, &mut Value), since_head: Option<&str>) {
    let (r, earlier, first, second) = changed_pr();
    let mut item = r.item(12, &second, "main");
    setup(&earlier, &mut item);
    let since_head = match reason {
        "no earlier review to build on" => Value::Null,
        _ => json!(since_head.unwrap_or(&first)),
    };
    let run = rereview(&r, &item);
    assert_eq!(
        read_json(&run.join("run.json"))["scope"],
        json!({"incremental": false, "since_head": since_head, "reason": reason})
    );
    assert!(!run.join("since.patch").exists(), "{reason}");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(!prompt.contains("## What this review reads"), "{reason}");
}

#[test]
fn a_re_review_reads_the_whole_pr_when_you_asked_for_a_full_review() {
    reads_the_whole_pr(
        "you asked for a full review",
        |_, item| item["force_full"] = json!(true),
        None,
    );
}

#[test]
fn a_re_review_reads_the_whole_pr_when_the_earlier_review_skipped_the_diff() {
    reads_the_whole_pr(
        "the earlier review did not read the whole diff",
        |run, _| {
            let mut found = read_json(&run.join("findings.json"));
            (found["status"], found["skip_reason"]) = (json!("skipped"), json!("Too big."));
            fs::write(run.join("findings.json"), found.to_string()).unwrap();
        },
        None,
    );
}

#[test]
fn a_re_review_reads_the_whole_pr_when_the_reviewed_head_is_gone() {
    let gone = "f".repeat(40);
    reads_the_whole_pr(
        "the reviewed head is gone",
        |run, _| {
            let mut ran = read_json(&run.join("run.json"));
            ran["head_sha"] = json!("f".repeat(40));
            fs::write(run.join("run.json"), ran.to_string()).unwrap();
        },
        Some(&gone),
    );
}

#[test]
fn a_re_review_reads_the_whole_pr_without_an_earlier_review() {
    reads_the_whole_pr(
        "no earlier review to build on",
        |run, _| fs::remove_dir_all(run).unwrap(),
        None,
    );
}

#[test]
fn a_re_review_reads_the_whole_pr_when_the_user_removed_the_earlier_review() {
    // Its findings aren't carried, so nothing would cover the rest.
    reads_the_whole_pr("no earlier review to build on", |run, _| remove(run), None);
}

#[test]
fn a_re_review_reads_the_whole_pr_when_the_earlier_review_read_this_same_head() {
    reads_the_whole_pr(
        "the earlier review read this same head",
        |run, item| item["head_sha"] = read_json(&run.join("run.json"))["head_sha"].clone(),
        None,
    );
}

#[test]
fn a_re_review_whose_change_since_conflicts_with_a_merged_base_replays_the_reviewed_side_and_names_the_files()
 {
    // The author merges a base that changed the PR's line 15 too, keeps their own line 15, and rewrites
    // line 15b; main also changes line 2, which the PR leaves alone.
    let (r, _, first, _) = changed_pr();
    let main = r.commit(
        "main",
        &[(
            "a.txt",
            &lines()
                .replace("line 2\n", "line two\n")
                .replace("line 15\n", "line XV\n"),
        )],
        "main moves",
    );
    let merged = lines()
        .replace("line 2\n", "line two\n")
        .replace("line 15\n", "line fifteen\nline 15b, merged\n");
    let head = r.commit("pr-12-merged", &[("a.txt", &merged)], "merge main");
    let run = rereview(&r, &r.item(12, &head, "main"));
    let reviewed_base = r.git(&["rev-parse", &format!("{first}~1")]);
    assert_eq!(
        read_json(&run.join("run.json"))["scope"],
        json!({"incremental": true, "since_head": first, "reason": null,
               "resolved": {"files": ["a.txt"], "old_base": reviewed_base, "new_base": main}})
    );
    // The replay kept the PR's line 15 over main's, so the change since is the author's line 15b, and
    // main's line 2 stays out.
    let patch = fs::read_to_string(run.join("since.patch")).unwrap();
    assert!(patch.contains("-line 15b\n+line 15b, merged\n"), "{patch}");
    assert!(!patch.contains("line two"), "{patch}");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        format!(
            "Where both edited the same lines, in `a.txt`, `{}` may show the base's edits as if the author made them.",
            run.join("since.patch").display()
        ),
        format!(
            "`{}` holds the base's own changes to those files since `{}`'s merge base: before you call a change in those files the author's, check that the base did not make it.",
            run.join("base-edits.patch").display(),
            &first[..12]
        ),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
    // The base's own change to a.txt: line 15 is the one both edited, and line 2 is the base's alone.
    let edits = fs::read_to_string(run.join("base-edits.patch")).unwrap();
    assert!(edits.contains("-line 15\n+line XV\n"), "{edits}");
    assert!(edits.contains("-line 2\n+line two\n"), "{edits}");
}

#[test]
fn a_re_review_reads_the_whole_pr_when_its_change_since_does_not_replay_even_with_its_side_winning()
{
    // main deletes a.txt, which the PR changes, and the author merges main keeping their a.txt: a
    // conflict over the whole file, which no side of a hunk settles.
    let (r, _, first, _) = changed_pr();
    r.git(&["rm", "--quiet", "a.txt"]);
    r.git(&["commit", "--quiet", "-m", "main deletes a.txt"]);
    let merged = lines().replace("line 15\n", "line fifteen\nline 15b, merged\n");
    let head = r.commit("pr-12-merged", &[("a.txt", &merged)], "merge main");
    let run = rereview(&r, &r.item(12, &head, "main"));
    assert_eq!(
        read_json(&run.join("run.json"))["scope"],
        json!({"incremental": false, "since_head": first, "reason": "replaying onto the moved base conflicted"})
    );
}

#[test]
fn a_re_review_of_a_stacked_pr_restacked_on_its_amended_parent_reads_only_the_childs_change() {
    // PR 11 changes line 5; PR 12, stacked on it, changes line 15 and gets a review.
    let r = Rebases::new();
    let parent = r.commit(
        "pr-11",
        &[("a.txt", &lines().replace("line 5\n", "line five\n"))],
        "the parent",
    );
    r.git(&["branch", "pr-12", "pr-11"]);
    let child = lines().replace("line 5\n", "line five\n");
    let first = r.commit(
        "pr-12",
        &[("a.txt", &child.replace("line 15\n", "line fifteen\n"))],
        "the child",
    );
    r.review(RUN_ID, &r.item(12, &first, "pr-11"), "pr-11", "a.txt", 15);
    // The parent's author amends its commit, rewriting line 5 again, and the child is restacked onto
    // it and changes line 15 once more. The first head's merge base with the parent's new head is main,
    // below the parent's old commit, whose line 5 conflicts with the amended one.
    let amended = r.commit(
        "pr-11-amended",
        &[("a.txt", &lines().replace("line 5\n", "line 5, amended\n"))],
        "the parent, amended",
    );
    r.rebase("pr-12", &amended, &parent);
    let restacked = lines()
        .replace("line 5\n", "line 5, amended\n")
        .replace("line 15\n", "line fifteen, explained\n");
    let second = r.commit("pr-12", &[("a.txt", &restacked)], "answer the review");
    let run = rereview(&r, &r.item(12, &second, "pr-11-amended"));
    assert_eq!(
        read_json(&run.join("run.json"))["scope"],
        json!({"incremental": true, "since_head": first, "reason": null})
    );
    let patch = fs::read_to_string(run.join("since.patch")).unwrap();
    assert!(
        patch.contains("-line fifteen\n+line fifteen, explained\n"),
        "{patch}"
    );
    assert!(!patch.contains("line 5"), "{patch}");
}

/// Puts PR 12's review at head on the recheck list with its record retry, as whooper request --queue
/// and whooper rerun leave a review the user asked for; full as Review anyway asks for one.
fn asked(r: &Rebases, head: &str, full: bool) -> Value {
    let mut item = r.item(12, head, "main");
    item["source"] = json!("request");
    if full {
        item["force_full"] = json!(true);
    }
    fs::create_dir_all(r.w.state.join("rechecks")).unwrap();
    fs::write(r.w.state.join(LIST), item.to_string()).unwrap();
    let record = r.w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        &record,
        json!({"status": "retry", "failures": 0, "asked": true, "started_at": "2031-07-27T01:00:00Z"})
            .to_string(),
    )
    .unwrap();
    item
}

#[test]
fn a_re_review_the_user_asked_for_of_a_head_that_only_rebased_runs_no_agent_and_keeps_the_review() {
    let (r, run, head) = crate::rebases::rebased_pr();
    // The agent leaves a mark when it runs.
    r.w.fake_claude(r#"touch "${0%/*}/agent-ran""#);
    asked(&r, &head, false);
    let out = r.w.run(&["round", "--user"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    // Select keeps the review, as for a head nobody asked for, so no review starts.
    assert!(
        text.contains(&format!(
            "whooper-select: dropped {REPO}#12 first_review: rebased with no change to the PR's own lines; review {RUN_ID} still applies"
        )),
        "{text}"
    );
    assert!(!r.w.fakes.join("agent-ran").exists(), "{text}");
    let runs: Vec<String> = fs::read_dir(r.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(runs, [RUN_ID], "{text}");
    let record = r.record(12, &head).unwrap();
    assert_eq!(
        (&record["status"], &record["carried_from"]),
        (&json!("done"), &json!(RUN_ID))
    );
    let rebased = read_json(&run.join("rebased.json"));
    assert_eq!(
        (&rebased["head_sha"], &rebased["by"]),
        (&json!(head), &json!("select"))
    );
    let detail = r.item_of(RUN_ID)["detail"].as_str().unwrap().to_string();
    assert!(detail.ends_with(" · rebased, no code change"), "{detail}");
    assert_eq!(listed(&r), None, "{text}");
}

#[test]
fn a_review_that_starts_at_a_head_that_only_rebased_keeps_the_review_without_its_agent() {
    let (r, run, head) = crate::rebases::rebased_pr();
    r.w.fake_claude(r#"touch "${0%/*}/agent-ran""#);
    let item = asked(&r, &head, false);
    let item_path = r.w.root().join("asked.json");
    fs::write(&item_path, item.to_string()).unwrap();
    // A review that reaches whooper-review without select's check makes the same one as it starts.
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        run.to_str().unwrap()
    );
    assert!(!r.w.fakes.join("agent-ran").exists());
    let rebased = read_json(&run.join("rebased.json"));
    assert_eq!(
        (&rebased["head_sha"], &rebased["by"]),
        (&json!(head), &json!("review"))
    );
    assert_eq!(r.record(12, &head).unwrap()["carried_from"], json!(RUN_ID));
}

#[test]
fn a_full_review_the_user_asked_for_of_a_head_that_only_rebased_still_reviews() {
    let (r, run, head) = crate::rebases::rebased_pr();
    let item = asked(&r, &head, true);
    let new = rereview(&r, &item);
    assert_ne!(new, run);
    assert_eq!(
        read_json(&new.join("run.json"))["scope"]["reason"],
        "you asked for a full review"
    );
    assert!(!run.join("rebased.json").exists());
}
