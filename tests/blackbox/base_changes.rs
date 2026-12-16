//! Black-box tests of a queued review whose PR's base changed on GitHub after it was queued, as when
//! its parent PR merged and GitHub deleted the parent's branch: the round's look just before the
//! review starts points the review at the base GitHub has now, the review fetches that base by commit,
//! and a review whose fetch still fails looks once more before it fails.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use crate::parallel::{fake_prs, lines};
use serde_json::{Value, json};

/// A stack in fake_prs's origin, beside its main and pr-12: branch parent, #11's head, from main with
/// p.txt, and branch child, #12's head, from parent with c.txt. Returns the two heads.
struct Stack {
    parent: String,
    child: String,
}

fn stack(w: &Whooper) -> Stack {
    fake_prs(w, &[12], 1, "");
    let origin = w.root().join("origin");
    let commit = |branch: &str, from: &str, file: &str| {
        w.git(&origin, &["checkout", "--quiet", "-b", branch, from]);
        fs::write(origin.join(file), format!("{branch}\n")).unwrap();
        w.git(&origin, &["add", "."]);
        w.git(&origin, &["commit", "--quiet", "-m", branch]);
        w.git(&origin, &["rev-parse", "HEAD"])
    };
    let parent = commit("parent", "main", "p.txt");
    let child = commit("child", "parent", "c.txt");
    w.git(&origin, &["checkout", "--quiet", "main"]);
    // What gh says is the PR's head when the review ends.
    fs::write(w.fakes.join("head"), format!("{child}\n")).unwrap();
    Stack { parent, child }
}

/// Squash-merges branch into into in origin, as GitHub merges example-org/widgets's PRs, and deletes branch,
/// as GitHub deletes a merged PR's branch. Returns into's new commit.
fn squash_merge(w: &Whooper, branch: &str, into: &str) -> String {
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", into]);
    w.git(&origin, &["merge", "--quiet", "--squash", branch]);
    w.git(
        &origin,
        &["commit", "--quiet", "-m", &format!("{branch} (#11)")],
    );
    let merged = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    w.git(&origin, &["branch", "--quiet", "-D", branch]);
    merged
}

/// Has gh answer the round's look at the PRs, the GraphQL read of their state and base, with
/// look.json beside the fakes, or fail it with HTTP 502 while look-fails exists, then run after-look
/// with sh when it exists. Each look adds a line to looks. Any other call goes to the gh before.
fn fake_look(w: &Whooper) -> PathBuf {
    fs::rename(w.fakes.join("gh"), w.fakes.join("gh-before")).unwrap();
    w.fake(
        "gh",
        r#"dir="${0%/*}"
case "$*" in
  "api graphql -f query="*baseRefOid*)
    echo look >> "$dir/looks"
    if [ -f "$dir/look-fails" ]; then echo 'gh: HTTP 502' >&2; exit 1; fi
    cat "$dir/look.json"
    if [ -f "$dir/after-look" ]; then sh "$dir/after-look"; fi ;;
  *) exec "$dir/gh-before" "$@" ;;
esac"#,
    );
    w.fakes.join("looks")
}

/// What the look says of #12: open at head, based on base at base_oid, the head branch of the open PR
/// parent, with merged the newest PR merged from the branch the review was queued against.
fn answer(
    w: &Whooper,
    head: &str,
    base: &str,
    base_oid: &str,
    parent: Option<i64>,
    merged: Option<(i64, &str, &str)>,
) {
    let merged: Vec<Value> = merged
        .map(|(n, head, into)| json!({"number": n, "headRefOid": head, "baseRefName": into}))
        .into_iter()
        .collect();
    let parent: Vec<Value> = parent.map(|n| json!({"number": n})).into_iter().collect();
    let look = json!({"data": {"p0": {
        "defaultBranchRef": {"name": "main"},
        "pullRequest": {"state": "OPEN", "headRefOid": head, "baseRefName": base, "headRefName": "child",
            "isCrossRepository": false, "commits": {"nodes": []}, "baseRefOid": base_oid,
            "baseRef": {"associatedPullRequests": {"nodes": parent}}},
        "merged": {"nodes": merged}}}});
    fs::write(w.fakes.join("look.json"), look.to_string()).unwrap();
}

/// Puts #12's review at head, against base_ref, on the recheck list, as a sync's re-review leaves it.
fn queue(w: &Whooper, head: &str, base_ref: &str) -> Value {
    let mut item = work_item("sample-org/plain-repo", 12, head);
    item["base_ref"] = json!(base_ref);
    let listed = w.state.join("rechecks/sample-org-plain-repo-12.json");
    fs::create_dir_all(listed.parent().unwrap()).unwrap();
    fs::write(&listed, item.to_string()).unwrap();
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    ));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        &record,
        json!({"status": "retry", "failures": 0, "started_at": "2031-07-27T01:00:00Z"}).to_string(),
    )
    .unwrap();
    item
}

/// Runs a round of the queued reviews and returns its output and the run folder of its one review.
fn round(w: &Whooper) -> (String, PathBuf) {
    let out = w.run(&["round", "--user"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .map(|d| d.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default();
    assert_eq!(runs.len(), 1, "{text}");
    (text, runs[0].clone())
}

/// The files diff.patch changes.
fn changed(run: &std::path::Path) -> Vec<String> {
    let patch = fs::read_to_string(run.join("diff.patch")).unwrap();
    patch
        .lines()
        .filter_map(|l| l.strip_prefix("+++ b/"))
        .map(String::from)
        .collect()
}

#[test]
fn a_review_whose_parent_merged_and_lost_its_branch_diffs_against_the_trunk_with_only_its_own_changes()
 {
    let w = Whooper::new();
    let s = stack(&w);
    let looks = fake_look(&w);
    let main = squash_merge(&w, "parent", "main");
    queue(&w, &s.child, "parent");
    answer(
        &w,
        &s.child,
        "main",
        &main,
        None,
        Some((11, &s.parent, "main")),
    );
    let (text, run) = round(&w);
    assert!(
        text.contains(
            "--- sample-org/plain-repo#12 Base changed since queued: #11 merged, now based on main"
        ),
        "{text}"
    );
    assert!(run.join("findings.json").exists(), "{text}");
    assert!(!run.join("failure.json").exists(), "{text}");
    assert_eq!(lines(&looks), ["look"]);
    // Only the child's own file: the squash merge put p.txt in main under another commit.
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_ref"], &ran["base_sha"], &ran["merge_base"]),
        (&json!("main"), &json!(s.parent), &json!(s.parent))
    );
    assert_eq!(
        ran["base_change"]["note"],
        json!("Base changed since queued: #11 merged, now based on main")
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains("its parent sample-org/plain-repo#11 merged into main"),
        "{prompt}"
    );
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
    assert_eq!(
        shown["run"]["base_change"]["note"],
        json!("Base changed since queued: #11 merged, now based on main")
    );
}

#[test]
fn a_review_whose_base_moved_to_another_pr_diffs_against_that_prs_head() {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    // #12 moved from parent onto zero, #10's head branch, which holds main and z.txt; parent is gone.
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "-b", "zero", "main"]);
    fs::write(origin.join("z.txt"), "zero\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "zero"]);
    let zero = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    w.git(&origin, &["branch", "--quiet", "-D", "parent"]);
    queue(&w, &s.child, "parent");
    answer(&w, &s.child, "zero", &zero, Some(10), None);
    let (text, run) = round(&w);
    assert!(
        text.contains("--- sample-org/plain-repo#12 Base changed since queued: was parent, now based on #10 (zero)"),
        "{text}"
    );
    // GitHub's diff against zero: #11's p.txt is now #12's too, and zero's z.txt is not.
    assert_eq!(changed(&run), ["c.txt", "p.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (
            &ran["base_ref"],
            &ran["base_sha"],
            &ran["base_change"]["parent"]
        ),
        (
            &json!("zero"),
            &json!(zero),
            &json!("sample-org/plain-repo#10")
        )
    );
}

#[test]
fn a_review_fetches_its_base_by_commit_so_a_branch_deleted_after_the_look_does_not_break_it() {
    let w = Whooper::new();
    let s = stack(&w);
    let looks = fake_look(&w);
    queue(&w, &s.child, "parent");
    answer(&w, &s.child, "parent", &s.parent, Some(11), None);
    let origin = w.root().join("origin");
    fs::write(
        w.fakes.join("after-look"),
        format!("git -C '{}' branch --quiet -D parent\n", origin.display()),
    )
    .unwrap();
    let (text, run) = round(&w);
    assert!(!text.contains("Base changed"), "{text}");
    assert_eq!(lines(&looks), ["look"]);
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_ref"], &ran["base_sha"], &ran["base_change"]),
        (&json!("parent"), &json!(s.parent), &Value::Null)
    );
}

#[test]
fn a_review_whose_fetch_of_a_deleted_base_fails_looks_again_and_fetches_the_base_github_has_now() {
    let w = Whooper::new();
    let s = stack(&w);
    let looks = fake_look(&w);
    let main = squash_merge(&w, "parent", "main");
    let item = queue(&w, &s.child, "parent");
    answer(
        &w,
        &s.child,
        "main",
        &main,
        None,
        Some((11, &s.parent, "main")),
    );
    // whooper review alone, as the round runs it after a look that did not see the merge yet.
    let path = w.root().join("item.json");
    fs::write(&path, item.to_string()).unwrap();
    let out = w.run(&["review", path.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("whooper-review: Base changed since queued: #11 merged, now based on main"),
        "{err}"
    );
    assert_eq!(lines(&looks), ["look"]);
    let run: PathBuf = String::from_utf8_lossy(&out.stdout).trim().into();
    assert_eq!(changed(&run), ["c.txt"]);
    assert!(!run.join("failure.json").exists());
}

#[test]
fn a_round_whose_look_fails_fetches_the_base_branch_as_before() {
    let w = Whooper::new();
    let s = stack(&w);
    let looks = fake_look(&w);
    squash_merge(&w, "parent", "main");
    fs::write(w.fakes.join("look-fails"), "").unwrap();
    queue(&w, &s.child, "parent");
    let out = w.run(&["round", "--user"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("could not check on GitHub that sample-org/plain-repo#12 is still open, so its review starts as before: gh: HTTP 502"),
        "{text}"
    );
    // The round's look and the review's own look after its fetch of parent failed.
    assert_eq!(lines(&looks), ["look", "look"], "{text}");
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{text}");
    let failure = read_json(&runs[0].join("failure.json"));
    assert_eq!(failure["id"], json!("base_branch_gone"), "{text}");
}

/// Has the look say #12's parent, #11, has head now, beside what answer wrote.
fn parent_head(w: &Whooper, head: &str) {
    let path = w.fakes.join("look.json");
    let mut look = read_json(&path);
    look["data"]["p0"]["pullRequest"]["baseRef"]["associatedPullRequests"]["nodes"] =
        json!([{"number": 11, "headRefOid": head}]);
    fs::write(&path, look.to_string()).unwrap();
}

/// Puts #12's review at head on the recheck list against parent, with base_sha, the parent's head
/// when whooper request queued it.
fn queue_pinned(w: &Whooper, head: &str, base_sha: &str) {
    let mut item = queue(w, head, "parent");
    item["base_sha"] = json!(base_sha);
    fs::write(
        w.state.join("rechecks/sample-org-plain-repo-12.json"),
        item.to_string(),
    )
    .unwrap();
}

/// After stack: #11 gets a commit with p2.txt, and #12 is rebased onto it. Returns the two new heads.
fn parent_moves(w: &Whooper) -> Stack {
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "parent"]);
    fs::write(origin.join("p2.txt"), "parent again\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "parent again"]);
    let parent = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "child"]);
    w.git(&origin, &["rebase", "--quiet", "parent"]);
    let child = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    fs::write(w.fakes.join("head"), format!("{child}\n")).unwrap();
    Stack { parent, child }
}

#[test]
fn a_review_whose_parent_got_commits_since_queued_diffs_from_the_parents_head_now() {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    let moved = parent_moves(&w);
    queue_pinned(&w, &moved.child, &s.parent);
    // GitHub's baseRefOid can lag the base branch; the parent PR's own head is current.
    answer(&w, &moved.child, "parent", &s.parent, Some(11), None);
    parent_head(&w, &moved.parent);
    let (text, run) = round(&w);
    let note = format!(
        "Parent #11 moved since queued: now at {}",
        &moved.parent[..7]
    );
    assert!(
        text.contains(&format!("--- sample-org/plain-repo#12 {note}")),
        "{text}"
    );
    // Only the child's own file, not the parent's new p2.txt.
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_ref"], &ran["base_sha"], &ran["merge_base"]),
        (&json!("parent"), &json!(moved.parent), &json!(moved.parent))
    );
    assert_eq!(ran["base_change"]["note"], json!(note));
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(
            "Its parent sample-org/plain-repo#11 got new commits after Whooper queued it"
        ),
        "{prompt}"
    );
}

#[test]
fn a_review_whose_parent_was_amended_before_it_was_restacked_keeps_its_pinned_parent_head() {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    // #11 is amended, a new commit on main in place of its old head; #12 still sits on the old one.
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "-B", "parent", "main"]);
    fs::write(origin.join("p.txt"), "parent amended\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "parent amended"]);
    let amended = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    queue_pinned(&w, &s.child, &s.parent);
    answer(&w, &s.child, "parent", &amended, Some(11), None);
    parent_head(&w, &amended);
    let (_text, run) = round(&w);
    // The amended head isn't in #12's history, so diffing from it would add #11's p.txt.
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["merge_base"], json!(s.parent));
    // The prompt names the commit the diff starts at, not the amended head.
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(prompt.contains(&s.parent), "{prompt}");
    assert!(!prompt.contains(&amended), "{prompt}");
}

#[test]
fn a_review_without_a_pinned_parent_head_diffs_from_the_parents_head_over_githubs_stale_base_commit()
 {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    let moved = parent_moves(&w);
    queue(&w, &moved.child, "parent");
    answer(&w, &moved.child, "parent", &s.parent, Some(11), None);
    parent_head(&w, &moved.parent);
    let (text, run) = round(&w);
    assert!(!text.contains("moved since queued"), "{text}");
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_sha"], &ran["base_change"]),
        (&json!(moved.parent), &Value::Null)
    );
}

#[test]
fn a_review_whose_parent_did_not_move_keeps_its_pinned_parent_head() {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    queue_pinned(&w, &s.child, &s.parent);
    answer(&w, &s.child, "parent", &s.parent, Some(11), None);
    parent_head(&w, &s.parent);
    let (text, run) = round(&w);
    assert!(!text.contains("moved since queued"), "{text}");
    assert_eq!(changed(&run), ["c.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_sha"], &ran["base_change"]),
        (&json!(s.parent), &Value::Null)
    );
}

#[test]
fn a_round_whose_look_fails_keeps_the_pinned_parent_head_as_before() {
    let w = Whooper::new();
    let s = stack(&w);
    let looks = fake_look(&w);
    let moved = parent_moves(&w);
    fs::write(w.fakes.join("look-fails"), "").unwrap();
    queue_pinned(&w, &moved.child, &s.parent);
    let (text, run) = round(&w);
    assert!(
        text.contains("could not check on GitHub that sample-org/plain-repo#12 is still open"),
        "{text}"
    );
    assert_eq!(lines(&looks), ["look"], "{text}");
    // As before the parent's head was read again: the diff from the queued parent head holds p2.txt.
    assert_eq!(changed(&run), ["c.txt", "p2.txt"]);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        (&ran["base_sha"], &ran["base_change"]),
        (&json!(s.parent), &Value::Null)
    );
}

#[test]
fn a_queued_review_whose_pr_got_commits_before_it_started_reviews_the_head_github_has_now() {
    let w = Whooper::new();
    let s = stack(&w);
    fake_look(&w);
    // #12 gets a commit with c2.txt after its review was queued at s.child.
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "child"]);
    fs::write(origin.join("c2.txt"), "child again\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "child again"]);
    let newer = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    fs::write(w.fakes.join("head"), format!("{newer}\n")).unwrap();
    queue_pinned(&w, &s.child, &s.parent);
    // As whooper request queues a review to run once.
    let listed = w.state.join("rechecks/sample-org-plain-repo-12.json");
    let mut item = read_json(&listed);
    item["source"] = json!("request");
    item["rereview"] = json!(false);
    fs::write(&listed, item.to_string()).unwrap();
    // And asked to start now, as whooper request asks.
    let mark = w.state.join("start-now/sample-org-plain-repo-12.json");
    fs::create_dir_all(mark.parent().unwrap()).unwrap();
    fs::write(
        &mark,
        json!({"head_sha": s.child, "kind": "first_review", "at": "2031-07-27T02:00:00Z"})
            .to_string(),
    )
    .unwrap();
    answer(&w, &newer, "parent", &s.parent, Some(11), None);
    parent_head(&w, &s.parent);
    let (text, run) = round(&w);
    assert!(
        text.contains(&format!(
            "--- sample-org/plain-repo#12 has new commits since it was queued: reviewing {}",
            &newer[..7]
        )),
        "{text}"
    );
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["head_sha"], json!(newer));
    assert_eq!(ran["merge_base"], json!(s.parent));
    let mut files = changed(&run);
    files.sort();
    assert_eq!(files, ["c.txt", "c2.txt"]);
    // The recheck list's item moved with it, so the next round's select finds that head done and
    // takes the item off the list instead of reviewing the head it was queued at again.
    assert_eq!(read_json(&listed)["head_sha"], json!(newer));
    assert_eq!(read_json(&mark)["head_sha"], json!(newer));
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{newer}.first_review.json"
    ));
    assert_eq!(read_json(&record)["status"], json!("done"));
}
