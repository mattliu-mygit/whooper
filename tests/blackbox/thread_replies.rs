//! Black-box tests of follow-ups for new replies: when someone other than the user, and no bot, replies
//! in a thread of the user's posted comment since the PR's newest review, whooper sync puts a follow-up
//! on the recheck list with no code change; the follow-up's prompt asks whether each fix and answer
//! holds; and the replies it drafts in the user's threads post as replies there. The PRs live in
//! rebases::Rebases's local origin; gh is its fake, which answers a read of review threads with
//! threads.json.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use crate::follow_ups::{
    FOLLOW_UP_ID, LIST, changed_pr, conversation, listed, on_github, posted, sync,
};
use crate::rebases::{REPO, RUN_ID, Rebases, lines};
use serde_json::{Value, json};

/// A reply in a thread: its GitHub ID, its author's login and type (User or Bot), and when it was written.
type Reply<'a> = (i64, &'a str, &'a str, &'a str);

/// alice's answer to the user's comment, a day after the review.
pub(crate) const ALICE: Reply = (80, "alice", "User", "2031-07-28T01:00:00Z");

const REPLIES_REASON: &str = "There are new replies to your review since its last review, so this run checks whether they answer it.";

/// Has gh answer a read of PR 12's review threads with the thread of the user's comment 70 of review 7
/// with replies, and bob's thread of review 9, which alice answered too.
fn threads(r: &Rebases, replies: &[Reply]) {
    threads_and_comments(r, replies, &[]);
}

/// threads, and the PR's conversation comments, each a Reply too.
pub(crate) fn threads_and_comments(r: &Rebases, replies: &[Reply], comments: &[Reply]) {
    let comment = |id: i64, login: &str, kind: &str, at: &str, review: i64| {
        json!({"databaseId": id, "createdAt": at, "author": {"__typename": kind, "login": login},
               "pullRequestReview": {"databaseId": review}})
    };
    let mut ours = vec![comment(70, LOGIN, "User", "2031-07-27T01:30:00Z", 7)];
    ours.extend(
        replies
            .iter()
            .map(|(id, login, kind, at)| comment(*id, login, kind, at, 8)),
    );
    let bobs = vec![
        comment(90, "bob", "User", "2031-07-27T02:00:00Z", 9),
        comment(91, "alice", "User", "2031-07-28T05:00:00Z", 10),
    ];
    let conversation: Vec<Value> = comments
        .iter()
        .map(|(id, login, kind, at)| json!({"databaseId": id, "createdAt": at, "author": {"__typename": kind, "login": login}}))
        .collect();
    let reply = json!({"data": {"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1},
        "p0": {"pullRequest": {"reviewThreads": {"nodes": [{"comments": {"nodes": ours}}, {"comments": {"nodes": bobs}}]},
               "comments": {"nodes": conversation}}}}});
    fs::write(r.w.fakes.join("threads.json"), reply.to_string()).unwrap();
}

/// PR 12 reviewed at its head, the review posted as a comment, and GitHub reading the PR open at that
/// head: no code change since.
pub(crate) fn quiet_pr() -> (Rebases, PathBuf, String) {
    let r = Rebases::new();
    let changed = lines().replace("line 15\n", "line fifteen\nline 15b\n");
    let head = r.commit("pr-12", &[("a.txt", &changed)], "the PR");
    let run = r.review(RUN_ID, &r.item(12, &head, "main"), "main", "a.txt", 16);
    posted(&run, &head, "COMMENT");
    on_github(&r, "OPEN", &head);
    (r, run, head)
}

fn record(r: &Rebases, name: &str, body: Value) {
    let path = r.w.state.join("prs/sample-org-plain-repo-12").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body.to_string()).unwrap();
}

#[test]
fn a_new_reply_in_a_posted_comments_thread_queues_a_follow_up_with_no_code_change() {
    let (r, _, head) = quiet_pr();
    threads(&r, &[]);
    let synced = sync(&r);
    assert_eq!(listed(&r), None, "{synced}");

    threads(&r, &[ALICE]);
    let synced = sync(&r);
    let entry = &synced["prs"][0];
    assert_eq!(
        (&entry["new_replies"], &entry["follow_up_queued"]),
        (&json!(1), &json!(true)),
        "{synced}"
    );
    assert_eq!(
        synced["message"],
        "nothing changed; 1 PR open, 1 follow-up queued"
    );
    assert_eq!(
        listed(&r).unwrap(),
        json!({"kind": "follow_up", "repo": REPO, "pr": 12, "head_sha": head, "base_ref": "main",
               "source": "follow_up", "slack": null, "reason": REPLIES_REASON,
               "follow_up": {"run_id": RUN_ID, "head_sha": head, "since_head": head,
                             "since_run": RUN_ID, "new_replies": 1, "reply_id": 80, "reply_head": head},
               "queued_by": "sync"})
    );

    // A later sync finds it listed and lists nothing again; the next round reviews it.
    assert_eq!(sync(&r)["prs"][0]["follow_up_queued"], Value::Null);
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");

    // Once a follow-up for that reply ran, the reply queues none again.
    record(
        &r,
        &format!("{head}.r80.follow_up.json"),
        json!({"status": "done", "failures": 0}),
    );
    fs::remove_file(r.w.state.join(LIST)).unwrap();
    sync(&r);
    assert_eq!(listed(&r), None);

    // A further reply queues another, which checks both.
    threads(&r, &[ALICE, (81, "alice", "User", "2031-07-28T02:00:00Z")]);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["new_replies"], 2, "{synced}");
    let follow = &listed(&r).unwrap()["follow_up"];
    assert_eq!(
        (&follow["reply_id"], &follow["new_replies"]),
        (&json!(81), &json!(2))
    );

    // No daily limit holds it: three follow-ups of the PR started today, and select still starts it.
    let now = jiff::Timestamp::now().to_string();
    for h in ["h1", "h2", "h3"] {
        record(
            &r,
            &format!("{h}.follow_up.json"),
            json!({"status": "done", "failures": 0, "started_at": now}),
        );
    }
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work, vec![listed(&r).unwrap()], "{said}");
}

#[test]
fn the_users_own_replies_bots_and_replies_the_newest_review_saw_queue_nothing() {
    let (r, run, _) = quiet_pr();
    // The newest review read reply 85 in the conversation.
    fs::write(
        run.join("github.json"),
        json!({"reviews": [{"id": 8, "comments": [{"id": 85}]}]}).to_string(),
    )
    .unwrap();
    threads(
        &r,
        &[
            (82, LOGIN, "User", "2031-07-28T01:00:00Z"),
            (83, "ci-review-bot", "User", "2031-07-28T01:00:00Z"),
            (84, "github-actions", "Bot", "2031-07-28T01:00:00Z"),
            (85, "alice", "User", "2031-07-28T01:00:00Z"),
            // Before the newest review started.
            (86, "alice", "User", "2031-07-27T01:00:00Z"),
        ],
    );
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["new_replies"], Value::Null, "{synced}");
    assert_eq!(listed(&r), None);
}

#[test]
fn no_reply_follow_up_after_an_approval_a_park_or_for_a_pr_that_is_not_open() {
    type Setup = fn(&Rebases, &std::path::Path, &str);
    let cases: [(&str, Setup); 4] = [
        ("an approval", |_, run, head| posted(run, head, "APPROVE")),
        ("a PR the user parked", |_, run, _| park(run)),
        ("a merged PR", |r, _, head| on_github(r, "MERGED", head)),
        ("a closed PR", |r, _, head| on_github(r, "CLOSED", head)),
    ];
    for (what, setup) in cases {
        let (r, run, head) = quiet_pr();
        threads(&r, &[ALICE]);
        setup(&r, &run, &head);
        let synced = sync(&r);
        assert_eq!(listed(&r), None, "{what}: {synced}");
        assert!(
            !synced["message"].as_str().unwrap().contains("follow-up"),
            "{what}: {synced}"
        );
    }
}

#[test]
fn a_code_change_and_new_replies_at_once_queue_one_follow_up() {
    let (r, run, first, second) = changed_pr();
    posted(&run, &first, "COMMENT");
    on_github(&r, "OPEN", &second);
    threads(&r, &[ALICE]);
    let synced = sync(&r);
    assert_eq!(
        synced["message"], "1 with new commits, 1 follow-up queued",
        "{synced}"
    );
    assert_eq!(
        listed(&r).unwrap(),
        json!({"kind": "follow_up", "repo": REPO, "pr": 12, "head_sha": second, "base_ref": "main",
               "source": "follow_up", "slack": null,
               "reason": "The author pushed code changes after you posted your review's comments, and there are new replies to your review, so this run follows up on them.",
               "follow_up": {"run_id": RUN_ID, "head_sha": first, "since_head": first, "since_run": RUN_ID, "new_replies": 1},
               "queued_by": "sync"})
    );
}

#[test]
fn a_reply_with_no_code_change_gets_a_reply_check_that_keeps_the_earlier_walkthrough() {
    let (r, earlier, _) = quiet_pr();
    // The earlier review's walkthrough, with the follow_up it had.
    let walkthrough = json!({"summary": "Adds 15b.", "verdict_reason": "r", "before_after": [], "places": [],
        "layers": [], "flow": null, "checked": ["Read the diff."], "not_checked": [],
        "follow_up": {"summary": "old", "comments": []}});
    fs::write(earlier.join("overview.json"), walkthrough.to_string()).unwrap();
    let marker = r.w.root().join("setup-ran");
    script(
        &r.w.root().join("config/setup.sh"),
        &format!("touch '{}'", marker.display()),
    );
    r.w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    threads(&r, &[ALICE]);
    sync(&r);
    // The agent's own findings, which a reply check doesn't keep.
    r.w.fake_claude("");
    let mut result = read_json(&r.w.fakes.join("result.json"));
    result["structured_output"]["findings"] = json!([{"id": "1", "path": "a.txt", "line": 16, "side": "RIGHT",
        "title": "New?", "draft": "**issue:** New?", "kind": "caller_visible_bug"}]);
    fs::write(r.w.fakes.join("result.json"), result.to_string()).unwrap();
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
    assert!(
        prompt.contains("3. This is a reply check: do not review the PR again."),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!("the code review `{RUN_ID}` read")),
        "{prompt}"
    );
    assert!(
        !prompt.contains("3. Review the PR again at the head"),
        "{prompt}"
    );
    assert!(prompt.contains("Repository setup: skipped: this reply check reads the code an earlier review already read"), "{prompt}");
    assert!(!marker.exists(), "the setup script ran");
    // The walkthrough the agent started from is the earlier one, without its follow_up.
    let overview = read_json(&run.join("overview.json"));
    assert_eq!(overview["summary"], "Adds 15b.");
    assert!(overview.get("follow_up").is_none(), "{overview}");
    // The earlier review was posted, so its findings are threads now, and the agent's aren't kept.
    assert_eq!(read_json(&run.join("findings.json"))["findings"], json!([]));
}

#[test]
fn a_reply_follow_ups_prompt_shows_the_replies_and_asks_whether_each_fix_and_answer_holds() {
    let (r, _, head) = quiet_pr();
    threads(&r, &[ALICE]);
    sync(&r);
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
    assert_eq!(read_json(&run.join("follow-up.json"))["new_replies"], 1);
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        "Since the last review, Sam's reviews have 1 new reply, in their comments' threads or the PR's conversation, with no code change.",
        "- @alice, 2031-07-27T03:00:00Z:\n  > 15b explains it now.",
        &format!("The author pushed no commits since `{}`, so", &head[..12]),
        "Do not take a reply's or a commit's word for it,",
        "- `fixed_incorrectly`:",
        "- `answer_wrong`:",
        "add it to `thread_replies` in\n   `findings.json`",
        // With no new code, its review of what changed since finds the empty diff.
        "3. Review what changed since",
    ] {
        assert!(prompt.contains(line), "{line}\n---\n{prompt}");
    }
    // Its record is named by the reply, as the sync's check reads it.
    assert!(
        r.w.state
            .join(format!(
                "prs/sample-org-plain-repo-12/{head}.r80.follow_up.json"
            ))
            .exists()
    );
}

/// A follow-up of the posted review at head, the run FOLLOW_UP_ID, checking comment c1 (GitHub ID 70)
/// and c2, which Whooper couldn't find on GitHub; its findings.json drafts replies in the threads of
/// c1, of c2, and of c9, which the follow-up has no comment of.
fn follow_up_with_replies(r: &Rebases, head: &str) -> PathBuf {
    let mut item = r.item(12, head, "main");
    item["kind"] = json!("follow_up");
    item["follow_up"] = json!({"run_id": RUN_ID, "head_sha": head, "since_head": head,
                               "new_replies": 1, "reply_id": 80, "reply_head": head});
    let run = r.review(FOLLOW_UP_ID, &item, "main", "a.txt", 16);
    let follow_up = json!({"run_id": RUN_ID, "reviewed_head": head, "since_head": head, "head_sha": head,
        "review_url": null, "message": "", "threads_read": true, "since": "same_base", "patch": "follow-up.patch",
        "new_replies": 1, "comments": [
            {"id": "c1", "github_id": 70, "url": format!("https://github.com/{REPO}/pull/12#discussion_r70"),
             "path": "a.txt", "line": 16, "side": "RIGHT", "body": "Why 15?",
             "replies": [{"author": "alice", "created_at": "2031-07-28T01:00:00Z", "body": "Fixed.", "url": null}]},
            {"id": "c2", "github_id": null, "url": null, "path": "a.txt", "line": 3, "side": "RIGHT",
             "body": "Typo.", "replies": []}]});
    fs::write(run.join("follow-up.json"), follow_up.to_string()).unwrap();
    let mut result = read_json(&run.join("findings.json"));
    result["approval"]["verdict"] = json!("approve_once_ci_passes");
    result["findings"] = json!([]);
    result["thread_replies"] = json!([
        {"comment": "c1", "body": "**issue:** `a.txt:16` still says 15."},
        {"comment": "c2", "body": "**issue:** Still a typo."},
        {"comment": "c9", "body": "**issue:** Made up."},
        {"comment": "c1", "body": "**issue:** Again."},
    ]);
    fs::write(run.join("findings.json"), result.to_string()).unwrap();
    run
}

#[test]
fn a_follow_ups_thread_replies_are_drafts_that_post_as_replies_in_their_threads() {
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_replies(&r, &head);
    let id = FOLLOW_UP_ID;

    // Whooper keeps the reply to c1, as a draft that starts included, and says why it skipped the rest.
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    let kept = &shown["findings"]["thread_replies"];
    assert_eq!(kept.as_array().unwrap().len(), 1, "{kept}");
    assert_eq!(
        (
            &kept[0]["id"],
            &kept[0]["github_id"],
            &kept[0]["path"],
            &kept[0]["line"]
        ),
        (&json!("reply-c1"), &json!(70), &json!("a.txt"), &json!(16))
    );
    let reasons: Vec<&str> = shown["dropped_problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["item"] == "thread reply")
        .map(|p| p["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "Whooper couldn't find c2 on GitHub to reply to",
            "the follow-up has no comment c9",
            "an earlier reply answers c1 too"
        ]
    );
    let drafts: Value = serde_json::from_str(&r.w.ok(&["draft", id])).unwrap();
    assert_eq!(drafts["findings"]["reply-c1"], json!({"included": true}));
    // An included reply that is an issue makes approving unsafe, as a finding would.
    assert_eq!(drafts["event"], "COMMENT");
    assert_eq!(shown["safe_to_approve"], false);
    r.w.ok(&["draft", id, "leave-out", "reply-c1"]);
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    assert_eq!(shown["safe_to_approve"], true);
    r.w.ok(&["draft", id, "include", "reply-c1"]);

    // The request names the reply, so the fingerprint covers it: an edit changes it.
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    let fingerprint = |out: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix("fingerprint: "))
            .unwrap()
            .to_string()
    };
    let printed = fingerprint(&r.w.ok(&["submit", id, "--print"]));
    let request = read_json(&run.join("submit-request.json"));
    assert_eq!(
        request["replies"],
        json!([{"comment_id": 70, "body": "AI comment (vetted)\n\n**issue:** `a.txt:16` still says 15."}])
    );
    assert_eq!(request["comments"], json!([]));
    r.w.ok(&["draft", id, "text", "reply-c1", "Did you run `make test`?"]);
    let out = r.w.run(&["submit", id, "--expect", &printed]);
    assert_eq!(
        out.status.code(),
        Some(13),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = fingerprint(&r.w.ok(&["submit", id, "--print"]));
    assert_ne!(printed, "");

    // With no line comment and no message, submit posts no review, only the reply in c1's thread,
    // opened with the issue label it lacked.
    r.w.ok(&["submit", id, "--expect", &printed]);
    assert!(!r.w.fakes.join("posted.json").exists());
    let replies = fs::read_to_string(r.w.fakes.join("replies")).unwrap();
    let (endpoint, body) = replies.trim().split_once(' ').unwrap();
    assert_eq!(
        endpoint,
        format!("repos/{REPO}/pulls/12/comments/70/replies")
    );
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({"body": "AI comment (vetted)\n\n**issue:** Did you run `make test`?"})
    );
    let submit = read_json(&run.join("submit.json"));
    assert_eq!(
        (
            &submit["status"],
            &submit["response"],
            &submit["replies"][0]["id"]
        ),
        (&json!("posted"), &Value::Null, &json!(2))
    );

    // A submit that posted only replies is no posted review: alice's next reply queues a follow-up
    // that still checks the review the user posted, and the user's own reply queues none.
    on_github(&r, "OPEN", &head);
    threads(&r, &[(88, LOGIN, "User", "2031-07-29T01:00:00Z")]);
    sync(&r);
    assert_eq!(listed(&r), None);
    threads(
        &r,
        &[
            (88, LOGIN, "User", "2031-07-29T01:00:00Z"),
            (89, "alice", "User", "2031-07-29T02:00:00Z"),
        ],
    );
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["follow_up_queued"], true, "{synced}");
    assert_eq!(listed(&r).unwrap()["follow_up"]["run_id"], RUN_ID);
}

#[test]
fn a_review_with_comments_posts_and_then_its_thread_replies() {
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_replies(&r, &head);
    let id = FOLLOW_UP_ID;
    r.w.ok(&["draft", id, "message", "Thanks for the changes."]);
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    r.w.ok(&["submit", id]);
    let review = read_json(&r.w.fakes.join("posted.json"));
    assert_eq!(review["body"], "Thanks for the changes.");
    assert_eq!(
        review.get("replies"),
        None,
        "the review's request names no replies: {review}"
    );
    let replies = fs::read_to_string(r.w.fakes.join("replies")).unwrap();
    assert_eq!(replies.lines().count(), 1, "{replies}");
    let submit = read_json(&run.join("submit.json"));
    assert_eq!(submit["response"]["id"], 1);
    assert_eq!(submit["request"]["replies"][0]["comment_id"], 70);

    // Discarding the reply takes it out of the drafts, so it never posts.
    let (r, _, head) = quiet_pr();
    follow_up_with_replies(&r, &head);
    r.w.ok(&["draft", id, "remove", "reply-c1"]);
    let drafts: Value = serde_json::from_str(&r.w.ok(&["draft", id])).unwrap();
    assert_eq!(drafts["discarded"], json!(["reply-c1"]));
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    let out = r.w.run(&["submit", id]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("nothing to submit"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The message of the review posted_with_message posts.
const MESSAGE: &str = "Did you consider a batch route instead of the queue?";

/// posted, with MESSAGE as the review's message, which GitHub dated half an hour into the review.
fn posted_with_message(run: &std::path::Path, head: &str) {
    posted(run, head, "COMMENT");
    let mut submit = read_json(&run.join("submit.json"));
    submit["request"]["body"] = json!(MESSAGE);
    submit["response"]["submitted_at"] = json!("2031-07-27T01:30:00Z");
    fs::write(run.join("submit.json"), submit.to_string()).unwrap();
}

#[test]
fn a_new_conversation_comment_after_a_review_with_a_message_queues_a_follow_up() {
    let (r, run, head) = quiet_pr();
    posted_with_message(&run, &head);
    // The user's own comment, bots' (GitHub's Bot accounts and review_bots), and one written before
    // the review was posted queue nothing.
    let quiet = [
        (95, LOGIN, "User", "2031-07-28T01:00:00Z"),
        (96, "example-bot", "Bot", "2031-07-28T01:00:00Z"),
        (97, "ci-review-bot", "User", "2031-07-28T01:00:00Z"),
        (98, "alice", "User", "2031-07-27T01:10:00Z"),
    ];
    threads_and_comments(&r, &[], &quiet);
    let synced = sync(&r);
    assert_eq!(listed(&r), None, "{synced}");

    // alice's comment after the review queues one, named by her comment.
    let mut answered = quiet.to_vec();
    answered.push((99, "alice", "User", "2031-07-28T02:00:00Z"));
    threads_and_comments(&r, &[], &answered);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["new_replies"], 1, "{synced}");
    assert_eq!(
        listed(&r).unwrap()["follow_up"],
        json!({"run_id": RUN_ID, "head_sha": head, "since_head": head, "since_run": RUN_ID,
               "new_replies": 1, "reply_id": 99, "reply_head": head})
    );

    // A review without a message has nothing a conversation comment answers, so it queues none.
    let (r, _, _) = quiet_pr();
    threads_and_comments(&r, &[], &answered);
    let synced = sync(&r);
    assert_eq!(listed(&r), None, "{synced}");
}

#[test]
fn a_follow_up_checks_the_review_message_as_m_with_the_conversation_comments_since() {
    let (r, run, head) = quiet_pr();
    posted_with_message(&run, &head);
    threads_and_comments(&r, &[], &[(99, "alice", "User", "2031-07-28T02:00:00Z")]);
    sync(&r);
    r.w.fake_claude("");
    r.w.fake(
        "gh",
        r#"case "$*" in
  *conversation.graphql*) cat "${0%/*}/conversation.json" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
    );
    let mut github = conversation();
    let pr = &mut github["data"]["repository"]["pullRequest"];
    pr["reviews"]["nodes"][0]["body"] = json!(MESSAGE);
    let comment = |id: i64, login: &str, kind: &str, at: &str, body: &str| {
        json!({"databaseId": id, "url": format!("https://github.com/{REPO}/pull/12#issuecomment-{id}"),
               "author": {"__typename": kind, "login": login}, "createdAt": at, "lastEditedAt": null, "body": body})
    };
    let comments = vec![
        comment(
            96,
            "example-bot",
            "Bot",
            "2031-07-28T01:00:00Z",
            "Code owners: ...",
        ),
        comment(
            99,
            "alice",
            "User",
            "2031-07-28T02:00:00Z",
            "No, one per request is enough.",
        ),
        // The user's own, which the prompt lists apart, so the agent doesn't ask it again.
        comment(
            98,
            "sam-example",
            "User",
            "2031-07-28T01:30:00Z",
            "Ping: a batch route?",
        ),
    ];
    pr["comments"] = json!({"totalCount": comments.len(), "nodes": comments});
    fs::write(r.w.fakes.join("conversation.json"), github.to_string()).unwrap();
    let item_path = r.w.root().join("item.json");
    fs::write(&item_path, listed(&r).unwrap().to_string()).unwrap();
    let out = r.w.run(&["review", item_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let follow = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let saved = read_json(&follow.join("follow-up.json"));
    assert_eq!(
        saved["items"][0],
        json!({"id": "r1-m", "round": 1, "kind": "message", "github_id": 7,
               "url": format!("https://github.com/{REPO}/pull/12#pullrequestreview-7"),
               "body": MESSAGE,
               "replies": [{"author": "alice", "created_at": "2031-07-28T02:00:00Z",
                            "body": "No, one per request is enough.",
                            "url": format!("https://github.com/{REPO}/pull/12#issuecomment-99")}],
               "yours": [{"author": "sam-example", "created_at": "2031-07-28T01:30:00Z",
                          "body": "Ping: a batch route?",
                          "url": format!("https://github.com/{REPO}/pull/12#issuecomment-98")}],
               "body_changed": null, "posted_run": RUN_ID, "settled": false})
    );
    let prompt = fs::read_to_string(follow.join("prompt.md")).unwrap();
    for line in [
        "and posted a review message and 1 comment on GitHub.",
        &format!(
            "#### r1-m: round 1's review message ([on GitHub](https://github.com/{REPO}/pull/12#pullrequestreview-7))\n\n> {MESSAGE}"
        ),
        "- @alice, 2031-07-28T02:00:00Z:\n  > No, one per request is enough.",
        "What the user wrote in the PR's conversation since the review, oldest first; don't ask it again:\n- @sam-example, 2031-07-28T01:30:00Z:\n  > Ping: a batch route?",
    ] {
        assert!(prompt.contains(line), "{line}\n---\n{prompt}");
    }
    assert!(!prompt.contains("Code owners"), "{prompt}");

    // The counts include m: still open, it says so on the row; asking nothing, it counts for none.
    let run_id = follow.file_name().unwrap().to_str().unwrap().to_string();
    let entry = |id: &str, status: &str| json!({"id": id, "summary": "s", "status": status, "evidence": "e"});
    let overview = |m: &str| {
        json!({"summary": "s", "verdict_reason": "r", "before_after": [], "places": [], "layers": [],
               "flow": null, "checked": [], "not_checked": [],
               "follow_up": {"summary": "Fixed c1.", "comments": [entry("r1-m", m), entry("r1-c1", "fixed")]}})
    };
    fs::write(follow.join("overview.json"), overview("open").to_string()).unwrap();
    fs::remove_dir_all(&run).unwrap();
    let detail = r.item_of(&run_id)["detail"].as_str().unwrap().to_string();
    assert!(detail.contains(" · follow-up · 1 of 2 open · "), "{detail}");
    fs::write(follow.join("overview.json"), overview("no_ask").to_string()).unwrap();
    let detail = r.item_of(&run_id)["detail"].as_str().unwrap().to_string();
    assert!(
        detail.contains(" · follow-up · all addressed · "),
        "{detail}"
    );
}

#[test]
fn a_reply_to_the_review_message_posts_as_a_conversation_comment_that_quotes_it() {
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_replies(&r, &head);
    let id = FOLLOW_UP_ID;
    let mut saved = read_json(&run.join("follow-up.json"));
    saved["review_message"] = json!({"id": "m", "url": null, "body": "Why a queue?\n\nA batch route may do.",
                                     "body_changed": false, "replies": []});
    fs::write(run.join("follow-up.json"), saved.to_string()).unwrap();
    let mut result = read_json(&run.join("findings.json"));
    result["thread_replies"] = json!([{"comment": "m", "body": "Did you weigh the batch route?"}]);
    fs::write(run.join("findings.json"), result.to_string()).unwrap();

    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    let kept = &shown["findings"]["thread_replies"];
    assert_eq!(
        (&kept[0]["id"], &kept[0]["github_id"], &kept[0]["path"]),
        (&json!("reply-m"), &Value::Null, &Value::Null),
        "{kept}"
    );
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    r.w.ok(&["submit", id]);
    assert!(!r.w.fakes.join("posted.json").exists());
    let replies = fs::read_to_string(r.w.fakes.join("replies")).unwrap();
    let (endpoint, body) = replies.trim().split_once(' ').unwrap();
    assert_eq!(endpoint, format!("repos/{REPO}/issues/12/comments"));
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({"body": "AI comment (vetted)\n\n> Why a queue?\n>\n> A batch route may do.\n\n**issue:** Did you weigh the batch route?"})
    );
    let submit = read_json(&run.join("submit.json"));
    assert_eq!(
        submit["request"]["replies"][0]["issue_comment"], true,
        "{submit}"
    );

    // A follow-up that checks no review message keeps no reply to one.
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_replies(&r, &head);
    let mut result = read_json(&run.join("findings.json"));
    result["thread_replies"] = json!([{"comment": "m", "body": "**question:** Why?"}]);
    fs::write(run.join("findings.json"), result.to_string()).unwrap();
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    assert_eq!(shown["findings"]["thread_replies"], json!([]));
    assert!(
        shown["dropped_problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["reason"] == "the follow-up checks no review message m"),
        "{shown}"
    );
}

/// The evidence the follow-up of follow_up_with_retraction gives that the user's comment c1 was wrong.
const EVIDENCE: &str = "`a.txt:16` says 15b on purpose: the PR's description asks for it.";

/// follow_up_with_replies with no thread replies, and an overview that says the user's comment c1, in
/// the thread whose node ID is PRRT_70, was wrong itself (doesnt_hold).
fn follow_up_with_retraction(r: &Rebases, head: &str) -> PathBuf {
    let run = follow_up_with_replies(r, head);
    let mut result = read_json(&run.join("findings.json"));
    result.as_object_mut().unwrap().remove("thread_replies");
    fs::write(run.join("findings.json"), result.to_string()).unwrap();
    let mut saved = read_json(&run.join("follow-up.json"));
    saved["comments"][0]["thread_id"] = json!("PRRT_70");
    fs::write(run.join("follow-up.json"), saved.to_string()).unwrap();
    let overview = json!({"summary": "s", "verdict_reason": "r", "before_after": [], "places": [], "layers": [],
        "flow": null, "checked": [], "not_checked": [], "follow_up": {"summary": "c1 was wrong.", "comments": [
            {"id": "c1", "summary": "Why 15?", "status": "doesnt_hold", "evidence": EVIDENCE}]}});
    fs::write(run.join("overview.json"), overview.to_string()).unwrap();
    run
}

#[test]
fn a_comment_the_follow_up_finds_wrong_gets_a_retraction_that_posts_and_resolves_its_thread() {
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_retraction(&r, &head);
    let id = FOLLOW_UP_ID;

    // Whooper drafts the retraction itself, included, and it argues for nothing against approving.
    let shown: Value = serde_json::from_str(&r.w.ok(&["show", id])).unwrap();
    let kept = &shown["findings"]["thread_replies"];
    assert_eq!(
        kept,
        &json!([{"id": "retract-c1", "comment": "c1", "github_id": 70, "thread_id": "PRRT_70",
                 "url": format!("https://github.com/{REPO}/pull/12#discussion_r70"), "path": "a.txt",
                 "line": 16, "side": "RIGHT", "kind": "retraction", "title": "a retraction of your comment c1",
                 "body": format!("Retracting this: {EVIDENCE}")}])
    );
    assert_eq!(
        shown["drafts"]["findings"]["retract-c1"],
        json!({"included": true})
    );
    assert_eq!(shown["safe_to_approve"], true);

    // The request names the thread the retraction resolves; submit posts it as written, then resolves.
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    r.w.ok(&["submit", id, "--print"]);
    let body = format!("AI comment (vetted)\n\nRetracting this: {EVIDENCE}");
    assert_eq!(
        read_json(&run.join("submit-request.json"))["replies"],
        json!([{"comment_id": 70, "body": body, "resolve_thread": "PRRT_70"}])
    );
    r.w.ok(&["submit", id]);
    let replies = fs::read_to_string(r.w.fakes.join("replies")).unwrap();
    let (endpoint, posted) = replies.trim().split_once(' ').unwrap();
    assert_eq!(
        endpoint,
        format!("repos/{REPO}/pulls/12/comments/70/replies")
    );
    assert_eq!(
        serde_json::from_str::<Value>(posted).unwrap(),
        json!({"body": body})
    );
    assert_eq!(
        fs::read_to_string(r.w.fakes.join("resolved")).unwrap(),
        "id=PRRT_70\n"
    );
    let submit = read_json(&run.join("submit.json"));
    assert_eq!(
        (&submit["status"], submit.get("unresolved")),
        (&json!("posted"), None)
    );
}

#[test]
fn a_left_out_retraction_posts_nothing_and_a_failed_resolve_is_reported_after_the_reply_posts() {
    let (r, _, head) = quiet_pr();
    follow_up_with_retraction(&r, &head);
    let id = FOLLOW_UP_ID;
    r.w.ok(&["draft", id, "leave-out", "retract-c1"]);
    r.w.ok(&["draft", id, "message", "Thanks."]);
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    r.w.ok(&["submit", id]);
    assert!(r.w.fakes.join("posted.json").exists());
    assert!(!r.w.fakes.join("replies").exists());
    assert!(!r.w.fakes.join("resolved").exists());

    // GitHub refuses to resolve the thread: the retraction is on GitHub, submit says so, and saves why.
    let (r, _, head) = quiet_pr();
    let run = follow_up_with_retraction(&r, &head);
    fs::write(
        r.w.fakes.join("resolve.err"),
        "HTTP 403: Resource not accessible",
    )
    .unwrap();
    fs::write(r.w.fakes.join("head"), format!("{head}\n")).unwrap();
    let out = r.w.run(&["submit", id]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        said.contains("posted the retraction of your comment c1, but resolving its thread failed; resolve it on GitHub by hand: HTTP 403: Resource not accessible"),
        "{said}"
    );
    assert_eq!(
        fs::read_to_string(r.w.fakes.join("replies"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let submit = read_json(&run.join("submit.json"));
    assert_eq!(submit["status"], "posted");
    assert_eq!(submit["unresolved"][0]["thread_of"], "your comment c1");
}
