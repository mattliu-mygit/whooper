//! Black-box tests of findings and drafts carried into a later review: when whooper-review reviews a PR
//! again, the findings and the user's drafts of its newest earlier review they did not submit come
//! along, placed where the review's agent says (findings.json's carried) or moved by line, with the
//! user's text. The PR lives in a local origin (rebases::Rebases); claude is a fake whose structured
//! output a test sets.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::rebases::{RUN_ID, Rebases, lines};
use serde_json::{Value, json};

/// The user's edit of the earlier review's question on a.txt line 16.
const EDITED: &str = "**question:** Why 15b, Sam?";
/// The comment the user added on a.txt line 15.
const ADDED: &str = "Rename this; `fifteen` reads oddly.";

/// PR 12 changes line 15 of a.txt into "line fifteen" and "line 15b", reviewed at that head as RUN_ID,
/// whose question on line 16 the user edited and next to which they added a comment on line 15. The
/// author then pushes a head whose a.txt is next's, given the first head's: returns the Rebases, the
/// earlier run, and the new head.
fn pr_with_drafts(next: impl Fn(&str) -> String) -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let earlier = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    let drafts = json!({"event": "COMMENT", "message": "",
        "findings": {"1": {"included": true, "text": EDITED}, "you-1": {"included": true}},
        "comments": [{"id": "you-1", "path": "a.txt", "line": 15, "side": "RIGHT", "text": ADDED, "origin": "user"}]});
    fs::write(earlier.join("drafts.json"), drafts.to_string()).unwrap();
    let second = r.commit("pr-12", &[("a.txt", &next(&changed))], "more");
    (r, earlier, second)
}

/// Two lines added at the top of a.txt, which move "line fifteen" to line 17 and "line 15b" to 18.
fn two_on_top(a: &str) -> String {
    format!("line 0a\nline 0b\n{a}")
}

/// Reviews PR 12 at head with a fake claude whose findings.json holds extra, as findings and carried,
/// running script first; returns the run.
fn review(r: &Rebases, head: &str, extra: Value, script: &str) -> PathBuf {
    r.w.fake_claude(script);
    let mut output = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    for (k, v) in extra.as_object().unwrap() {
        output[k] = v.clone();
    }
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": output});
    fs::write(r.w.fakes.join("result.json"), result.to_string()).unwrap();
    let item = r.w.root().join("item.json");
    fs::write(&item, r.item(12, head, "main").to_string()).unwrap();
    let out = r.w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

fn show(r: &Rebases, run: &Path) -> Value {
    serde_json::from_str(&r.w.ok(&["show", &run.file_name().unwrap().to_string_lossy()])).unwrap()
}

/// The drafts' carried comment from the earlier draft id.
fn carried<'a>(shown: &'a Value, from: &str) -> &'a Value {
    shown["drafts"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["carried"]["id"] == from)
        .unwrap_or_else(|| panic!("no comment carried from {from}: {shown}"))
}

#[test]
fn the_review_places_each_draft_and_whooper_copies_the_users_text_and_choice() {
    let (r, _, second) = pr_with_drafts(two_on_top);
    let carried_entries = json!({"carried": [
        {"from": "1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 18},
        {"from": "you-1", "status": "check_nearby", "path": "a.txt", "side": "RIGHT", "line": 17, "note": "lines 15–16 changed"}]});
    let run = review(&r, &second, carried_entries, "");

    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        "## Findings and drafts from the previous review".to_string(),
        format!(
            "#### 1: `a.txt` line 16 at `{}`, included\n\nThe previous review drafted it.\n\n> {EDITED}",
            &read_json(&r.w.state.join("runs").join(RUN_ID).join("run.json"))["head_sha"]
                .as_str()
                .unwrap()[..12]
        ),
        "#### you-1: `a.txt` line 15 at".into(),
        format!("Sam wrote it.\n\n> {ADDED}"),
        "put\n   it in `dropped` with the reason \"the user already says this\"".into(),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }

    let shown = show(&r, &run);
    let question = carried(&shown, "1");
    assert_eq!(
        (
            &question["id"],
            &question["line"],
            &question["text"],
            &question["origin"],
            &question["kind"]
        ),
        (
            &json!("carried-1"),
            &json!(18),
            &json!(EDITED),
            &json!("finding"),
            &json!("question")
        )
    );
    assert_eq!(question["carried"]["status"], "still_applies");
    assert_eq!(question["carried"]["how"], "review");
    assert_eq!(question["carried"]["run_id"], RUN_ID);
    assert_eq!(question["carried"].get("note"), None);
    let comment = carried(&shown, "you-1");
    assert_eq!(
        (&comment["line"], &comment["text"], &comment["origin"]),
        (&json!(17), &json!(ADDED), &json!("user"))
    );
    assert_eq!(
        comment["carried"]["note"],
        "Check this still applies: lines 15–16 changed"
    );
    // Both start included, as the user had them; the drafts hold no "included" in a comment.
    let choices = &shown["drafts"]["findings"];
    assert_eq!(choices["carried-1"], json!({"included": true}));
    assert_eq!(choices["carried-2"], json!({"included": true}));
    assert_eq!(comment.get("included"), None);
    // The included question argues against approving, as it did in the earlier review.
    assert_eq!(shown["safe_to_approve"], false);
    assert_eq!(shown["drafts"]["event"], "COMMENT");

    // whooper draft changes a carried comment as it does one the user added, and submit posts the
    // question as the finding would have, with the AI line and its label, and the user's own as written.
    let run_id = run.file_name().unwrap().to_string_lossy().to_string();
    r.w.ok(&["draft", &run_id, "text", "carried-2", "Rename it, please."]);
    fs::write(r.w.fakes.join("head"), &second).unwrap();
    r.w.ok(&["submit", &run_id, "--print"]);
    let request = read_json(&run.join("submit-request.json"));
    assert_eq!(
        request["comments"],
        json!([
            {"path": "a.txt", "line": 18, "side": "RIGHT", "body": format!("AI comment (vetted)\n\n{EDITED}")},
            {"path": "a.txt", "line": 17, "side": "RIGHT", "body": "Rename it, please."}])
    );
}

/// The run's review as whooper status lists it.
fn listed(r: &Rebases, run: &Path) -> (Value, Value) {
    let status = r.w.status();
    let id = run.file_name().unwrap().to_string_lossy().to_string();
    let review = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["run_id"] == id)
        .unwrap_or_else(|| panic!("no review {id}: {status}"))
        .clone();
    let item = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("no item {id}: {}", status["items"]));
    (review, item)
}

#[test]
fn status_counts_a_rereviews_carried_drafts_that_still_apply_beside_its_new_findings() {
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    // The review found nothing new, kept the user's comment, and called the question fixed.
    let entries = json!({"approval": {"verdict": "look_first", "reason": "No new findings."},
        "carried": [
        {"from": "1", "status": "fixed", "path": "a.txt", "side": "RIGHT", "line": 18, "reason": "Fixed in a1b2c3d: gone"},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 17}]});
    let run = review(&r, &second, entries, "");
    let id = run.file_name().unwrap().to_string_lossy().to_string();
    // The earlier run's ID is from 2031, so it would be the PR's newest; the new run carries what it
    // needs, so without the earlier one the list shows the new one's row.
    fs::remove_dir_all(&earlier).unwrap();
    let (listed_review, item) = listed(&r, &run);
    assert_eq!(
        (&listed_review["findings"], &listed_review["carried_drafts"]),
        (&json!(0), &json!(1))
    );
    let detail = item["detail"].as_str().unwrap();
    assert!(
        detail.ends_with("0 new findings · 1 draft still applies"),
        "{detail}"
    );

    // Including the question Whooper left out counts it too, and leaving both out counts none.
    r.w.ok(&["draft", &id, "include", "carried-1"]);
    let (listed_review, item) = listed(&r, &run);
    assert_eq!(listed_review["carried_drafts"], 2);
    let detail = item["detail"].as_str().unwrap();
    assert!(
        detail.ends_with("0 new findings · 2 drafts still apply"),
        "{detail}"
    );
    r.w.ok(&["draft", &id, "leave-out", "carried-1"]);
    r.w.ok(&["draft", &id, "leave-out", "carried-2"]);
    let (listed_review, item) = listed(&r, &run);
    assert_eq!(listed_review["carried_drafts"], 0);
    let detail = item["detail"].as_str().unwrap();
    assert!(detail.ends_with("· no findings"), "{detail}");
}

#[test]
fn a_draft_the_review_calls_fixed_starts_left_out_with_why() {
    let (r, _, second) = pr_with_drafts(two_on_top);
    let entries = json!({"carried": [
        {"from": "1", "status": "fixed", "path": "a.txt", "side": "RIGHT", "line": 18, "reason": "Fixed in a1b2c3d: 15b is explained"},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 17}]});
    let run = review(&r, &second, entries, "");
    let shown = show(&r, &run);
    let question = carried(&shown, "1");
    assert_eq!(question["line"], 18);
    assert_eq!(question["text"], EDITED);
    assert_eq!(question["carried"]["status"], "fixed");
    assert_eq!(
        question["carried"]["reason"],
        "Fixed in a1b2c3d: 15b is explained"
    );
    // Whooper left it out, so the drafts don't name it, as they don't name a candidate the review left out.
    assert_eq!(shown["drafts"]["findings"].get("carried-1"), None);
    // With the question left out, only the user's own comment is included, which argues for nothing.
    assert_eq!(shown["safe_to_approve"], true);
    assert_eq!(shown["drafts"]["event"], "APPROVE");
}

#[test]
fn without_an_entry_it_keeps_a_draft_moves_by_line_or_starts_left_out_when_its_line_is_gone() {
    // The author rewrites line 15, where the user's comment was, and adds two lines on top.
    let (r, earlier, second) =
        pr_with_drafts(|a| two_on_top(&a.replace("line fifteen\n", "line fifteen!\n")));
    let head = read_json(&earlier.join("run.json"))["head_sha"]
        .as_str()
        .unwrap()
        .to_string();
    // The entry for 1 tries to change the text, which the schema has no room for, so Whooper drops it;
    // the one for you-1 names a line outside the diff. While the run works, the user edits the
    // question again in the earlier review, which the carry picks up.
    let entries = json!({"carried": [
        {"from": "1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 18, "text": "Better words."},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 9},
        {"from": "you-9", "status": "fixed", "path": "a.txt", "side": "RIGHT", "reason": "Fixed in a1b2c3d: gone"}]});
    let edit = format!(
        "perl -pi -e 's/Why 15b, Sam\\?/Why 15b, Sam, again?/' '{}'",
        earlier.join("drafts.json").display()
    );
    let run = review(&r, &second, entries, &edit);
    let shown = show(&r, &run);
    let question = carried(&shown, "1");
    assert_eq!(question["line"], 18);
    assert_eq!(question["text"], "**question:** Why 15b, Sam, again?");
    assert_eq!(
        (
            &question["carried"]["status"],
            &question["carried"]["how"],
            &question["carried"]["note"]
        ),
        (
            &json!("unchecked"),
            &json!("line"),
            &json!("Whooper carried this by line; the review didn't check it")
        )
    );
    assert_eq!(
        shown["drafts"]["findings"]["carried-1"],
        json!({"included": true})
    );
    let comment = carried(&shown, "you-1");
    assert_eq!(comment["line"], Value::Null);
    assert_eq!(comment["text"], ADDED);
    assert_eq!(comment["carried"]["status"], "line_gone");
    assert_eq!(
        comment["carried"]["reason"],
        format!(
            "line gone — check placement: it was on a.txt:15 at {}",
            &head[..12]
        )
    );
    assert_eq!(shown["drafts"]["findings"].get("carried-2"), None);
    // Each entry Whooper dropped is listed with the left-out candidates it skipped.
    let problems: Vec<(&str, &str)> = shown["dropped_problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["at"].as_str().unwrap(), p["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(
        problems[0].0 == "carried[0]" && problems[0].1.contains("text"),
        "{problems:?}"
    );
    assert_eq!(
        problems[1],
        (
            "carried[1]",
            "its line a.txt:9 (RIGHT) is not inside a hunk of the diff"
        )
    );
    assert_eq!(
        problems[2],
        (
            "carried[2]",
            "it names you-9, which is no draft the prompt listed"
        )
    );
    // Including a draft whose line is gone can't post: submit refuses it as outside the diff.
    let run_id = run.file_name().unwrap().to_string_lossy().to_string();
    r.w.ok(&["draft", &run_id, "include", "carried-2"]);
    fs::write(r.w.fakes.join("head"), &second).unwrap();
    let out = r.w.run(&["submit", &run_id, "--print"]);
    assert_eq!(
        out.status.code(),
        Some(14),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn drafts_come_from_the_newest_review_and_none_past_a_submitted_one() {
    // A newer review the user never touched is the one carried from: it carried the earlier drafts in
    // itself, and its own finding comes along, as it started.
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    let untouched = r.review(
        "20310727T020246Z-12",
        &r.item(12, &second, "main"),
        "main",
        "a.txt",
        18,
    );
    let run = review(&r, &second, json!({}), "");
    let saved = read_json(&run.join("carried.json"));
    assert_eq!(saved["run_id"], "20310727T020246Z-12");
    let comments = saved["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 1, "{saved}");
    assert_eq!(
        (&comments[0]["text"], &comments[0]["carried"]["status"]),
        (&json!("**question:** Why 15?"), &json!("unchecked"))
    );
    assert!(
        fs::read_to_string(run.join("prompt.md"))
            .unwrap()
            .contains("#### 1: `a.txt` line 18")
    );

    // Once the user submitted a review, older drafts stay where they are.
    fs::remove_dir_all(&run).unwrap();
    fs::write(untouched.join("submit.json"), r#"{"status": "posted"}"#).unwrap();
    let run = review(&r, &second, json!({}), "");
    assert!(!run.join("carried.json").exists());
    assert!(
        !fs::read_to_string(run.join("prompt.md"))
            .unwrap()
            .contains("from the previous review")
    );
    let shown = show(&r, &run);
    assert_eq!(shown["drafts"].get("comments"), None);

    // A submitted review's own drafts don't carry either.
    fs::remove_dir_all(&untouched).unwrap();
    fs::write(earlier.join("submit.json"), r#"{"status": "posted"}"#).unwrap();
    let run = review(&r, &second, json!({}), "");
    assert!(!run.join("carried.json").exists());
}

#[test]
fn every_finding_of_the_earlier_review_is_judged_again_and_one_that_doesnt_hold_starts_left_out() {
    // The user never opened the earlier review, so its question on line 16 is as Whooper drafted it.
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    fs::remove_file(earlier.join("drafts.json")).unwrap();
    let entries = json!({"carried": [
        {"from": "1", "status": "doesnt_hold", "path": "a.txt", "side": "RIGHT", "line": 18,
         "reason": "the PR's description says why 15b is there"}]});
    let run = review(&r, &second, entries, "");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(prompt.contains("#### 1: `a.txt` line 16 at"), "{prompt}");
    let shown = show(&r, &run);
    let question = carried(&shown, "1");
    assert_eq!(
        (
            &question["line"],
            &question["text"],
            &question["carried"]["status"]
        ),
        (
            &json!(18),
            &json!("**question:** Why 15?"),
            &json!("doesnt_hold")
        )
    );
    assert_eq!(
        question["carried"]["reason"],
        "Doesn't hold: the PR's description says why 15b is there"
    );
    assert_eq!(shown["drafts"]["findings"].get("carried-1"), None);

    // doesnt_hold, as fixed, needs a reason: without one, the finding moves by line, not checked, and
    // starts included as the earlier review started it.
    fs::remove_dir_all(&run).unwrap();
    let entries = json!({"carried": [
        {"from": "1", "status": "doesnt_hold", "path": "a.txt", "side": "RIGHT", "line": 18, "reason": " "}]});
    let run = review(&r, &second, entries, "");
    let shown = show(&r, &run);
    let question = carried(&shown, "1");
    assert_eq!(
        (&question["line"], &question["carried"]["status"]),
        (&json!(18), &json!("unchecked"))
    );
    assert_eq!(
        shown["drafts"]["findings"]["carried-1"],
        json!({"included": true})
    );
    assert_eq!(
        shown["dropped_problems"][0]["reason"],
        "it says doesnt_hold without a reason"
    );
}

#[test]
fn a_point_the_user_already_makes_stays_the_users_and_the_reviews_own_goes_left_out() {
    let (r, _, second) = pr_with_drafts(two_on_top);
    let extra = json!({
        "dropped": [{"id": "d1", "path": "a.txt", "side": "RIGHT", "line": 18, "title": "Why 15b",
                     "body": "**question:** Why is 15b here?", "reason": "the user already says this"}],
        "carried": [{"from": "1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 18}]});
    let run = review(&r, &second, extra, "");
    let shown = show(&r, &run);
    assert_eq!(
        shown["findings"]["dropped"][0]["reason"],
        "the user already says this"
    );
    assert_eq!(shown["drafts"]["findings"].get("d1"), None);
    assert_eq!(
        shown["drafts"]["findings"]["carried-1"],
        json!({"included": true})
    );
}

#[test]
fn a_carried_comment_the_user_changes_carries_again_and_one_whooper_left_out_does_not() {
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    let entries = json!({"carried": [
        {"from": "1", "status": "fixed", "path": "a.txt", "side": "RIGHT", "reason": "Fixed in a1b2c3d: gone"},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 17}]});
    let middle = review(&r, &second, entries, "");
    let middle_id = middle.file_name().unwrap().to_string_lossy().to_string();
    // The user edits the carried comment in the middle review, and the earlier review goes.
    r.w.ok(&["draft", &middle_id, "text", "carried-2", "Rename it now."]);
    fs::remove_dir_all(&earlier).unwrap();
    let run = review(&r, &second, json!({}), "");
    let saved = read_json(&run.join("carried.json"));
    assert_eq!(saved["run_id"], middle_id);
    let comments = saved["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 1, "{saved}");
    assert_eq!(comments[0]["text"], "Rename it now.");
    assert_eq!(comments[0]["carried"]["id"], "carried-2");
    assert_eq!(comments[0]["origin"], "user");
}

/// The first 12 characters of sha, as the prompt shows a head.
fn short(sha: &str) -> &str {
    &sha[..12]
}

/// Each comment of run's carried.json, by the earlier draft it came from, with the head it says the
/// draft was first written at.
fn written_at(run: &Path) -> Vec<(Value, Value)> {
    read_json(&run.join("carried.json"))["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["carried"]["id"].clone(),
                c["carried"]["written_at"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_draft_carried_through_two_reviews_keeps_the_head_it_was_written_at() {
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    let first = read_json(&earlier.join("run.json"))["head_sha"]
        .as_str()
        .unwrap()
        .to_string();
    let entries = json!({"carried": [
        {"from": "1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 18},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 17}]});
    let middle = review(&r, &second, entries, "");
    // A finding and a comment of the earlier review were written at its head.
    assert_eq!(
        written_at(&middle),
        [(json!("1"), json!(first)), (json!("you-1"), json!(first))]
    );

    // The author pushes a change to another file; the next review carries the middle review's drafts,
    // which name the first head, not the middle review's. The earlier review goes, as its run ID sorts
    // after the middle one's.
    fs::remove_dir_all(&earlier).unwrap();
    let third = r.commit("pr-12", &[("b.txt", "more\n")], "another file");
    let run = review(&r, &third, json!({}), "");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        format!(
            "#### carried-1: `a.txt` line 18 at `{}`, included\n\nAn earlier review drafted it at `{}`, and the previous review carried it.\n\n> {EDITED}",
            short(&second),
            short(&first)
        ),
        format!(
            "Sam wrote it at `{}`, and the previous review carried it.\n\n> {ADDED}",
            short(&first)
        ),
        format!(
            "Each draft was written at `{}`, unless it names an older head",
            short(&second)
        ),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
    assert_eq!(
        written_at(&run),
        [
            (json!("carried-1"), json!(first)),
            (json!("carried-2"), json!(first))
        ]
    );

    // A draft carried before carried.json saved the head it was written at falls back to the previous
    // review's head, as every carried draft did then, and keeps that head from then on.
    fs::remove_dir_all(&run).unwrap();
    for file in ["carried.json", "drafts.json"] {
        let path = middle.join(file);
        if let Ok(text) = fs::read_to_string(&path) {
            let mut saved: Value = serde_json::from_str(&text).unwrap();
            for c in saved["comments"].as_array_mut().into_iter().flatten() {
                c["carried"].as_object_mut().unwrap().remove("written_at");
            }
            fs::write(&path, saved.to_string()).unwrap();
        }
    }
    let run = review(&r, &third, json!({}), "");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    let line = format!(
        "#### carried-1: `a.txt` line 18 at `{}`, included\n\nThe previous review drafted it.\n\n> {EDITED}",
        short(&second)
    );
    assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    assert!(
        !prompt.contains("the previous review carried it"),
        "{prompt}"
    );
    assert_eq!(
        written_at(&run),
        [
            (json!("carried-1"), json!(second)),
            (json!("carried-2"), json!(second))
        ]
    );
}

#[test]
fn a_carried_draft_the_user_rewrites_was_written_at_the_head_it_was_rewritten_at() {
    let (r, earlier, second) = pr_with_drafts(two_on_top);
    let first = read_json(&earlier.join("run.json"))["head_sha"]
        .as_str()
        .unwrap()
        .to_string();
    let entries = json!({"carried": [
        {"from": "1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 18},
        {"from": "you-1", "status": "still_applies", "path": "a.txt", "side": "RIGHT", "line": 17}]});
    let middle = review(&r, &second, entries, "");
    let middle_id = middle.file_name().unwrap().to_string_lossy().to_string();
    r.w.ok(&["draft", &middle_id, "text", "carried-2", "Rename it now."]);
    fs::remove_dir_all(&earlier).unwrap();
    let third = r.commit("pr-12", &[("b.txt", "more\n")], "another file");
    let run = review(&r, &third, json!({}), "");
    // Sam's rewrite is from the middle review's head; the draft left as it was keeps the first head.
    assert_eq!(
        written_at(&run),
        [
            (json!("carried-1"), json!(first)),
            (json!("carried-2"), json!(second))
        ]
    );
}
