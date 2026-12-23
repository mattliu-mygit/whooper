//! Black-box tests of no-op rebases: when a PR's head moves and its own change at the new head is the
//! change its newest review read, select and sync start no review and carry the review forward to the
//! new head, and submit posts it there. The PRs live in a local origin of sample-org/plain-repo, with
//! the cache's clone of it; gh is a fake that reports the PR's head from the file head, answers a sync's
//! GraphQL read with graphql.json and its read of review threads with threads.json, saves each review it
//! is asked to post as posted.json, adds each reply it is asked to post in a thread to replies, and
//! each thread it is asked to resolve to resolved, failing with resolve.err's words when that exists.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

pub(crate) const REPO: &str = "sample-org/plain-repo";
pub(crate) const RUN_ID: &str = "20310727T010246Z-12";

/// 20 lines, "line 1" to "line 20".
pub(crate) fn lines() -> String {
    (1..=20).map(|n| format!("line {n}\n")).collect()
}

pub(crate) struct Rebases {
    pub(crate) w: Whooper,
    pub(crate) origin: PathBuf,
}

impl Rebases {
    /// An origin whose main holds a.txt, and the cache's clone of it.
    pub(crate) fn new() -> Rebases {
        let w = Whooper::new();
        let origin = w.root().join("origin");
        fs::create_dir_all(&origin).unwrap();
        let r = Rebases { w, origin };
        r.git(&["init", "--quiet", "--initial-branch=main"]);
        fs::write(r.origin.join("a.txt"), lines()).unwrap();
        r.git(&["add", "--all"]);
        r.git(&["commit", "--quiet", "-m", "base"]);
        let clone = r.w.root().join("cache/whooper/repos/sample-org-plain-repo");
        fs::create_dir_all(clone.parent().unwrap()).unwrap();
        r.w.git(
            &r.w.root(),
            &[
                "clone",
                "--quiet",
                "--no-checkout",
                r.origin.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        r.w.fake(
            "gh",
            r#"fakes="${0%/*}"
case "$*" in
  "api repos/sample-org/plain-repo/pulls/"*" --jq .head.sha") cat "$fakes/head" ;;
  "api --method POST repos/sample-org/plain-repo/pulls/12/reviews --input "*)
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    cp "$input" "$fakes/posted.json"
    echo '{"id": 1, "html_url": "https://github.com/sample-org/plain-repo/pull/12#pullrequestreview-1"}' ;;
  "api --method POST repos/sample-org/plain-repo/pulls/12/comments/"*"/replies --input "*)
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    endpoint="$4"
    printf '%s %s\n' "$endpoint" "$(tr -d '\n' < "$input")" >> "$fakes/replies"
    echo '{"id": 2, "html_url": "https://github.com/sample-org/plain-repo/pull/12#discussion_r2"}' ;;
  "api --method POST repos/sample-org/plain-repo/issues/12/comments --input "*)
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    printf '%s %s\n' "$4" "$(tr -d '\n' < "$input")" >> "$fakes/replies"
    echo '{"id": 3, "html_url": "https://github.com/sample-org/plain-repo/pull/12#issuecomment-3"}' ;;
  "api graphql "*resolveReviewThread*)
    printf '%s\n' "${@: -1}" >> "$fakes/resolved"
    if [ -f "$fakes/resolve.err" ]; then cat "$fakes/resolve.err" >&2; exit 1; fi
    echo '{"data": {"resolveReviewThread": {"thread": {"isResolved": true}}}}' ;;
  "api graphql "*reviewThreads*)
    if [ -f "$fakes/threads.json" ]; then cat "$fakes/threads.json"; else echo '{"data": {}}'; fi ;;
  "api graphql "*) cat "$fakes/graphql.json" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
        );
        r
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        self.w.git(&self.origin, args)
    }

    /// Commits files on branch, creating it from main when it is new, and returns the commit.
    pub(crate) fn commit(&self, branch: &str, files: &[(&str, &str)], message: &str) -> String {
        if self.git(&["branch", "--list", branch]).is_empty() {
            self.git(&["checkout", "--quiet", "-b", branch, "main"]);
        } else {
            self.git(&["checkout", "--quiet", branch]);
        }
        for (name, text) in files {
            fs::write(self.origin.join(name), text).unwrap();
        }
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "-m", message]);
        let sha = self.git(&["rev-parse", "HEAD"]);
        self.git(&["checkout", "--quiet", "main"]);
        sha
    }

    /// Rebases branch's commits after upstream onto onto, and returns its new head.
    pub(crate) fn rebase(&self, branch: &str, onto: &str, upstream: &str) -> String {
        self.git(&["rebase", "--quiet", "--onto", onto, upstream, branch]);
        let sha = self.git(&["rev-parse", "HEAD"]);
        self.git(&["checkout", "--quiet", "main"]);
        sha
    }

    /// The work item of PR pr at head, based on base_ref.
    pub(crate) fn item(&self, pr: i64, head: &str, base_ref: &str) -> Value {
        let mut item = work_item(REPO, pr, head);
        item["base_ref"] = json!(base_ref);
        item
    }

    /// A finished review run of item, against base, the merge base whooper-review would find, with
    /// diff.patch as whooper-review saves it and a question on line of a.txt's head.
    pub(crate) fn review(
        &self,
        run_id: &str,
        item: &Value,
        base: &str,
        path: &str,
        line: i64,
    ) -> PathBuf {
        let run = self.w.state.join("runs").join(run_id);
        fs::create_dir_all(&run).unwrap();
        let head = item["head_sha"].as_str().unwrap();
        let merge_base = self.git(&["merge-base", head, base]);
        let mut ran = item.clone();
        ran["run_id"] = json!(run_id);
        ran["agent"] = json!("claude");
        ran["merge_base"] = json!(merge_base);
        fs::write(run.join("run.json"), ran.to_string()).unwrap();
        let patch = self.git(&[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--abbrev=12",
            &merge_base,
            head,
        ]);
        fs::write(run.join("diff.patch"), patch + "\n").unwrap();
        let question = json!({"id": "1", "path": path, "line": line, "side": "RIGHT",
                              "title": "Why 15?", "draft": "**question:** Why 15?", "kind": "question"});
        fs::write(
            run.join("findings.json"),
            findings(vec![question], "look_first").to_string(),
        )
        .unwrap();
        run
    }

    pub(crate) fn poll(&self, items: &[Value]) {
        fs::create_dir_all(self.w.state.join("poll")).unwrap();
        fs::write(
            self.w.state.join("poll/20310727T020000Z.json"),
            json!({"items": items}).to_string(),
        )
        .unwrap();
    }

    /// What select starts, and its error output.
    pub(crate) fn select(&self) -> (Vec<Value>, String) {
        let out = self.w.run(&["select"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let items = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        (items, String::from_utf8_lossy(&out.stderr).into_owned())
    }

    pub(crate) fn record(&self, pr: i64, head: &str) -> Option<Value> {
        let path = self.w.state.join(format!(
            "prs/sample-org-plain-repo-{pr}/{head}.first_review.json"
        ));
        path.exists().then(|| read_json(&path))
    }

    /// The status format 2 item of run_id.
    pub(crate) fn item_of(&self, run_id: &str) -> Value {
        self.w.status()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == run_id)
            .cloned()
            .unwrap()
    }
}

/// PR 12 changes line 15 of a.txt and adds a line after it; then main gains 5 lines at the top of a.txt
/// and a new file, and the PR is rebased onto it: the same change, 5 lines lower. Returns the Rebases,
/// the review run at the first head, and the head after the rebase.
pub(crate) fn rebased_pr() -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    let top: String = (1..=5).map(|n| format!("top {n}\n")).collect();
    r.commit(
        "main",
        &[("a.txt", &format!("{top}{}", lines())), ("c.txt", "new\n")],
        "main moves",
    );
    let main = r.git(&["rev-parse", "main"]);
    let second = r.rebase("pr-12", &main, &format!("{first}~1"));
    assert_ne!(first, second);
    (r, run, second)
}

#[test]
fn a_rebase_that_changes_no_code_starts_no_review_and_carries_the_review_to_the_new_head() {
    let (r, run, head) = rebased_pr();
    r.poll(&[r.item(12, &head, "main")]);
    let (work, said) = r.select();
    assert_eq!(work, Vec::<Value>::new(), "{said}");
    assert!(
        said.contains(&format!(
            "rebased with no change to the PR's own lines; review {RUN_ID} still applies"
        )),
        "{said}"
    );
    let record = r.record(12, &head).unwrap();
    assert_eq!(
        (&record["status"], &record["carried_from"]),
        (&json!("done"), &json!(RUN_ID))
    );
    let rebased = read_json(&run.join("rebased.json"));
    assert_eq!(rebased["head_sha"], head);
    // The clone keeps none of the refs the comparison fetched into.
    let clone = r.w.root().join("cache/whooper/repos/sample-org-plain-repo");
    assert_eq!(r.w.git(&clone, &["for-each-ref", "refs/whooper"]), "");
    assert_eq!(rebased["by"], "select");
    // The findings and drafts stay as the review left them, counted in diff.patch.
    assert_eq!(
        read_json(&run.join("findings.json"))["findings"][0]["line"],
        16
    );

    // The row says the rebase changed no code, in place of new commits.
    let item = r.item_of(RUN_ID);
    let detail = item["detail"].as_str().unwrap();
    assert!(detail.ends_with(" · rebased, no code change"), "{detail}");
    assert!(!detail.contains("new commit"), "{detail}");
    let review = r.w.status()["reviews"][0].clone();
    assert_eq!(
        (&review["pr_head_sha"], &review["rebased"]["head_sha"]),
        (&json!(head), &json!(head))
    );

    // A comment the user adds after the carry, on the line the page shows, maps too.
    r.w.ok(&["draft", RUN_ID, "add", "a.txt", "RIGHT", "17", "And 15b?"]);
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(
        shown["rebased"]["lines"],
        json!({"1": {"path": "a.txt", "side": "RIGHT", "line": 21},
               "you-1": {"path": "a.txt", "side": "RIGHT", "line": 22}})
    );

    // Submit posts on the new head, at the lines there.
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    r.w.ok(&["draft", RUN_ID, "include", "1"]);
    let out = r.w.run(&["submit", RUN_ID]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let posted = read_json(&r.w.fakes.join("posted.json"));
    assert_eq!(posted["commit_id"], head);
    let placed: Vec<(Value, Value)> = posted["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["line"].clone(), c["side"].clone()))
        .collect();
    assert_eq!(
        placed,
        [(json!(21), json!("RIGHT")), (json!(22), json!("RIGHT"))]
    );

    // The next poll lists the PR at that head again: done there, so still no review.
    let (work, said) = r.select();
    assert!(work.is_empty());
    assert!(said.contains("done at this head"), "{said}");
}

/// select's work for a follow-up at the rebased head of rebased_pr's PR, whose newest review is a
/// follow-up, of one new reply counted against since_run.
fn follow_up_with_a_reply(since_run: &str) -> (Vec<Value>, String) {
    let (r, run, head) = rebased_pr();
    let mut ran = read_json(&run.join("run.json"));
    ran["kind"] = json!("follow_up");
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    let mut item = r.item(12, &head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "since_run": since_run, "new_replies": 1});
    r.poll(&[item]);
    r.select()
}

#[test]
fn a_follow_up_of_replies_the_newest_review_has_not_read_gets_a_review_after_a_rebase() {
    let (work, said) = follow_up_with_a_reply(RUN_ID);
    assert_eq!(work.len(), 1, "{said}");
}

#[test]
fn a_follow_up_of_replies_a_later_review_read_carries_that_review_after_a_rebase() {
    // The reply was counted against an earlier review; the newest review started after it and read it.
    let (work, said) = follow_up_with_a_reply("20310726T010246Z-12");
    assert_eq!(work, Vec::<Value>::new(), "{said}");
    assert!(said.contains("still applies"), "{said}");
}

#[test]
fn a_rebase_with_any_code_change_gets_a_review() {
    let (r, run, head) = rebased_pr();
    // The rebased PR also changes one more character.
    r.git(&["checkout", "--quiet", "pr-12"]);
    let text = fs::read_to_string(r.origin.join("a.txt")).unwrap();
    fs::write(r.origin.join("a.txt"), text.replace("line 15b", "line 15c")).unwrap();
    r.git(&["commit", "--quiet", "--all", "--amend", "--no-edit"]);
    let changed = r.git(&["rev-parse", "HEAD"]);
    r.git(&["checkout", "--quiet", "main"]);
    assert_ne!(changed, head);
    let item = r.item(12, &changed, "main");
    r.poll(std::slice::from_ref(&item));
    let (work, said) = r.select();
    assert_eq!(work, vec![item], "{said}");
    assert!(!run.join("rebased.json").exists());
    assert_eq!(r.record(12, &changed), None);
    let detail = r.item_of(RUN_ID)["detail"].as_str().unwrap().to_string();
    assert!(!detail.contains("rebased"), "{detail}");
}

/// PR 12 changes lines 3 and 15 of a.txt, two hunks, and its review asks about line `asked`; then main
/// changes line 13, beside the second hunk, and the PR is rebased onto it. Returns the Rebases, the
/// review run, and the head after the rebase.
fn rebased_beside(asked: i64) -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let changed = lines()
        .replace("line 3\n", "line three\n")
        .replace("line 15\n", "line fifteen\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", asked);
    r.commit(
        "main",
        &[("a.txt", &lines().replace("line 13\n", "line thirteen\n"))],
        "main edits beside the PR",
    );
    let main = r.git(&["rev-parse", "main"]);
    let second = r.rebase("pr-12", &main, &format!("{first}~1"));
    (r, run, second)
}

#[test]
fn a_rebase_that_only_changes_code_beside_hunks_no_comment_is_on_carries_the_review() {
    let (r, run, head) = rebased_beside(3);
    r.poll(&[r.item(12, &head, "main")]);
    let (work, said) = r.select();
    assert_eq!(work, Vec::<Value>::new(), "{said}");
    let rebased = read_json(&run.join("rebased.json"));
    assert_eq!(rebased["head_sha"], head);
    // The hunk whose surrounding lines the base changed, at the new head.
    assert_eq!(rebased["beside"], json!([{"path": "a.txt", "line": 12}]));
    let detail = r.item_of(RUN_ID)["detail"].as_str().unwrap().to_string();
    assert!(
        detail.ends_with(" · rebased, the base changed code beside 1 hunk"),
        "{detail}"
    );
}

#[test]
fn a_rebase_that_changes_code_beside_a_hunk_a_comment_is_on_gets_a_review() {
    let (r, run, head) = rebased_beside(15);
    let item = r.item(12, &head, "main");
    r.poll(std::slice::from_ref(&item));
    let (work, said) = r.select();
    assert_eq!(work, vec![item], "{said}");
    assert!(!run.join("rebased.json").exists());
}

#[test]
fn a_rebase_that_changes_code_beside_a_hunk_a_left_out_comment_is_on_gets_a_review() {
    let (r, run, head) = rebased_beside(15);
    // The question moves to the left-out list, which the user can still include.
    let mut findings = read_json(&run.join("findings.json"));
    findings["dropped"] = json!([{"id": "d1", "path": "a.txt", "line": 15, "side": "RIGHT",
                                  "body": "**question:** Why 15?", "reason": "unsure"}]);
    findings["findings"] = json!([]);
    fs::write(run.join("findings.json"), findings.to_string()).unwrap();
    let item = r.item(12, &head, "main");
    r.poll(std::slice::from_ref(&item));
    let (work, said) = r.select();
    assert_eq!(work, vec![item], "{said}");
    assert!(!run.join("rebased.json").exists());
}

#[test]
fn a_stacked_pr_rebased_onto_its_restacked_parent_carries_its_review() {
    let r = Rebases::new();
    // main <- PR 11 (branch p1, b.txt) <- PR 13 (branch p2 on p1, changes a.txt).
    let parent = r.commit("p1", &[("b.txt", "parent\n")], "the parent");
    r.git(&["checkout", "--quiet", "-b", "p2", "p1"]);
    r.git(&["checkout", "--quiet", "main"]);
    let child = r.commit(
        "p2",
        &[("a.txt", &lines().replace("line 3\n", "line three\n"))],
        "the child",
    );
    // Whooper request queued the child against its parent's head.
    let mut item = r.item(13, &child, "p1");
    item["base_sha"] = json!(parent);
    let run_id = "20310727T010246Z-13";
    let run = r.review(run_id, &item, &parent, "a.txt", 3);
    // main moves, the parent is rebased onto it, and the child onto the new parent.
    r.commit("main", &[("c.txt", "main moved\n")], "main moves");
    let new_parent = r.rebase("p1", "main", &format!("{parent}~1"));
    let new_child = r.rebase("p2", &new_parent, &parent);
    // The recheck list holds the child at its new head, as new commits list it: against p1, without
    // the old parent head.
    let listed = r.item(13, &new_child, "p1");
    fs::create_dir_all(r.w.state.join("rechecks")).unwrap();
    fs::write(
        r.w.state.join("rechecks/sample-org-plain-repo-13.json"),
        listed.to_string(),
    )
    .unwrap();
    r.poll(&[]);
    let (work, said) = r.select();
    assert!(work.is_empty(), "{said}");
    assert!(
        said.contains(&format!("review {run_id} still applies")),
        "{said}"
    );
    assert_eq!(read_json(&run.join("rebased.json"))["head_sha"], new_child);
    assert!(
        !r.w.state
            .join("rechecks/sample-org-plain-repo-13.json")
            .exists()
    );
}

#[test]
fn a_sync_that_finds_the_rebase_carries_the_review_and_a_later_sync_needs_no_git() {
    synced_rebase(false);
}

#[test]
fn a_sync_carries_the_review_of_a_rebased_head_the_user_asked_to_review() {
    synced_rebase(true);
}

/// A sync that finds rebased_pr's rebase, with the record at the new head saying retry when asked, as
/// a Rerun or request marks it.
fn synced_rebase(asked: bool) {
    let (r, run, head) = rebased_pr();
    if asked {
        let record = r.w.state.join(format!(
            "prs/sample-org-plain-repo-12/{head}.first_review.json"
        ));
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(
            &record,
            json!({"status": "retry", "failures": 0, "asked": true}).to_string(),
        )
        .unwrap();
    }
    let reply = json!({"data": {"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1},
        "p0": {"pullRequest": {"state": "OPEN", "headRefOid": head, "baseRefName": "main", "headRefName": "pr-12",
               "isCrossRepository": false, "commits": {"nodes": [{"commit": {"oid": head}}]}}}}});
    fs::write(r.w.fakes.join("graphql.json"), reply.to_string()).unwrap();
    let synced: Value = serde_json::from_str(&r.w.ok(&["sync"])).unwrap();
    let entry = &synced["prs"][0];
    assert_eq!(
        (&entry["outcome"], &entry["code_change"]),
        (&json!("rebased"), &json!(false))
    );
    assert_eq!(
        synced["message"],
        "1 rebased with no change to their own lines"
    );
    assert_eq!(read_json(&run.join("rebased.json"))["by"], "sync");
    assert_eq!(r.record(12, &head).unwrap()["status"], "done");
    // A later sync reads the carried head from rebased.json, without git.
    fs::remove_dir_all(r.w.root().join("cache/whooper/repos/sample-org-plain-repo")).unwrap();
    let again: Value = serde_json::from_str(&r.w.ok(&["sync"])).unwrap();
    assert_eq!(again["prs"][0]["outcome"], "rebased");
    assert!(
        r.item_of(RUN_ID)["detail"]
            .as_str()
            .unwrap()
            .contains("rebased, no code change")
    );
}
