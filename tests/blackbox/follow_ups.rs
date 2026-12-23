//! Black-box tests of follow-up reviews: after the user posts a review with comments and the author
//! pushes commits that change the PR's code, whooper sync puts a follow-up on the recheck list, and the
//! follow-up's review shows the agent the posted comments, their threads' replies, and what changed
//! since. The PRs live in a local origin (rebases::Rebases); gh is a fake that answers a sync's read with
//! graphql.json and a review's conversation read with conversation.json.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::common::*;
use crate::rebases::{REPO, RUN_ID, Rebases, lines};
use serde_json::{Value, json};

pub(crate) const LIST: &str = "rechecks/sample-org-plain-repo-12.json";

/// Marks run's review as one the user posted on head, as whooper submit leaves it: as a comment, or
/// with event APPROVE an approval. GitHub gave the review ID 7.
pub(crate) fn posted(run: &Path, head: &str, event: &str) {
    let submit = json!({"status": "posted", "request": {"commit_id": head, "event": event, "body": "",
        "comments": [{"path": "a.txt", "line": 16, "side": "RIGHT", "body": "AI comment (vetted)\n\n**question:** Why 15?"}]},
        "response": {"id": 7, "html_url": format!("https://github.com/{REPO}/pull/12#pullrequestreview-7")}});
    fs::write(run.join("submit.json"), submit.to_string()).unwrap();
}

/// Has a sync read PR 12 as state, at head, based on main.
pub(crate) fn on_github(r: &Rebases, state: &str, head: &str) {
    let reply = json!({"data": {"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1},
        "p0": {"pullRequest": {"state": state, "headRefOid": head, "baseRefName": "main", "headRefName": "pr-12",
               "isCrossRepository": false, "commits": {"nodes": [{"commit": {"oid": head}}]}}}}});
    fs::write(r.w.fakes.join("graphql.json"), reply.to_string()).unwrap();
}

pub(crate) fn sync(r: &Rebases) -> Value {
    serde_json::from_str(&r.w.ok(&["sync"])).unwrap()
}

/// item without its asked_at, which says the sync that queued it noticed its head just now.
pub(crate) fn asked_now(mut item: Value) -> Value {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let asked = item["asked_at"].as_i64().expect("asked_at");
    assert!((now - 600..=now).contains(&asked), "{item}");
    item.as_object_mut().unwrap().remove("asked_at");
    item
}

pub(crate) fn listed(r: &Rebases) -> Option<Value> {
    let path = r.w.state.join(LIST);
    path.exists().then(|| read_json(&path))
}

/// PR 12, which changes line 15 of a.txt, reviewed at its first head, which the review returns with
/// the run; the author then changes the code on the same base, to the head it returns too.
pub(crate) fn changed_pr() -> (Rebases, PathBuf, String, String) {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let first = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &first, "main"), "main", "a.txt", 16);
    let fixed = changed.replace("line 15b\n", "line 15b, explained\n");
    let second = r.commit("pr-12", &[("a.txt", &fixed)], "answer the review");
    (r, run, first, second)
}

#[test]
fn a_sync_queues_one_follow_up_for_each_new_head_once_the_code_changed_after_a_posted_comment() {
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    let entry = &synced["prs"][0];
    assert_eq!(
        (
            &entry["outcome"],
            &entry["code_change"],
            &entry["follow_up_queued"]
        ),
        (&json!("new_commits"), &json!(true), &json!(true))
    );
    assert_eq!(synced["message"], "1 with new commits, 1 follow-up queued");
    assert_eq!(
        asked_now(listed(&r).unwrap()),
        json!({"kind": "follow_up", "repo": REPO, "pr": 12, "head_sha": second, "base_ref": "main",
               "source": "follow_up", "slack": null,
               "reason": "The author pushed code changes after you posted your review's comments, so this run follows up on them.",
               "follow_up": {"run_id": RUN_ID, "head_sha": first, "since_head": first, "since_run": RUN_ID},
               "queued_by": "sync"})
    );

    // A later sync finds the same head listed and lists nothing again.
    let again = sync(&r);
    assert_eq!(again["prs"][0]["follow_up_queued"], Value::Null);
    assert_eq!(again["message"], "1 with new commits");

    // The next round reviews it, even with no poll item for the PR.
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");

    // Once a follow-up of that head ran, the head gets none again.
    let record = r.w.state.join(format!(
        "prs/sample-org-plain-repo-12/{second}.follow_up.json"
    ));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"status": "done", "failures": 0}"#).unwrap();
    fs::remove_file(r.w.state.join(LIST)).unwrap();
    sync(&r);
    assert_eq!(listed(&r), None);

    // A newer head with another change replaces a follow-up that still waits.
    fs::remove_file(&record).unwrap();
    sync(&r);
    let third = r.commit(
        "pr-12",
        &[("a.txt", &lines().replace("line 15\n", "line 15c\n"))],
        "again",
    );
    on_github(&r, "OPEN", &third);
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], true);
    assert_eq!(listed(&r).unwrap()["head_sha"], third);
    assert_eq!(listed(&r).unwrap()["follow_up"]["head_sha"], first);

    // Removing the review it follows up on, the user's step once they posted it, keeps the follow-up.
    remove(&run);
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");
}

#[test]
fn a_posted_comment_the_user_removed_gets_follow_ups_for_30_days() {
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    remove(&run);
    on_github(&r, "OPEN", &second);
    let submit = fs::File::options()
        .write(true)
        .open(run.join("submit.json"))
        .unwrap();
    let days_ago = |days: u64| SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);

    // Posted 31 days ago, the removed review's PR is not read.
    submit.set_modified(days_ago(31)).unwrap();
    let synced = sync(&r);
    assert_eq!(synced["prs"], json!([]), "{synced}");
    assert_eq!(listed(&r), None);

    // Posted 29 days ago, it is, and the code change gets a follow-up the next round reviews.
    submit.set_modified(days_ago(29)).unwrap();
    let synced = sync(&r);
    assert_eq!(synced["message"], "1 with new commits, 1 follow-up queued");
    assert_eq!(
        listed(&r).unwrap()["follow_up"],
        json!({"run_id": RUN_ID, "head_sha": first, "since_head": first, "since_run": RUN_ID})
    );
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");
}

#[test]
fn no_follow_up_for_a_rebase_an_approval_a_parked_pr_or_a_merged_pr() {
    // A rebase that changes no code.
    let (r, run, head) = crate::rebases::rebased_pr();
    let first = read_json(&run.join("run.json"))["head_sha"]
        .as_str()
        .unwrap()
        .to_string();
    posted(&run, &first, "COMMENT");
    on_github(&r, "OPEN", &head);
    assert_eq!(sync(&r)["prs"][0]["outcome"], "rebased");
    assert_eq!(listed(&r), None);

    type Setup = fn(&Path, &str);
    // A review not posted gets a re-review instead (rereviews.rs).
    let cases: [(&str, &str, Setup); 4] = [
        ("an approval", "OPEN", |run, first| {
            posted(run, first, "APPROVE")
        }),
        ("an approval the user removed", "OPEN", |run, first| {
            posted(run, first, "APPROVE");
            remove(run);
        }),
        ("a PR the user parked", "OPEN", |run, first| {
            posted(run, first, "COMMENT");
            park(run);
        }),
        ("a merged PR", "MERGED", |run, first| {
            posted(run, first, "COMMENT")
        }),
    ];
    for (what, state, setup) in cases {
        let (r, run, first, second) = changed_pr();
        setup(&run, &first);
        on_github(&r, state, &second);
        let synced = sync(&r);
        assert_eq!(listed(&r), None, "{what}: {synced}");
        assert!(
            !synced["message"].as_str().unwrap().contains("follow-up"),
            "{what}"
        );
    }
}

#[test]
fn a_review_posted_after_pushing_fixes_follows_up_from_the_pushed_head() {
    // whooper submit --with-fixes pushed the second head and posted the review there.
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    let mut submit = read_json(&run.join("submit.json"));
    submit["fixes"] =
        json!({"head": second, "commits": [{"sha": "abc", "subject": "Fix", "comment": "1"}]});
    fs::write(run.join("submit.json"), submit.to_string()).unwrap();
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(listed(&r), None, "{synced}");

    // The author's change after it gets one, from the pushed head.
    let third = r.commit(
        "pr-12",
        &[("a.txt", &lines().replace("line 15\n", "line 15c\n"))],
        "again",
    );
    on_github(&r, "OPEN", &third);
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], true);
    assert_eq!(listed(&r).unwrap()["follow_up"]["head_sha"], second);
}

/// GitHub's conversation of PR 12: the user's review 7 with its comment on line 16, which alice
/// answered in a reply of her own, and a comment of another reviewer that is no thread of the user's.
pub(crate) fn conversation() -> Value {
    let comment = |id: i64, reply_to: Option<i64>, author: &str, at: &str, body: &str| {
        json!({"databaseId": id, "url": format!("https://github.com/{REPO}/pull/12#discussion_r{id}"),
               "replyTo": reply_to.map(|r| json!({"databaseId": r})), "author": {"login": author},
               "createdAt": at, "lastEditedAt": null, "path": "a.txt", "originalLine": 16,
               "originalStartLine": null, "originalCommit": {"oid": "c"}, "diffHunk": "@@", "body": body})
    };
    let review = |id: i64, author: &str, at: &str, comments: Vec<Value>| {
        json!({"databaseId": id, "author": {"login": author}, "state": "COMMENTED", "submittedAt": at,
               "body": "", "commit": {"oid": "c"}, "comments": {"totalCount": comments.len(), "nodes": comments}})
    };
    let reviews = vec![
        review(
            7,
            LOGIN,
            "2031-07-27T01:00:00Z",
            vec![comment(
                70,
                None,
                LOGIN,
                "2031-07-27T01:00:00Z",
                "AI comment (vetted)\n\n**question:** Why 15?",
            )],
        ),
        review(
            8,
            "alice",
            "2031-07-27T03:00:00Z",
            vec![comment(
                80,
                Some(70),
                "alice",
                "2031-07-27T03:00:00Z",
                "15b explains it now.",
            )],
        ),
        review(
            9,
            "bob",
            "2031-07-27T02:00:00Z",
            vec![comment(
                90,
                None,
                "bob",
                "2031-07-27T02:00:00Z",
                "Looks fine.",
            )],
        ),
    ];
    json!({"data": {"repository": {"pullRequest": {"url": format!("https://github.com/{REPO}/pull/12"), "number": 12,
        "title": "Rename line 15", "body": "", "author": {"login": "alice"},
        "userContentEdits": {"totalCount": 0, "nodes": []},
        "reviews": {"totalCount": reviews.len(), "nodes": reviews},
        "comments": {"totalCount": 0, "nodes": []}}}}})
}

#[test]
fn a_follow_ups_review_shows_the_posted_comments_their_replies_and_only_what_the_author_changed() {
    let (r, run, first, _) = changed_pr();
    posted(&run, &first, "COMMENT");
    // main moves, and the author rebases onto it and changes the code: the follow-up's diff holds the
    // author's change, not main's new lines.
    let top: String = (1..=5).map(|n| format!("top {n}\n")).collect();
    r.commit(
        "main",
        &[("a.txt", &format!("{top}{}", lines()))],
        "main moves",
    );
    let main = r.git(&["rev-parse", "main"]);
    let rebased = r.rebase("pr-12", &main, &format!("{first}~1"));
    let changed = r.git(&["show", &format!("{rebased}:a.txt")]);
    let head = r.commit(
        "pr-12",
        &[(
            "a.txt",
            &format!(
                "{}\n",
                changed.replace("line 15b, explained", "line 15b, explained twice")
            ),
        )],
        "answer the review",
    );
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
    let mut item = r.item(12, &head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "head_sha": first});
    let item_path = r.w.root().join("item.json");
    fs::write(&item_path, item.to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let follow = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());

    let saved = read_json(&follow.join("follow-up.json"));
    assert_eq!(saved["since"], "replayed");
    // Only the user's thread is an item: bob's comment is no round of theirs.
    assert_eq!(saved["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        saved["items"][0]["url"],
        format!("https://github.com/{REPO}/pull/12#discussion_r70")
    );
    let patch = fs::read_to_string(follow.join("follow-up.patch")).unwrap();
    // Both of the author's commits since: the one changed_pr made and this one.
    assert!(
        patch.contains("-line 15b\n+line 15b, explained twice\n"),
        "{patch}"
    );
    assert!(!patch.contains("top 1"), "{patch}");

    let prompt = fs::read_to_string(follow.join("prompt.md")).unwrap();
    for line in [
        format!(
            "Sam reviewed this PR at head `{}` and posted 1 comment on GitHub.",
            &first[..12]
        ),
        // The line is counted at the commit GitHub says the comment was made on.
        format!(
            "#### r1-c1: `a.txt` line 16 at `c` ([on GitHub](https://github.com/{REPO}/pull/12#discussion_r70))\n\n> AI comment (vetted)\n>\n> **question:** Why 15?"
        ),
        "- @alice, 2031-07-27T03:00:00Z:\n  > 15b explains it now.".into(),
        format!(
            "`{}` holds what the author changed in the PR itself",
            follow.join("follow-up.patch").display()
        ),
        "Add `follow_up` to `overview.json`".into(),
        // It reviews what the author changed since, not the whole PR again.
        format!(
            "Whooper reviewed this PR before, at head `{}`",
            &first[..12]
        ),
        format!(
            "Your task is the change in `{}`",
            follow.join("follow-up.patch").display()
        ),
        format!("3. Review what changed since `{}`", &first[..12]),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
    assert!(!prompt.contains("Review the PR again"), "{prompt}");
    assert!(!prompt.contains("Looks fine."), "{prompt}");
    // The fetch of the posted head left no ref in the clone.
    let clone = r.w.root().join("cache/whooper/repos/sample-org-plain-repo");
    assert_eq!(r.w.git(&clone, &["for-each-ref", "refs/whooper"]), "");

    // The overview's follow_up: an entry for c1, and one naming no comment, which Whooper leaves out.
    let run_id = follow.file_name().unwrap().to_str().unwrap().to_string();
    let overview = json!({"summary": "s", "verdict_reason": "r", "before_after": [], "places": [], "layers": [],
        "flow": null, "checked": [], "not_checked": [],
        "follow_up": {"summary": "Explained 15b.", "comments": [
            {"id": "r1-c1", "summary": "Why 15", "status": "fixed", "evidence": "`a.txt:21` explains it.", "path": "a.txt", "line": 21},
            {"id": "c2", "summary": "Made up", "status": "open", "evidence": "None."}]}});
    fs::write(follow.join("overview.json"), overview.to_string()).unwrap();
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", &run_id])).unwrap();
    assert_eq!(shown["follow_up"]["items"][0]["id"], "r1-c1");
    let kept: Vec<&Value> = shown["overview"]["follow_up"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["id"])
        .collect();
    assert_eq!(kept, [&json!("r1-c1")]);
    let problems = shown["overview_problems"].as_array().unwrap();
    assert!(
        problems
            .iter()
            .any(|p| p["at"] == "follow_up.comments[1]"
                && p["reason"] == "the facts list no comment c2"),
        "{problems:?}"
    );
    // The list's row says it is a follow-up, and how many comments still wait on the author. The review
    // it followed up on, dated 2031, would list as the PR's newest.
    fs::remove_dir_all(&run).unwrap();
    let row = r.item_of(&run_id);
    let detail = row["detail"].as_str().unwrap();
    assert!(
        detail.contains(" · follow-up · all addressed · "),
        "{detail}"
    );
}

/// The run of a follow-up the user did not post, of PR 12 at head, after the review RUN_ID.
pub(crate) const FOLLOW_UP_ID: &str = "20310727T020246Z-12";

/// changed_pr with its review posted as a comment and an unposted follow-up of it at the second head;
/// the author then changes line 3, to the head it returns last.
fn chained_pr() -> (Rebases, PathBuf, PathBuf, String, String, String) {
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    let mut item = r.item(12, &second, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "head_sha": first});
    let follow = r.review(FOLLOW_UP_ID, &item, "main", "a.txt", 16);
    let at_second = r.git(&["show", &format!("{second}:a.txt")]);
    let third = r.commit(
        "pr-12",
        &[(
            "a.txt",
            &format!("{}\n", at_second.replace("line 3\n", "line three\n")),
        )],
        "change line 3",
    );
    (r, run, follow, first, second, third)
}

#[test]
fn a_reply_check_after_a_follow_up_the_user_did_not_post_keeps_its_findings_and_drafts() {
    let (r, _, follow, _, second, _) = chained_pr();
    let walkthrough = json!({"summary": "Adds 15b.", "verdict_reason": "r", "before_after": [], "places": [],
        "layers": [], "flow": null, "checked": [], "not_checked": []});
    fs::write(follow.join("overview.json"), walkthrough.to_string()).unwrap();
    fs::write(
        follow.join("drafts.json"),
        json!({"included": ["1"]}).to_string(),
    )
    .unwrap();
    on_github(&r, "OPEN", &second);
    crate::thread_replies::threads_and_comments(&r, &[crate::thread_replies::ALICE], &[]);
    sync(&r);
    assert_eq!(listed(&r).unwrap()["follow_up"]["since_run"], FOLLOW_UP_ID);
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
    fs::write(&item_path, listed(&r).unwrap().to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    // The prompt points at the unposted follow-up's findings, which it keeps.
    assert!(
        prompt.contains(&format!("`{}`", follow.join("findings.json").display())),
        "{prompt}"
    );
    // The unposted follow-up's question, and the user's include of it, come along.
    let findings = read_json(&run.join("findings.json"));
    assert_eq!(findings["findings"][0]["title"], "Why 15?");
    assert_eq!(
        read_json(&run.join("drafts.json"))["included"],
        json!(["1"])
    );
}

#[test]
fn after_a_follow_up_the_user_did_not_post_the_next_code_change_gets_one_since_that_follow_up() {
    let (r, _, _, first, second, third) = chained_pr();
    on_github(&r, "OPEN", &third);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["follow_up_queued"], true, "{synced}");
    // The comments come from the posted review, and the diff starts at the follow-up's head.
    assert_eq!(
        listed(&r).unwrap()["follow_up"],
        json!({"run_id": RUN_ID, "head_sha": first, "since_head": second, "since_run": FOLLOW_UP_ID})
    );

    // The follow-up's review checks the posted comment, and its patch holds only the change since the
    // unposted follow-up.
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
    fs::write(&item_path, listed(&r).unwrap().to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let saved = read_json(&run.join("follow-up.json"));
    assert_eq!(
        (
            &saved["run_id"],
            &saved["reviewed_head"],
            &saved["since_head"],
            &saved["since"]
        ),
        (
            &json!(RUN_ID),
            &json!(first),
            &json!(second),
            &json!("same_base")
        )
    );
    assert_eq!(
        saved["items"][0]["url"],
        format!("https://github.com/{REPO}/pull/12#discussion_r70")
    );
    let patch = fs::read_to_string(run.join("follow-up.patch")).unwrap();
    assert!(patch.contains("-line 3\n+line three\n"), "{patch}");
    assert!(!patch.contains("explained"), "{patch}");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        format!(
            "Sam reviewed this PR at head `{}` and posted 1 comment on GitHub.",
            &first[..12]
        ),
        format!(
            "Whooper reviewed the PR again at `{0}`, and Sam did not post that review, so what changed since `{0}` is what is new",
            &second[..12]
        ),
        format!("holds `git diff {} {}`", &second[..12], &third[..12]),
        format!("3. Review what changed since `{}`", &second[..12]),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
}

#[test]
fn no_chained_follow_up_after_a_later_approval_or_a_park() {
    let (r, _, follow, _, second, third) = chained_pr();
    posted(&follow, &second, "APPROVE");
    on_github(&r, "OPEN", &third);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["code_change"], true, "{synced}");
    assert_eq!(listed(&r), None, "{synced}");

    // Parking the PR also stops them; removing the posted review does not.
    let (r, run, follow, ..) = chained_pr();
    let third = r.git(&["rev-parse", "pr-12"]);
    on_github(&r, "OPEN", &third);
    park(&follow);
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], Value::Null);
    assert_eq!(listed(&r), None);
    unpark(&follow);
    remove(&run);
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], true);
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");

    // Removing the follow-up the user did not post, the PR's newest review, holds back only its own
    // head: a follow-up listed for later commits still runs. Later syncs no longer read the PR, as for
    // any review removed unposted.
    let (r, _, follow, ..) = chained_pr();
    let third = r.git(&["rev-parse", "pr-12"]);
    on_github(&r, "OPEN", &third);
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], true);
    remove(&follow);
    let synced = sync(&r);
    assert_eq!(synced["prs"], json!([]), "{synced}");
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");
}

/// Adds change to the decision_changes of run's submit.json, as whooper review-decision records it.
fn decided(run: &Path, change: Value) {
    let path = run.join("submit.json");
    let mut submit = read_json(&path);
    submit["response"]["submitted_at"] = json!("2031-07-27T02:00:00Z");
    let mut changes = submit["decision_changes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    changes.push(change);
    submit["decision_changes"] = json!(changes);
    fs::write(path, submit.to_string()).unwrap();
}

#[test]
fn follow_ups_follow_the_newest_decision_a_withdrawn_approval_gets_them_and_a_later_approval_ends_them()
 {
    // An approval withdrawn since, by a dismissal or by a review that requests changes, is no approval.
    for (to, method) in [
        ("DISMISSED", "dismiss"),
        ("REQUEST_CHANGES", "request_changes"),
    ] {
        let (r, run, first, second) = changed_pr();
        posted(&run, &first, "APPROVE");
        decided(
            &run,
            json!({"at": "2031-07-27T03:00:00+00:00", "from": "APPROVE", "to": to, "method": method,
                   "review_id": 8000, "commit_id": first, "message": "Found a bug."}),
        );
        on_github(&r, "OPEN", &second);
        let synced = sync(&r);
        assert_eq!(synced["prs"][0]["follow_up_queued"], true, "{to}: {synced}");
        assert_eq!(
            listed(&r).unwrap()["follow_up"],
            json!({"run_id": RUN_ID, "head_sha": first, "since_head": first, "since_run": RUN_ID}),
            "{to}"
        );
    }

    // A comment approved since with a new review is an approval: no follow-up.
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    decided(
        &run,
        json!({"at": "2031-07-27T03:00:00+00:00", "from": "COMMENT", "to": "APPROVE", "method": "approve",
               "review_id": 8000, "commit_id": first, "message": ""}),
    );
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(listed(&r), None, "{synced}");
    assert!(!synced["message"].as_str().unwrap().contains("follow-up"));

    // Withdrawn again, the approval no longer holds them back.
    decided(
        &run,
        json!({"at": "2031-07-27T04:00:00+00:00", "from": "APPROVE", "to": "DISMISSED", "method": "dismiss",
               "review_id": 8000, "commit_id": first, "message": "Too soon."}),
    );
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], true);
}

/// A follow-up whose change since conflicts with a merged base, with Review anyway when force: it names
/// the files the base also edited and keeps base-edits.patch, which its prompt sends the agent to.
fn follow_up_with_base_edits(force: bool) {
    let (r, run, first, _) = changed_pr();
    posted(&run, &first, "COMMENT");
    // main changes the PR's line 15 too, and the author merges it, keeping their own line 15 and
    // rewriting line 15b.
    r.commit(
        "main",
        &[("a.txt", &lines().replace("line 15\n", "line XV\n"))],
        "main moves",
    );
    let merged = lines().replace("line 15\n", "line fifteen\nline 15b, merged\n");
    let head = r.commit("pr-12-merged", &[("a.txt", &merged)], "merge main");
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
    let mut item = r.item(12, &head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "head_sha": first});
    if force {
        item["force_full"] = json!(true);
    }
    let item_path = r.w.root().join("item.json");
    fs::write(&item_path, item.to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let follow = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let saved = read_json(&follow.join("follow-up.json"));
    assert_eq!(
        (&saved["since"], &saved["resolved"]["files"]),
        (&json!("resolved"), &json!(["a.txt"]))
    );
    let patch = fs::read_to_string(follow.join("follow-up.patch")).unwrap();
    assert!(patch.contains("-line 15b\n+line 15b, merged\n"), "{patch}");
    let prompt = fs::read_to_string(follow.join("prompt.md")).unwrap();
    let line = format!(
        "Where both edited the same lines, in `a.txt`, `{}` may show the base's edits as if the author made them.",
        follow.join("follow-up.patch").display()
    );
    assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    assert!(follow.join("base-edits.patch").is_file(), "{prompt}");
}

#[test]
fn a_follow_up_whose_change_since_conflicts_with_a_merged_base_names_the_files_the_base_also_edited()
 {
    follow_up_with_base_edits(false);
}

#[test]
fn review_anyway_on_such_a_follow_up_keeps_the_base_edits_its_prompt_names() {
    follow_up_with_base_edits(true);
}
