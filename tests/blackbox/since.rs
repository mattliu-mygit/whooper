//! Black-box tests of what the commits since a review change of it: whooper sync, and whooper sync
//! --run as the page runs it when a review opens, fetch the PR's new head into the cache's clone and
//! save since.json, which whooper show gives as since_impact: which places, layers, and draft comments
//! sit on lines the author's new commits change, leaving out what the base branch brought. The PR lives
//! in rebases.rs's local origin, with gh's GraphQL read answered from graphql.json.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use crate::rebases::{RUN_ID, Rebases, lines, rebased_pr};
use serde_json::{Value, json};

/// a.txt at the PR's first head: line 15 changed and a line added after it, so lines 15 and 16 are the
/// PR's and the diff's hunk shows lines 12 to 19.
fn changed_a() -> String {
    lines().replace("line 15\n", "line fifteen\nline 15b\n")
}

/// PR 12 changes a.txt and adds b.txt; its review at that head has places on a.txt lines 12-13 (p1)
/// and 15-16 (p2) and on b.txt (p3), a layer for each file, Whooper's question on a.txt line 16, and the
/// user's comment on line 13. Returns the Rebases, the run, and the reviewed head.
fn reviewed_pr() -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let first = r.commit(
        "pr-12",
        &[("a.txt", &changed_a()), ("b.txt", "b1\nb2\n")],
        "the PR",
    );
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    let place = |id: &str, path: &str, start: i64, end: i64| {
        json!({"id": id, "title": format!("Place {id}"), "path": path, "start_line": start, "end_line": end,
               "does": "d", "risk": "r", "check": "c", "evidence": {"kind": "read", "detail": "Read it."}})
    };
    let layer = |id: &str, path: &str, end: i64| {
        json!({"id": id, "title": id, "intent": "i", "read_hint": "read",
               "ranges": [{"path": path, "start_line": 1, "end_line": end}]})
    };
    let overview = json!({"summary": "s", "verdict_reason": "r", "before_after": [],
        "places": [place("p1", "a.txt", 12, 13), place("p2", "a.txt", 15, 16), place("p3", "b.txt", 1, 2)],
        "layers": [layer("l1", "a.txt", 19), layer("l2", "b.txt", 2)],
        "flow": null, "checked": [], "not_checked": []});
    fs::write(run.join("overview.json"), overview.to_string()).unwrap();
    r.w.ok(&["draft", RUN_ID, "add", "a.txt", "RIGHT", "13", "Mine."]);
    (r, run, first)
}

/// Has gh answer a GraphQL read with PR 12 open at head on main.
fn answer(r: &Rebases, head: &str) {
    let reply = json!({"data": {"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1},
        "p0": {"pullRequest": {"state": "OPEN", "headRefOid": head, "baseRefName": "main", "headRefName": "pr-12",
               "isCrossRepository": false, "commits": {"nodes": [{"commit": {"oid": head}}]}}}}});
    fs::write(r.w.fakes.join("graphql.json"), reply.to_string()).unwrap();
}

fn impact(r: &Rebases) -> Value {
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", RUN_ID])).unwrap();
    shown["since_impact"].clone()
}

fn changed(impact: &Value, part: &str) -> Value {
    impact[part]["changed"].clone()
}

#[test]
fn a_sync_saves_which_places_layers_and_drafts_the_new_commits_change() {
    let (r, run, first) = reviewed_pr();
    assert_eq!(impact(&r), Value::Null);
    let head = r.commit(
        "pr-12",
        &[(
            "a.txt",
            &changed_a().replace("line 15b\n", "line 15b, explained\n"),
        )],
        "explain 15b",
    );
    answer(&r, &head);
    let synced: Value = serde_json::from_str(&r.w.ok(&["sync"])).unwrap();
    assert_eq!(synced["prs"][0]["code_change"], true);
    let saved = read_json(&run.join("since.json"));
    assert_eq!(
        (&saved["reviewed_head"], &saved["head"]),
        (&json!(first), &json!(head))
    );
    assert_eq!(saved["files"]["a.txt"]["lines"], json!([[16, 16]]));
    let impact = impact(&r);
    assert_eq!(impact["base"], "same_base");
    assert_eq!(impact["files"], 1);
    assert_eq!(impact["places"]["ids"], json!(["p1", "p2", "p3"]));
    assert_eq!(changed(&impact, "places"), json!(["p2"]));
    assert_eq!(changed(&impact, "layers"), json!(["l1"]));
    assert_eq!(impact["drafts"]["ids"], json!(["1", "you-1"]));
    assert_eq!(changed(&impact, "drafts"), json!(["1"]));
    // The fetch left no ref in the clone.
    let clone = r.w.root().join("cache/whooper/repos/sample-org-plain-repo");
    assert_eq!(r.w.git(&clone, &["for-each-ref", "refs/whooper"]), "");
}

#[test]
fn after_a_rebase_only_the_authors_own_change_counts_at_the_reviewed_heads_lines() {
    let (r, run, first) = reviewed_pr();
    // main gains 5 lines at the top of a.txt and changes its line 2, outside the PR's lines.
    let top: String = (1..=5).map(|n| format!("top {n}\n")).collect();
    r.commit(
        "main",
        &[(
            "a.txt",
            &format!("{top}{}", lines().replace("line 2\n", "line two\n")),
        )],
        "main moves",
    );
    let main = r.git(&["rev-parse", "main"]);
    let rebased = r.rebase("pr-12", &main, &format!("{first}~1"));
    // Then the author changes what was line 19 at the reviewed head, 5 lines lower now.
    let at_head = format!("{top}{}", changed_a().replace("line 2\n", "line two\n"));
    let head = r.commit(
        "pr-12",
        &[("a.txt", &at_head.replace("line 18\n", "line eighteen\n"))],
        "rename 18",
    );
    assert_ne!(rebased, head);
    answer(&r, &head);
    r.w.ok(&["sync"]);
    let saved = read_json(&run.join("since.json"));
    assert_eq!(saved["base"], "replayed");
    // line 18 is line 19 at the reviewed head, after line 15 became two lines.
    assert_eq!(saved["files"]["a.txt"]["lines"], json!([[19, 19]]));
    assert_eq!(saved["files"].as_object().unwrap().len(), 1);
    let impact = impact(&r);
    assert_eq!(changed(&impact, "places"), json!([]));
    assert_eq!(changed(&impact, "drafts"), json!([]));
    assert_eq!(changed(&impact, "layers"), json!(["l1"]));
}

#[test]
fn a_rebase_that_changes_no_code_has_no_impact() {
    let (r, run, head) = rebased_pr();
    answer(&r, &head);
    let synced: Value = serde_json::from_str(&r.w.ok(&["sync"])).unwrap();
    assert_eq!(synced["prs"][0]["outcome"], "rebased");
    assert!(!run.join("since.json").exists());
    assert_eq!(impact(&r), Value::Null);
}

#[test]
fn the_pages_check_of_one_pr_saves_its_head_as_a_sync_would_and_keeps_the_others() {
    let (r, run, first) = reviewed_pr();
    // The last sync read PR 12 at the reviewed head, and another PR.
    let other = json!({"repo": "sample-org/other", "pr": 7, "run_id": "x", "asked": true, "state": "open",
                       "head_sha": "c".repeat(40), "outcome": "open"});
    let mine = json!({"repo": "sample-org/plain-repo", "pr": 12, "run_id": RUN_ID, "asked": true,
                      "state": "open", "head_sha": first, "reviewed_head": first, "outcome": "open"});
    let last = json!({"format": 1, "started_at": "2020-01-01T00:00:00Z", "ended_at": "2020-01-01T00:00:05Z",
        "result": "done", "message": "nothing new", "asked": 2, "calls": 1, "counts": {}, "rate_limit": null,
        "errors": [], "prs": [other, mine], "branches": {}});
    fs::create_dir_all(r.w.state.join("sync")).unwrap();
    fs::write(r.w.state.join("sync/last.json"), last.to_string()).unwrap();
    // A poll since that sync saw the reviewed head, which the check's newer head outdates.
    r.poll(&[r.item(12, &first, "main")]);

    let head = r.commit(
        "pr-12",
        &[(
            "a.txt",
            &changed_a().replace("line 13\n", "line thirteen\n"),
        )],
        "rename 13",
    );
    answer(&r, &head);
    let checked: Value = serde_json::from_str(&r.w.ok(&["sync", "--run", RUN_ID])).unwrap();
    assert_eq!(checked["checked"], true);
    assert_eq!(checked["entry"]["head_sha"], head);
    assert_eq!(checked["entry"]["code_change"], true);
    let saved = read_json(&r.w.state.join("sync/last.json"));
    assert_eq!(saved["message"], "nothing new");
    assert_eq!(saved["prs"].as_array().unwrap().len(), 2);
    assert_eq!(saved["prs"][0]["repo"], "sample-org/other");
    assert_eq!(saved["prs"][1]["outcome"], "new_commits");
    assert_eq!(
        saved["branches"]["sample-org/plain-repo#12"]["base_ref"],
        "main"
    );
    let review = &r.w.status()["reviews"][0];
    assert_eq!(review["pr_head_sha"], head);
    assert!(run.join("since.json").exists());
    assert_eq!(changed(&impact(&r), "places"), json!(["p1"]));
    assert_eq!(changed(&impact(&r), "drafts"), json!(["you-1"]));

    // An earlier review of the PR is not checked, and asks GitHub nothing.
    fs::remove_file(r.w.fakes.join("graphql.json")).unwrap();
    let earlier = "20310726T010246Z-12";
    fs::create_dir_all(r.w.state.join("runs").join(earlier)).unwrap();
    let skipped: Value = serde_json::from_str(&r.w.ok(&["sync", "--run", earlier])).unwrap();
    assert_eq!(skipped["checked"], false);
}

#[test]
fn the_pages_check_fails_when_github_cannot_be_read() {
    let (r, _run, _first) = reviewed_pr();
    let out = r.w.run(&["sync", "--run", RUN_ID]);
    assert!(!out.status.success());
    assert!(!r.w.state.join("sync/last.json").exists());
}

#[test]
fn after_a_merge_of_a_base_that_edited_the_prs_lines_the_files_both_edited_are_named() {
    let (r, run, _first) = reviewed_pr();
    // main changes the PR's line 15 and line 2, and the author merges it, keeping their own line 15
    // and taking main's line 2.
    let main = lines()
        .replace("line 2\n", "line two\n")
        .replace("line 15\n", "line XV\n");
    r.commit("main", &[("a.txt", &main)], "main moves");
    let merged = changed_a().replace("line 2\n", "line two\n");
    let head = r.commit(
        "pr-12-merged",
        &[("a.txt", &merged), ("b.txt", "b1\nb2\n")],
        "merge main",
    );
    answer(&r, &head);
    r.w.ok(&["sync"]);
    let saved = read_json(&run.join("since.json"));
    assert_eq!(
        (&saved["base"], &saved["resolved"]["files"]),
        (&json!("resolved"), &json!(["a.txt"]))
    );
    // The replay kept the PR's line 15 and took main's line 2, so the author changed nothing since.
    assert_eq!(saved["files"], json!({}));
    let impact = impact(&r);
    assert_eq!(impact["base"], "resolved");
    assert_eq!(impact["resolved"]["files"], json!(["a.txt"]));
}
