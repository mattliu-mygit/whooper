//! Black-box tests of whooper draft and whooper submit, on a review run of example-org/example-repo#12
//! at head h1. gh is a fake: it records each call in calls.log, reports the PR's head from the file
//! head, saves each review it is asked to post as posted-<n>.json, finds a user or team that
//! fakes/github/<path> names (`exists`), and fails any other call, so no test reaches GitHub. Unless a test changes it, the run is not safe to approve: its verdict is look_first,
//! and of its findings BUG, QUESTION, and NIT, only NIT is a nit. All three sit on lines of the diff,
//! so its drafts start as a comment with all three included.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const RUN_ID: &str = "20310727T010246Z-12";
const PATCH: &str = concat!(
    "diff --git a/services/orders/internal/api/orders.go b/services/orders/internal/api/orders.go\n",
    "--- a/services/orders/internal/api/orders.go\n+++ b/services/orders/internal/api/orders.go\n",
    "@@ -30,70 +30,71 @@ func Create()\n",
    "diff --git a/services/orders/README.md b/services/orders/README.md\n",
    "--- a/services/orders/README.md\n+++ b/services/orders/README.md\n@@ -1,5 +1,4 @@\n",
);
const RESPONSE: &str = r#"{"id": 7001, "html_url": "https://github.com/example-org/example-repo/pull/12#pullrequestreview-7001"}"#;
const UNFIT: &str =
    "has a findings.json that does not fit schemas/findings.json, so its review did not finish: ";

fn finding(fields: Value) -> Value {
    let mut f = json!({"id": "1", "path": "services/orders/internal/api/orders.go", "line": 88, "side": "RIGHT",
        "in_diff": true, "title": "Bad JSON now returns 500", "draft": "**issue:** ...", "kind": "caller_visible_bug"});
    for (k, v) in fields.as_object().unwrap() {
        f[k] = v.clone();
    }
    f
}

fn bug() -> Value {
    finding(json!({"draft": "**issue (blocking):** Bad JSON now returns 500 instead of 422."}))
}

fn question() -> Value {
    finding(
        json!({"id": "2", "kind": "question", "line": 40, "title": "Why retry twice?",
                   "draft": "**question:** Why does the client retry a call that succeeded?"}),
    )
}

/// The review skills open each draft with its label; this one lacks it.
fn nit() -> Value {
    finding(
        json!({"id": "3", "kind": "nit", "nit_kind": "wording", "path": "services/orders/README.md", "line": 3,
                   "side": "LEFT", "title": "Old flag name", "draft": "This line still names the old --fast flag."}),
    )
}

fn other_nit() -> Value {
    finding(
        json!({"id": "4", "kind": "nit", "nit_kind": "redundant_code", "line": 95, "title": "Unused count",
                   "draft": "**nit:** `count` is never read."}),
    )
}

fn reason(verdict: &str) -> &'static str {
    if verdict == "approve_once_ci_passes" {
        "Ran the orders tests; nothing needs the author."
    } else {
        "The question needs the author's answer."
    }
}

struct Submit {
    w: Whooper,
    run: PathBuf,
    work: Value,
}

impl Submit {
    fn new() -> Submit {
        let w = Whooper::new();
        fs::write(w.fakes.join("head"), "h1\n").unwrap();
        w.fake(
            "gh",
            &format!(
                r#"fakes="${{0%/*}}"
echo "$*" >> "$fakes/calls.log"
case "$*" in
  "api repos/example-org/example-repo/pulls/12 --jq .head.sha")
    [ -e "$fakes/on-head" ] && sh "$fakes/on-head"
    cat "$fakes/head" ;;
  "api --method POST repos/example-org/example-repo/pulls/12/reviews --input "*)
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    if [ -e "$fakes/refuse" ]; then
      echo '{{"message": "Unprocessable Entity", "errors": ["Line could not be resolved"], "status": "422"}}'
      echo 'gh: Unprocessable Entity (HTTP 422)' >&2
      exit 1
    fi
    n=$(ls "$fakes" | grep -c '^posted-')
    cp "$input" "$fakes/posted-$n.json"
    echo '{RESPONSE}' ;;
  "api -i users/"*|"api -i orgs/"*)
    # A user or team exists when the file github/<path> does; gh-fails stands for any other failure.
    if [ -e "$fakes/gh-fails" ]; then
      echo 'gh: Resource protected by organization SAML enforcement. (HTTP 403)' >&2
      exit 1
    fi
    if [ -e "$fakes/github/$3" ]; then printf 'HTTP/2.0 200 OK\n\n{{}}'; exit 0; fi
    scopes=$(cat "$fakes/scopes" 2>/dev/null || echo 'gist, read:org, repo, workflow')
    printf 'HTTP/2.0 404 Not Found\nX-Oauth-Scopes: %s\n\n{{"message":"Not Found","status":"404"}}' "$scopes"
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1 ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#
            ),
        );
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        let work = json!({"kind": "first_review", "repo": "example-org/example-repo", "pr": 12, "head_sha": "h1",
            "base_ref": "master", "source": "github_request", "slack": null,
            "reason": "A GitHub review request names sam-example, who has not reviewed this PR."});
        let s = Submit { w, run, work };
        s.write_run(&s.work.clone());
        s.write_findings("look_first", vec![bug(), question(), nit()], "");
        s
    }

    fn write_run(&self, work: &Value) {
        let mut ran = work.clone();
        ran["run_id"] = json!(RUN_ID);
        ran["agent"] = json!("claude");
        ran["as_of"] = Value::Null;
        fs::write(self.run.join("run.json"), ran.to_string()).unwrap();
        fs::write(self.run.join("diff.patch"), PATCH).unwrap();
    }

    fn write_findings(&self, verdict: &str, findings: Vec<Value>, skip_reason: &str) {
        let status = if skip_reason.is_empty() {
            "reviewed"
        } else {
            "skipped"
        };
        let result = json!({"status": status, "skip_reason": skip_reason,
            "approval": {"verdict": verdict, "reason": reason(verdict)}, "findings": findings});
        fs::write(self.run.join("findings.json"), result.to_string()).unwrap();
    }

    /// Saves drafts.json as a user who left every comment out and kept the comment event, which the
    /// drafts keep whatever whooper draft would start a new run as.
    fn leave_all_out(&self) {
        let drafts = json!({"event": "COMMENT", "message": "", "findings": {}});
        fs::write(self.run.join("drafts.json"), drafts.to_string()).unwrap();
    }

    fn draft(&self, change: &[&str]) -> Value {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        serde_json::from_str(&self.w.ok(&args)).unwrap()
    }

    fn submit(&self, flags: &[&str]) -> Output {
        let mut args = vec!["submit", RUN_ID];
        args.extend(flags);
        self.w.run(&args)
    }

    fn posted(&self) -> Vec<Value> {
        (0..)
            .map(|n| self.w.fakes.join(format!("posted-{n}.json")))
            .take_while(|p| p.exists())
            .map(|p| read_json(&p))
            .collect()
    }

    fn gh_calls(&self) -> Vec<String> {
        fs::read_to_string(self.w.fakes.join("calls.log"))
            .map(|t| t.lines().map(String::from).collect())
            .unwrap_or_default()
    }

    /// Runs submit --print with flags, as Prompting Time's confirmation does, and returns the
    /// fingerprint it prints.
    fn shown(&self, flags: &[&str]) -> String {
        let mut all = vec!["--print"];
        all.extend(flags);
        let printed = self.submit(&all);
        assert_eq!(printed.status.code(), Some(0), "{}", err(&printed));
        out(&printed)
            .lines()
            .last()
            .unwrap()
            .strip_prefix("fingerprint: ")
            .unwrap()
            .to_string()
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.run)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Has the lock of the run's PR name the run and a live stand-in for whooper review, as review's
    /// lock does while it reviews; returns the lock and the stand-in.
    fn hold(&self) -> (PathBuf, Holder) {
        let lock = self.w.state.join("locks/example-org-example-repo-12");
        let holder = self.w.holder("whooper-review");
        self.w.hold(&lock, holder.id());
        fs::write(lock.join("run_id"), format!("{RUN_ID}\n")).unwrap();
        (lock, holder)
    }

    /// Has the fake gh find the user or team at path, such as users/alice.
    fn exists(&self, path: &str) {
        let file = self.w.fakes.join("github").join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }

    /// The lookups of users and teams gh was asked for.
    fn lookups(&self) -> Vec<String> {
        self.gh_calls()
            .into_iter()
            .filter(|c| c.starts_with("api -i "))
            .collect()
    }

    fn request(&self) -> Value {
        read_json(&self.run.join("submit-request.json"))
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The lines of a refusal that list its reasons, which start with two spaces.
fn listed(o: &Output) -> Vec<String> {
    err(o)
        .lines()
        .filter(|l| l.starts_with("  "))
        .map(|l| l.trim().to_string())
        .collect()
}

fn code(o: &Output) -> Option<i32> {
    o.status.code()
}

const VETTED: &str = "AI comment (vetted)\n\n";

fn nit_comment() -> Value {
    json!({"path": "services/orders/README.md", "line": 3, "side": "LEFT",
           "body": format!("{VETTED}**nit:** This line still names the old --fast flag.")})
}

#[test]
fn posts_the_included_drafts_as_one_review_at_the_reviewed_head() {
    let s = Submit::new();
    for change in [
        &["include", "1"][..],
        &["include", "2"],
        &["include", "3"],
        &["approve"],
        &[
            "text",
            "2",
            "Why retry a call that succeeded? It duplicates the order.",
        ],
        &["message", "Pre-approving to unblock"],
    ] {
        s.draft(change);
    }
    // The run is not safe to approve, and the user chose to approve it anyway.
    let result = s.submit(&["--approve-anyway"]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    // A comment keeps the label its text opens with, and a text without one gets its finding kind's.
    let request = json!({"commit_id": "h1", "event": "APPROVE", "body": "Pre-approving to unblock", "comments": [
        {"path": "services/orders/internal/api/orders.go", "line": 88, "side": "RIGHT",
         "body": format!("{VETTED}**issue (blocking):** Bad JSON now returns 500 instead of 422.")},
        {"path": "services/orders/internal/api/orders.go", "line": 40, "side": "RIGHT",
         "body": format!("{VETTED}**question:** Why retry a call that succeeded? It duplicates the order.")},
        nit_comment(),
    ]});
    assert_eq!(s.posted(), std::slice::from_ref(&request));
    let response: Value = serde_json::from_str(RESPONSE).unwrap();
    assert_eq!(
        read_json(&s.run.join("submit.json")),
        json!({"status": "posted", "request": request, "response": response})
    );
    assert!(out(&result).contains(response["html_url"].as_str().unwrap()));
}

#[test]
fn a_finding_left_out_stays_out() {
    let s = Submit::new();
    for change in [
        &["leave-out", "1"][..],
        &["leave-out", "3"],
        &["include", "1"],
        &["leave-out", "1"],
    ] {
        s.draft(change);
    }
    assert_eq!(code(&s.submit(&[])), Some(0));
    let [request] = &s.posted()[..] else { panic!() };
    assert_eq!(
        (&request["event"], &request["body"]),
        (&json!("COMMENT"), &json!(""))
    );
    let lines: Vec<&Value> = request["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["line"])
        .collect();
    assert_eq!(lines, [&json!(40)]);
}

#[test]
fn new_commits_post_nothing_and_leave_the_pr_to_the_next_round() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    fs::write(s.w.fakes.join("head"), "h2\n").unwrap();
    for flags in [&["--print"][..], &[]] {
        let result = s.submit(flags);
        assert_eq!(code(&result), Some(10));
        assert!(err(&result).contains("new commits"));
        assert!(err(&result).contains("bin/whooper check"));
    }
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit.json").exists());
    assert!(!s.run.join("submit-request.json").exists());
    // The reviewed head's record says stale, and the recheck list holds the work item at the new head.
    let record =
        s.w.state
            .join("prs/example-org-example-repo-12/h1.first_review.json");
    assert_eq!(read_json(&record)["status"], "stale");
    let mut moved = s.work.clone();
    moved["head_sha"] = json!("h2");
    assert_eq!(
        without_asked(read_json(
            &s.w.state.join("rechecks/example-org-example-repo-12.json")
        )),
        moved
    );
}

#[test]
fn new_commits_bring_back_a_pr_only_a_slack_ask_brought_in() {
    let s = Submit::new();
    let mut work = s.work.clone();
    work["source"] = json!("slack_ask");
    work["slack"] = json!({"ts": "1943194837.000100", "tagged_user": true,
                           "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"});
    work["reason"] = json!("Alex asked for a review.");
    s.write_run(&work);
    fs::write(s.w.fakes.join("head"), "h2\n").unwrap();
    assert_eq!(code(&s.submit(&[])), Some(10));
    // A poll reads only the Slack posts new since the last poll, so the next round's poll lists other
    // work only.
    let other = work_item("sample-org/plain-repo", 7, "h7");
    fs::create_dir_all(s.w.state.join("poll")).unwrap();
    fs::write(
        s.w.state.join("poll/20310727T020000Z.json"),
        json!({"items": [other]}).to_string(),
    )
    .unwrap();
    let select = || -> Vec<Value> {
        s.w.ok(&["select"])
            .lines()
            .map(|l| without_asked(serde_json::from_str(l).unwrap()))
            .collect()
    };
    let mut moved = work.clone();
    moved["head_sha"] = json!("h2");
    assert_eq!(select(), [other.clone(), moved]);
    // Once the review of the new head is done, select takes the PR off the list.
    fs::write(
        s.w.state
            .join("prs/example-org-example-repo-12/h2.first_review.json"),
        r#"{"status": "done", "failures": 0, "started_at": "2031-07-27T02:05:00+00:00"}"#,
    )
    .unwrap();
    assert_eq!(select(), [other]);
    assert!(
        !s.w.state
            .join("rechecks/example-org-example-repo-12.json")
            .exists()
    );
}

#[test]
fn an_at_mention_posts_only_with_allow_mentions() {
    let s = Submit::new();
    s.exists("users/alice");
    s.exists("orgs/example-org/teams/orders-team");
    s.draft(&["include", "1"]);
    s.draft(&[
        "text",
        "1",
        "**issue:** @alice, bad JSON now returns 500; alice@example.com has the trace.",
    ]);
    s.draft(&["message", "cc @example-org/orders-team"]);
    for flags in [&[][..], &["--print"]] {
        let refused = s.submit(flags);
        assert_eq!(code(&refused), Some(12));
        assert_eq!(
            listed(&refused),
            [
                "@alice in the comment on services/orders/internal/api/orders.go:88 (finding 1)",
                "@example-org/orders-team in the message",
            ]
        );
        for text in [
            "posting would notify these people or teams on GitHub",
            "write it in backticks, like `@alice`, and GitHub notifies no one",
            "press Post anyway",
            "--allow-mentions",
        ] {
            assert!(err(&refused).contains(text), "{text}");
        }
    }
    // An email address mentions nobody, so gh is asked only about the two handles, in any order.
    let mut lookups = s.lookups();
    lookups.sort();
    assert_eq!(
        lookups,
        [
            "orgs/example-org/teams/orders-team",
            "orgs/example-org/teams/orders-team",
            "users/alice",
            "users/alice"
        ]
        .map(|p| format!("api -i {p}"))
    );
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit-request.json").exists());
    assert_eq!(code(&s.submit(&["--allow-mentions"])), Some(0));
    // --allow-mentions posts without reading GitHub about the handles.
    assert_eq!(s.lookups().len(), 4);
    let [request] = &s.posted()[..] else { panic!() };
    assert_eq!(request["body"], "cc @example-org/orders-team");
    assert_eq!(
        request["comments"][0]["body"],
        format!(
            "{VETTED}**issue:** @alice, bad JSON now returns 500; alice@example.com has the trace."
        )
    );
}

#[test]
fn the_head_and_the_handles_are_read_from_github_at_once() {
    let s = Submit::new();
    s.leave_all_out();
    s.draft(&["message", "Thanks @alice and @bob."]);
    // The head's read waits up to 5 seconds for a handle's read to start beside it.
    let fakes = s.w.fakes.display();
    fs::write(
        s.w.fakes.join("on-head"),
        format!(
            "for i in $(seq 50); do grep -q 'api -i' {fakes}/calls.log && {{ touch {fakes}/overlapped; break; }}; sleep 0.1; done"
        ),
    )
    .unwrap();
    let posted = s.submit(&[]);
    assert_eq!(code(&posted), Some(0), "{}", err(&posted));
    assert!(s.w.fakes.join("overlapped").exists());
    let mut lookups = s.lookups();
    lookups.sort();
    assert_eq!(lookups, ["api -i users/alice", "api -i users/bob"]);
}

#[test]
fn a_handle_no_user_or_team_has_posts() {
    let s = Submit::new();
    s.leave_all_out();
    // A real draft's words: @example-org/components is an npm package, and no team of the org has its name.
    let message = "The app shell and @example-org/components only ship `@font-face` rules; @example-org/components and @nobody-here have none.";
    s.draft(&["message", message]);
    let posted = s.submit(&[]);
    assert_eq!(code(&posted), Some(0), "{}", err(&posted));
    assert_eq!(s.posted()[0]["body"], message);
    // Each handle is read once, and the one in backticks not at all, all at once in any order.
    let mut lookups = s.lookups();
    lookups.sort();
    assert_eq!(
        lookups,
        [
            "api -i orgs/example-org/teams/components",
            "api -i users/nobody-here"
        ]
    );
}

#[test]
fn a_handle_gh_cannot_check_is_refused_and_says_why() {
    let s = Submit::new();
    s.leave_all_out();
    s.draft(&["message", "Uses @example-org/components."]);
    fs::write(s.w.fakes.join("gh-fails"), "").unwrap();
    let refused = s.submit(&[]);
    assert_eq!(code(&refused), Some(12));
    assert_eq!(
        listed(&refused),
        [
            "@example-org/components in the message. Whooper couldn't check that this team exists: gh: Resource protected by organization SAML enforcement. (HTTP 403)"
        ]
    );
    // GitHub hides an org's teams from a token without read:org, so its 404 proves nothing.
    fs::remove_file(s.w.fakes.join("gh-fails")).unwrap();
    fs::write(s.w.fakes.join("scopes"), "gist, repo").unwrap();
    let refused = s.submit(&[]);
    assert_eq!(code(&refused), Some(12));
    assert!(
        err(&refused).contains(
            "couldn't check that this team exists: the gh login's token lacks the read:org scope"
        ),
        "{}",
        err(&refused)
    );
    assert!(s.posted().is_empty());
}

#[test]
fn an_outside_link_does_not_stop_it() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    s.draft(&[
        "text",
        "1",
        "**issue:** Bad JSON now returns 500; https://example.com/rfc says 422.",
    ]);
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(
        s.posted()[0]["comments"][0]["body"],
        format!("{VETTED}**issue:** Bad JSON now returns 500; https://example.com/rfc says 422.")
    );
}

#[test]
fn print_writes_the_request_that_would_post_and_posts_nothing() {
    let s = Submit::new();
    s.draft(&["include", "2"]);
    let printed = s.submit(&["--print"]);
    assert_eq!(code(&printed), Some(0), "{}", err(&printed));
    assert!(out(&printed).contains("submit-request.json"));
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit.json").exists());
    // Its last line is the request's fingerprint: the SHA-256 of the file it wrote.
    let text = fs::read(s.run.join("submit-request.json")).unwrap();
    assert_eq!(
        out(&printed).lines().last().unwrap(),
        format!("fingerprint: {:x}", Sha256::digest(&text))
    );
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(
        s.posted(),
        [serde_json::from_slice::<Value>(&text).unwrap()]
    );
}

#[test]
fn expect_posts_only_the_request_print_showed() {
    let s = Submit::new();
    s.leave_all_out();
    let missing = s.submit(&["--expect"]);
    assert_eq!(code(&missing), Some(1));
    assert!(err(&missing).contains("usage"));
    s.draft(&["include", "2"]);
    let confirmed = s.shown(&[]);
    // Whooper's agent edits the comment after the user confirmed the review.
    s.draft(&["text", "2", "**question:** Why retry at all?"]);
    let changed = s.submit(&["--expect", &confirmed]);
    assert_eq!(code(&changed), Some(13), "{}", err(&changed));
    for text in ["the drafts changed", "--print"] {
        assert!(err(&changed).contains(text));
    }
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit.json").exists());
    // The file still holds the request the confirmation showed.
    let text = fs::read(s.run.join("submit-request.json")).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&text)), confirmed);
    let again = s.shown(&[]);
    assert_ne!(again, confirmed);
    assert_eq!(code(&s.submit(&["--expect", &again])), Some(0));
    assert_eq!(
        s.posted()[0]["comments"][0]["body"],
        format!("{VETTED}**question:** Why retry at all?")
    );
}

#[test]
fn expect_from_a_shell_posts_nothing() {
    let s = Submit::new();
    s.draft(&["include", "2"]);
    let confirmed = s.shown(&[]);
    // An agent the user started in a terminal carries no marker, so it could print the request and
    // pass its fingerprint back itself; this test, not Prompting Time, is the parent here.
    let shell =
        s.w.command(&["submit", RUN_ID, "--expect", &confirmed])
            .env_remove(prompting_time_plugin::confirm::TEST_CONFIRM_VAR)
            .output_locked()
            .unwrap();
    assert_eq!(code(&shell), Some(1), "{}", err(&shell));
    assert!(
        err(&shell).contains("only Prompting Time's confirmation runs this; nothing ran"),
        "{}",
        err(&shell)
    );
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit.json").exists());
    // The request it refused is still the one Prompting Time's confirmation posts.
    assert_eq!(code(&s.submit(&["--expect", &confirmed])), Some(0));
    assert_eq!(s.posted().len(), 1);
}

#[test]
fn a_review_posts_once() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    assert_eq!(code(&s.submit(&[])), Some(0));
    for flags in [&[][..], &["--print"]] {
        let again = s.submit(flags);
        assert_eq!(code(&again), Some(1));
        assert!(err(&again).contains("already submitted"));
    }
    assert_eq!(s.posted().len(), 1);
    // A change now would not reach GitHub.
    let out = s.w.run(&["draft", RUN_ID, "include", "2"]);
    assert_eq!(code(&out), Some(1));
    assert!(err(&out).contains("already submitted"));
}

#[test]
fn a_submit_that_did_not_finish_blocks_the_next() {
    // A submit stopped while gh posted leaves submit.json saying posting, and the review may be on GitHub.
    let s = Submit::new();
    s.draft(&["include", "1"]);
    fs::write(
        s.run.join("submit.json"),
        r#"{"status": "posting", "request": {}}"#,
    )
    .unwrap();
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(1));
    assert!(err(&result).contains("did not finish"));
    assert!(s.posted().is_empty());
}

#[test]
fn a_submit_json_that_cannot_be_read_blocks_the_next() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    for text in ["", r#"{"status": "post"#, "[]"] {
        fs::write(s.run.join("submit.json"), text).unwrap();
        let result = s.submit(&[]);
        assert_eq!(
            (code(&result), out(&result), err(&result)),
            (
                Some(1),
                String::new(),
                format!(
                    "whooper-submit: {} has a submit.json that cannot be read, so its review may be on GitHub; check the PR, then delete submit.json to submit again\n",
                    fs::canonicalize(&s.run).unwrap().display()
                )
            )
        );
    }
    assert!(s.posted().is_empty());
    assert!(s.gh_calls().is_empty());
}

#[test]
fn a_submit_that_finds_another_claimed_the_run_meanwhile_posts_nothing() {
    // Another submit claims the run after this one checked it, while this one reads the PR's head.
    let s = Submit::new();
    s.draft(&["include", "1"]);
    let claim = r#"{"status": "posting", "request": {}}"#;
    fs::write(
        s.w.fakes.join("on-head"),
        format!(
            "printf '%s' '{claim}' > '{}'",
            s.run.join("submit.json").display()
        ),
    )
    .unwrap();
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(1));
    assert!(
        err(&result).contains("is posting or did not finish"),
        "{}",
        err(&result)
    );
    assert_eq!(
        fs::read_to_string(s.run.join("submit.json")).unwrap(),
        claim
    );
    assert!(s.posted().is_empty());
    assert_eq!(
        s.files(),
        [
            "diff.patch",
            "drafts.json",
            "findings.json",
            "run.json",
            "submit.json"
        ]
    );
}

#[test]
fn of_two_submits_at_once_only_one_posts() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    let one = s.w.command(&["submit", RUN_ID]).spawn_locked().unwrap();
    let two = s.w.command(&["submit", RUN_ID]).spawn_locked().unwrap();
    let ended = [
        one.wait_with_output().unwrap(),
        two.wait_with_output().unwrap(),
    ];
    let codes: Vec<Option<i32>> = ended.iter().map(|o| o.status.code()).collect();
    assert!(codes.contains(&Some(0)), "{codes:?}");
    assert_eq!(s.posted().len(), 1);
    assert_eq!(read_json(&s.run.join("submit.json"))["status"], "posted");
}

#[test]
fn a_review_github_refuses_can_be_submitted_again() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    fs::write(s.w.fakes.join("refuse"), "").unwrap();
    let refused = s.submit(&[]);
    assert_eq!(code(&refused), Some(1));
    assert!(err(&refused).contains("Line could not be resolved"));
    assert!(!s.run.join("submit.json").exists());
    fs::remove_file(s.w.fakes.join("refuse")).unwrap();
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(s.posted().len(), 1);
}

#[test]
fn a_review_without_comments_posts_its_message() {
    for (verdict, findings, message, event) in [
        ("approve_once_ci_passes", vec![], "lgtm", "APPROVE"),
        (
            "look_first",
            vec![bug(), question(), nit()],
            "Thanks, nothing from me.",
            "COMMENT",
        ),
    ] {
        let s = Submit::new();
        s.write_findings(verdict, findings, "");
        // The comment review's findings start included; the user leaves them out.
        if event == "COMMENT" {
            for id in ["1", "2", "3"] {
                s.draft(&["leave-out", id]);
            }
        }
        s.draft(&["message", message]);
        let result = s.submit(&[]);
        assert_eq!(code(&result), Some(0), "{}", err(&result));
        assert_eq!(
            s.posted(),
            [json!({"commit_id": "h1", "event": event, "body": message, "comments": []})]
        );
    }
}

#[test]
fn a_comment_without_comments_or_a_message_has_nothing_to_submit() {
    for message in [None, Some(" \n")] {
        let s = Submit::new();
        s.leave_all_out();
        if let Some(message) = message {
            s.draft(&["message", message]);
        } else {
            s.draft(&["comment"]);
        }
        for flags in [&[][..], &["--print"]] {
            let refused = s.submit(flags);
            assert_eq!(code(&refused), Some(1), "{}", err(&refused));
            assert!(err(&refused).contains("nothing to submit"));
        }
        assert!(s.posted().is_empty());
        assert_eq!(
            s.files(),
            ["diff.patch", "drafts.json", "findings.json", "run.json"]
        );
    }
}

#[test]
fn print_shows_a_review_of_only_a_message_and_its_fingerprint() {
    let s = Submit::new();
    s.leave_all_out();
    s.draft(&["message", "Thanks, nothing from me."]);
    let confirmed = s.shown(&[]);
    let request = json!({"commit_id": "h1", "event": "COMMENT", "body": "Thanks, nothing from me.", "comments": []});
    let text = fs::read(s.run.join("submit-request.json")).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&text).unwrap(), request);
    assert_eq!(format!("{:x}", Sha256::digest(&text)), confirmed);
    assert!(s.posted().is_empty());
    assert_eq!(code(&s.submit(&["--expect", &confirmed])), Some(0));
    assert_eq!(s.posted(), [request]);
}

#[test]
fn a_comment_outside_the_diff_stops_the_review_before_it_reads_github() {
    // GitHub takes an inline comment only on a line inside a hunk of the PR's diff, and refuses the
    // whole review for one comment elsewhere.
    let s = Submit::new();
    let outside = finding(
        json!({"id": "5", "kind": "question", "path": "services/orders/internal/api/client.go",
        "line": 12, "title": "Does the gateway retry too?", "draft": "**question:** Does the gateway retry this call too?"}),
    );
    let mut nit_9 = nit();
    nit_9["line"] = json!(9);
    s.write_findings("look_first", vec![bug(), question(), nit_9, outside], "");
    s.draft(&["leave-out", "2"]);
    for id in ["3", "5"] {
        s.draft(&["include", id]);
    }
    for flags in [&[][..], &["--print"]] {
        let refused = s.submit(flags);
        assert_eq!(code(&refused), Some(14), "{}", err(&refused));
        assert_eq!(
            listed(&refused),
            [
                "finding 3: Old flag name (services/orders/README.md:9)",
                "finding 5: Does the gateway retry too? (services/orders/internal/api/client.go:12)"
            ]
        );
        assert!(err(&refused).contains("bin/whooper draft"));
    }
    // It refused before any call to GitHub, even the one that reads the PR's head.
    assert!(s.gh_calls().is_empty());
    assert!(s.posted().is_empty());
    assert_eq!(
        s.files(),
        ["diff.patch", "drafts.json", "findings.json", "run.json"]
    );
    // A comment outside the diff that the review leaves out stops nothing.
    for id in ["3", "5"] {
        s.draft(&["leave-out", id]);
    }
    assert_eq!(code(&s.submit(&[])), Some(0));
    let lines: Vec<Value> = s.posted()[0]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["line"].clone())
        .collect();
    assert_eq!(lines, [json!(88)]);
}

#[test]
fn a_safe_run_starts_as_an_approval_of_its_nits_and_posts_it() {
    let s = Submit::new();
    s.write_findings("approve_once_ci_passes", vec![nit(), other_nit()], "");
    assert_eq!(
        s.draft(&[]),
        json!({"event": "APPROVE", "message": "", "findings": {"3": {"included": true}, "4": {"included": true}}})
    );
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(
        s.posted(),
        [
            json!({"commit_id": "h1", "event": "APPROVE", "body": "Pre-approving to unblock", "comments": [
                nit_comment(),
                {"path": "services/orders/internal/api/orders.go", "line": 95, "side": "RIGHT",
                 "body": format!("{VETTED}**nit:** `count` is never read.")},
            ]})
        ]
    ); // A safe run approves whatever CI reports: submit reads only the PR's head before it posts.
    let calls = s.gh_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0],
        "api repos/example-org/example-repo/pulls/12 --jq .head.sha"
    );
    assert!(
        calls[1].starts_with(
            "api --method POST repos/example-org/example-repo/pulls/12/reviews --input "
        )
    );
}

#[test]
fn a_safe_runs_finding_outside_the_diff_starts_left_out_and_show_names_it() {
    // GitHub refuses a whole review for one comment outside the diff, so the approval a safe run starts
    // as leaves that finding out, and posts.
    let s = Submit::new();
    let mut outside = other_nit();
    outside["path"] = json!("services/orders/internal/api/client.go");
    outside["line"] = json!(12);
    s.write_findings("approve_once_ci_passes", vec![nit(), outside], "");
    assert_eq!(
        s.draft(&[]),
        json!({"event": "APPROVE", "message": "", "findings": {"3": {"included": true}}})
    );
    let shown: Value = serde_json::from_str(&s.w.ok(&["show", RUN_ID])).unwrap();
    let in_diff: Vec<(Value, Value)> = shown["findings"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["id"].clone(), f["in_diff"].clone()))
        .collect();
    assert_eq!(
        in_diff,
        [(json!("3"), json!(true)), (json!("4"), json!(false))]
    );
    assert_eq!(shown["drafts"], s.draft(&[]));
    let submitted = s.submit(&[]);
    assert_eq!(code(&submitted), Some(0), "{}", err(&submitted));
    assert_eq!(
        s.posted(),
        [
            json!({"commit_id": "h1", "event": "APPROVE", "body": "Pre-approving to unblock", "comments": [nit_comment()]})
        ]
    );
}

#[test]
fn any_other_run_starts_as_a_comment_with_its_findings_on_diff_lines_included() {
    let s = Submit::new();
    for (verdict, findings, included) in [
        ("look_first", vec![nit()], json!({"3": {"included": true}})),
        (
            "approve_once_ci_passes",
            vec![nit(), question()],
            json!({"3": {"included": true}, "2": {"included": true}}),
        ),
    ] {
        s.write_findings(verdict, findings, "");
        assert_eq!(
            s.draft(&[]),
            json!({"event": "COMMENT", "message": "", "findings": included})
        );
    }
    // It posts them as a comment, with no decision to approve.
    assert_eq!(code(&s.submit(&[])), Some(0));
    let [request] = &s.posted()[..] else { panic!() };
    assert_eq!(request["event"], "COMMENT");
    assert_eq!(request["comments"].as_array().unwrap().len(), 2);
}

#[test]
fn a_run_not_safe_to_approve_starts_with_its_findings_outside_the_diff_left_out() {
    // GitHub refuses a whole review for one comment outside the diff, so the comment a run that is
    // not safe starts as leaves that finding out, and posts the rest.
    let s = Submit::new();
    let mut outside = question();
    outside["path"] = json!("services/orders/internal/api/client.go");
    outside["line"] = json!(12);
    s.write_findings("look_first", vec![bug(), outside, nit()], "");
    assert_eq!(
        s.draft(&[]),
        json!({"event": "COMMENT", "message": "", "findings": {"1": {"included": true}, "3": {"included": true}}})
    );
    assert!(!s.run.join("drafts.json").exists());
    let submitted = s.submit(&[]);
    assert_eq!(code(&submitted), Some(0), "{}", err(&submitted));
    let lines: Vec<Value> = s.posted()[0]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["line"].clone())
        .collect();
    assert_eq!(lines, [json!(88), json!(3)]);
}

#[test]
fn saved_drafts_keep_what_the_user_chose() {
    // Drafts saved before the run's first drafts included its comments keep every comment left out.
    let s = Submit::new();
    s.leave_all_out();
    assert_eq!(
        s.draft(&[]),
        json!({"event": "COMMENT", "message": "", "findings": {}})
    );
}

#[test]
fn approving_a_run_that_is_not_safe_waits_for_the_users_decision() {
    for (verdict, findings, reasons) in [
        (
            "look_first",
            vec![nit()],
            vec!["the run's verdict is look_first: The question needs the author's answer."],
        ),
        (
            "approve_once_ci_passes",
            vec![bug(), nit(), question()],
            vec![
                "finding 1 is a caller_visible_bug: Bad JSON now returns 500 (services/orders/internal/api/orders.go:88)",
                "finding 2 is a question: Why retry twice? (services/orders/internal/api/orders.go:40)",
            ],
        ),
    ] {
        let s = Submit::new();
        s.write_findings(verdict, findings, "");
        s.draft(&["approve"]);
        for flags in [&[][..], &["--print"]] {
            let refused = s.submit(flags);
            assert_eq!(code(&refused), Some(11), "{}", err(&refused));
            assert_eq!(listed(&refused), reasons);
            // Prompting Time's confirmation shows this; it names the page's buttons and the flag.
            assert!(err(&refused).contains("press Approve anyway or Post as comment"));
            assert!(err(&refused).contains("--approve-anyway"));
        }
        assert!(s.posted().is_empty());
        assert!(!s.run.join("submit-request.json").exists());
        // The page's Approve anyway: Prompting Time previews with --print, then runs with the
        // fingerprint the preview printed.
        let fingerprint = s.shown(&["--approve-anyway"]);
        assert!(s.posted().is_empty());
        let approved = s.submit(&["--approve-anyway", "--expect", &fingerprint]);
        assert_eq!(code(&approved), Some(0), "{}", err(&approved));
        assert_eq!(s.posted()[0]["event"], "APPROVE");
    }
}

#[test]
fn a_review_that_only_comments_needs_no_decision() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(s.posted()[0]["event"], "COMMENT");
}

#[test]
fn a_skipped_or_failed_review_is_not_safe_to_approve_whatever_its_verdict() {
    let skipped = "The PR changes 40 files across four services.";
    let failed = "the review run passed its 45-minute limit";
    // An approval with comments and no message says it pre-approves.
    for (findings, skip_reason, failure, reason, posted) in [
        (
            vec![],
            skipped,
            None,
            format!("the review was skipped: {skipped}"),
            json!({"commit_id": "h1", "event": "APPROVE", "body": "", "comments": []}),
        ),
        (
            vec![nit()],
            "",
            Some(failed),
            format!("the review failed: {failed}"),
            json!({"commit_id": "h1", "event": "APPROVE", "body": "Pre-approving to unblock", "comments": [nit_comment()]}),
        ),
    ] {
        let s = Submit::new();
        // Each finding sits on a line of the diff, so it starts included.
        let ids: serde_json::Map<String, Value> = findings
            .iter()
            .map(|f| {
                (
                    f["id"].as_str().unwrap().to_string(),
                    json!({"included": true}),
                )
            })
            .collect();
        s.write_findings("approve_once_ci_passes", findings, skip_reason);
        if let Some(failure) = failure {
            fs::write(s.run.join("failure.txt"), format!("{failure}\n")).unwrap();
        }
        assert_eq!(
            s.draft(&[]),
            json!({"event": "COMMENT", "message": "", "findings": ids})
        );
        s.draft(&["approve"]);
        for flags in [&[][..], &["--print"]] {
            let refused = s.submit(flags);
            assert_eq!(code(&refused), Some(11), "{}", err(&refused));
            assert_eq!(listed(&refused), std::slice::from_ref(&reason));
            assert!(err(&refused).contains("--approve-anyway"));
        }
        assert!(s.posted().is_empty());
        assert_eq!(code(&s.submit(&["--approve-anyway"])), Some(0));
        assert_eq!(s.posted(), [posted]);
    }
    // Only an approval waits for the user's look: a failed review's comments post as they are.
    let s = Submit::new();
    s.write_findings("approve_once_ci_passes", vec![nit()], "");
    fs::write(s.run.join("failure.txt"), format!("{failed}\n")).unwrap();
    s.draft(&["include", "3"]);
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(s.posted()[0]["event"], "COMMENT");
}

#[test]
fn a_review_still_running_cannot_be_submitted() {
    // A Devin review writes findings.json itself and may change it until it ends.
    let s = Submit::new();
    s.write_findings("approve_once_ci_passes", vec![nit()], "");
    let (lock, mut holder) = s.hold();
    for drafts in [
        None,
        Some(json!({"event": "COMMENT", "message": "", "findings": {"3": {"included": true}}})),
    ] {
        if let Some(drafts) = drafts {
            fs::write(s.run.join("drafts.json"), drafts.to_string()).unwrap();
        }
        for flags in [&[][..], &["--print"], &["--approve-anyway"]] {
            let refused = s.submit(flags);
            assert_eq!(
                (code(&refused), out(&refused), err(&refused)),
                (
                    Some(1),
                    String::new(),
                    "whooper-submit: the review is still running; submit it once it ends\n".into()
                )
            );
        }
    }
    assert!(s.posted().is_empty());
    assert_eq!(
        s.files(),
        ["diff.patch", "drafts.json", "findings.json", "run.json"]
    );
    // whooper review deletes the lock when the review ends.
    holder.kill().unwrap();
    holder.wait().unwrap();
    fs::remove_dir_all(lock).unwrap();
    assert_eq!(code(&s.submit(&[])), Some(0));
    assert_eq!(s.posted()[0]["event"], "COMMENT");
}

#[test]
fn status_and_show_call_a_run_safe_to_approve_exactly_when_submit_approves_it_without_approve_anyway()
 {
    let why = "The PR changes 40 files across four services.";
    type Case<'a> = (&'a str, &'a str, Vec<Value>, &'a str, Option<i32>, bool);
    let cases: Vec<Case> = vec![
        (
            "only nits",
            "approve_once_ci_passes",
            vec![nit(), other_nit()],
            "",
            Some(0),
            true,
        ),
        (
            "no finding",
            "approve_once_ci_passes",
            vec![],
            "",
            Some(0),
            true,
        ),
        (
            "the verdict is look_first",
            "look_first",
            vec![nit()],
            "",
            Some(11),
            false,
        ),
        (
            "a finding that is not a nit",
            "approve_once_ci_passes",
            vec![nit(), question()],
            "",
            Some(11),
            false,
        ),
        (
            "the review skipped the PR",
            "approve_once_ci_passes",
            vec![],
            why,
            Some(11),
            false,
        ),
        (
            "the review failed",
            "approve_once_ci_passes",
            vec![nit()],
            "",
            Some(11),
            false,
        ),
        (
            "the review still runs",
            "approve_once_ci_passes",
            vec![nit()],
            "",
            Some(1),
            false,
        ),
    ];
    for (name, verdict, findings, skip_reason, exit, safe) in cases {
        let s = Submit::new();
        s.write_findings(verdict, findings, skip_reason);
        let mut held = None;
        if name == "the review failed" {
            fs::write(
                s.run.join("failure.txt"),
                "the review run passed its 45-minute limit\n",
            )
            .unwrap();
        }
        if name == "the review still runs" {
            held = Some(s.hold());
        }
        s.draft(&["approve"]);
        // --print runs every check submit runs before it posts, and posts nothing.
        let submitted = s.submit(&["--print"]);
        let status = s.w.status();
        let shown: Value = serde_json::from_str(&s.w.ok(&["show", RUN_ID])).unwrap();
        if let Some((_, mut holder)) = held {
            holder.kill().unwrap();
            holder.wait().unwrap();
        }
        assert_eq!(
            (
                code(&submitted),
                status["reviews"][0]["safe_to_approve"].clone(),
                shown["safe_to_approve"].clone()
            ),
            (exit, json!(safe), json!(safe)),
            "{name}"
        );
    }
}

#[test]
fn an_approval_without_a_message_says_pre_approving_only_when_it_comments() {
    let s = Submit::new();
    s.write_findings("approve_once_ci_passes", vec![nit(), other_nit()], "");
    for (changes, message) in [
        (vec![], "Pre-approving to unblock"),
        (vec![vec!["leave-out", "3"], vec!["leave-out", "4"]], ""),
        (
            vec![vec!["message", "Thanks, looks good."]],
            "Thanks, looks good.",
        ),
        (
            vec![
                vec!["leave-out", "3"],
                vec!["leave-out", "4"],
                vec!["message", "LGTM"],
            ],
            "LGTM",
        ),
        (vec![vec!["comment"]], ""),
    ] {
        let _ = fs::remove_file(s.run.join("drafts.json"));
        for change in changes {
            s.draft(&change);
        }
        s.shown(&[]);
        assert_eq!(s.request()["body"], message);
    }
}

#[test]
fn draft_records_each_choice_and_prints_the_drafts() {
    let s = Submit::new();
    // The run is not safe to approve, so before any change it only comments, with each finding on a
    // line of the diff included.
    assert_eq!(
        s.draft(&[]),
        json!({"event": "COMMENT", "message": "", "findings": {
            "1": {"included": true}, "2": {"included": true}, "3": {"included": true}}})
    );
    assert!(!s.run.join("drafts.json").exists());
    assert_eq!(
        s.draft(&["text", "2", "**question:** Why retry?"])["findings"],
        json!({"1": {"included": true}, "2": {"included": true, "text": "**question:** Why retry?"}, "3": {"included": true}})
    );
    let mut drafts = Value::Null;
    for change in [
        &["include", "2"][..],
        &["include", "3"],
        &["leave-out", "3"],
        &["approve"],
        &["message", "Pre-approving to unblock"],
    ] {
        drafts = s.draft(change);
    }
    assert_eq!(
        drafts,
        json!({"event": "APPROVE", "message": "Pre-approving to unblock", "findings": {
            "1": {"included": true}, "2": {"included": true, "text": "**question:** Why retry?"},
            "3": {"included": false}}})
    );
    let mut commented = drafts.clone();
    commented["event"] = json!("COMMENT");
    assert_eq!(s.draft(&["comment"]), commented);
    // Each change went to a temporary file renamed into place, so only drafts.json is new.
    assert_eq!(read_json(&s.run.join("drafts.json")), commented);
    assert_eq!(
        s.files(),
        ["diff.patch", "drafts.json", "findings.json", "run.json"]
    );
}

#[test]
fn two_changes_to_the_drafts_at_once_both_stay() {
    // Prompting Time's page includes finding 2 while Whooper's agent sets the message.
    for _ in 0..5 {
        let s = Submit::new();
        s.leave_all_out();
        let page =
            s.w.command(&["draft", RUN_ID, "include", "2"])
                .spawn_locked()
                .unwrap();
        let agent =
            s.w.command(&["draft", RUN_ID, "message", "Thanks!"])
                .spawn_locked()
                .unwrap();
        assert!(page.wait_with_output().unwrap().status.success());
        assert!(agent.wait_with_output().unwrap().status.success());
        assert_eq!(
            s.draft(&[]),
            json!({"event": "COMMENT", "message": "Thanks!", "findings": {"2": {"included": true}}})
        );
    }
}

#[test]
fn draft_refuses_a_change_it_cannot_record() {
    let s = Submit::new();
    for (change, why) in [
        (&["include", "9"][..], "no finding 9"),
        (&["text", "1", " \n"], "empty"),
        (&["reject", "1"], "usage"),
        (&["text", "1"], "usage"),
    ] {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        let out = s.w.run(&args);
        assert_eq!(code(&out), Some(1));
        assert!(err(&out).contains(why), "{change:?}: {}", err(&out));
    }
    assert!(!s.run.join("drafts.json").exists());
    assert!(err(&s.w.run(&["draft"])).contains("usage"));
    let missing = s.w.run(&["draft", "20310101T000000Z-1"]);
    assert_eq!(code(&missing), Some(1));
    assert!(err(&missing).contains("no run 20310101T000000Z-1"));
}

#[test]
fn a_review_that_did_not_finish_has_no_drafts_and_cannot_be_submitted() {
    let s = Submit::new();
    let no_title = {
        let mut f = bug();
        f.as_object_mut().unwrap().remove("title");
        json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first", "reason": "Ran no probe."},
               "findings": [f]})
    };
    let cases: Vec<(Option<String>, String)> = vec![
        (
            None,
            "has no findings.json, so its review did not finish".into(),
        ),
        (
            Some(String::new()),
            format!("{UNFIT}EOF while parsing a value at line 1 column 0"),
        ),
        (
            Some(r#"{"status": "revi"#.into()),
            format!("{UNFIT}EOF while parsing a string at line 1 column 16"),
        ),
        (
            Some("{}".into()),
            format!("{UNFIT}findings.json lacks status, skip_reason, approval, findings"),
        ),
        (
            Some(json!({"findings": [bug()]}).to_string()),
            format!("{UNFIT}findings.json lacks status, skip_reason, approval"),
        ),
        (
            Some(no_title.to_string()),
            format!("{UNFIT}findings.json.findings[0] lacks title"),
        ),
    ];
    let resolved = fs::canonicalize(&s.run).unwrap();
    for (content, why) in cases {
        match &content {
            None => {
                let _ = fs::remove_file(s.run.join("findings.json"));
            }
            Some(text) => fs::write(s.run.join("findings.json"), text).unwrap(),
        }
        for (args, command, run) in [
            (vec!["draft", RUN_ID], "draft", &s.run),
            (vec!["draft", RUN_ID, "approve"], "draft", &s.run),
            (vec!["submit", RUN_ID], "submit", &resolved),
        ] {
            let out = s.w.run(&args);
            assert_eq!(
                (code(&out), err(&out)),
                (
                    Some(1),
                    format!("whooper-{command}: {} {why}\n", run.display())
                ),
                "{args:?}"
            );
        }
    }
    assert_eq!(s.files(), ["diff.patch", "findings.json", "run.json"]);
    assert!(s.gh_calls().is_empty());
}

#[test]
fn submit_refuses_a_run_json_it_cannot_read() {
    // run.json that is empty or cut short, as a review stopped while writing it leaves.
    let s = Submit::new();
    for content in ["", r#"{"repo": "example-org/exa"#] {
        fs::write(s.run.join("run.json"), content).unwrap();
        let result = s.submit(&[]);
        assert_eq!(
            (code(&result), out(&result), err(&result)),
            (
                Some(1),
                String::new(),
                format!(
                    "whooper-submit: cannot read {}\n",
                    s.run.join("run.json").display()
                )
            )
        );
    }
    assert!(s.posted().is_empty());
}

#[test]
fn a_comment_added_on_a_diff_line_is_drafted_and_posts_as_written_without_the_vetted_marker() {
    let s = Submit::new();
    s.leave_all_out();
    let orders = "services/orders/internal/api/orders.go";
    let drafts = s.draft(&["add", orders, "RIGHT", "42", "Why sleep here?"]);
    assert_eq!(
        drafts["comments"],
        json!([{"id": "you-1", "path": orders, "line": 42, "side": "RIGHT", "text": "Why sleep here?", "origin": "user"}])
    );
    assert_eq!(drafts["findings"], json!({"you-1": {"included": true}}));
    s.draft(&[
        "add",
        "services/orders/README.md",
        "LEFT",
        "2",
        "Keep this line?",
    ]);
    s.draft(&["leave-out", "you-2"]);
    s.draft(&["text", "you-1", "Why sleep 2 s here?"]);
    s.draft(&["include", "3"]);
    s.draft(&["include", "2"]);
    s.draft(&["text", "2", "**question:** Why retry at all?"]);
    s.draft(&["message", "> the retry loop\n\nI wrote this part myself."]);
    // Whooper's findings, the user's edit of one too, keep the marker; the user's own comment and
    // message post as written. The confirmation's request is exactly what posts.
    s.shown(&[]);
    let shown = s.request();
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    let posted = &s.posted()[0];
    assert_eq!(posted, &shown);
    let bodies: Vec<&str> = posted["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies.len(), 3, "{bodies:?}");
    assert!(
        bodies[0].starts_with(VETTED) && bodies[1].starts_with(VETTED),
        "{bodies:?}"
    );
    assert_eq!(
        bodies[0],
        format!("{VETTED}**question:** Why retry at all?")
    );
    assert_eq!(
        posted["comments"][2],
        json!({"path": orders, "line": 42, "side": "RIGHT", "body": "Why sleep 2 s here?"})
    );
    assert_eq!(
        posted["body"],
        "> the retry loop\n\nI wrote this part myself."
    );
}

/// Saves asks/<n>.json in the run, as whooper ask --json does for an answered question.
/// The ids of two Ask conversations of the run, as its chats.json lists them.
const CHATS: [&str; 2] = [
    "0123456789abcdef0123456789abcdef",
    "fedcba9876543210fedcba9876543210",
];

fn list_chats(s: &Submit) {
    let listed: Vec<Value> = CHATS
        .iter()
        .map(|id| json!({"id": id, "started_at": "2031-07-27T02:00:00Z"}))
        .collect();
    fs::write(s.run.join("chats.json"), json!(listed).to_string()).unwrap();
}

fn bodies(posted: &Value) -> Vec<String> {
    posted["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn an_answer_added_from_a_chat_posts_with_the_vetted_marker_even_edited_and_the_users_own_without()
{
    let s = Submit::new();
    s.leave_all_out();
    list_chats(&s);
    let orders = "services/orders/internal/api/orders.go";
    s.draft(&["add", orders, "RIGHT", "40", "Why sleep here?"]);
    // --from-chat may stand anywhere after add.
    s.draft(&[
        "add",
        orders,
        "RIGHT",
        "41",
        "The loop retries 3 times.",
        "--from-chat",
        CHATS[0],
    ]);
    let drafts = s.draft(&[
        "add",
        "--from-chat",
        CHATS[1],
        orders,
        "LEFT",
        "42",
        "It sleeps to back off.",
    ]);
    assert_eq!(
        drafts["comments"],
        json!([
            {"id": "you-1", "path": orders, "line": 40, "side": "RIGHT", "text": "Why sleep here?", "origin": "user"},
            {"id": "you-2", "path": orders, "line": 41, "side": "RIGHT", "text": "The loop retries 3 times.", "origin": "ask", "chat": CHATS[0]},
            {"id": "you-3", "path": orders, "line": 42, "side": "LEFT", "text": "It sleeps to back off.", "origin": "ask", "chat": CHATS[1]},
        ])
    );
    s.draft(&["text", "you-3", "It sleeps 2 s to back off."]);
    s.shown(&[]);
    let shown = s.request();
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    let posted = &s.posted()[0];
    assert_eq!(posted, &shown);
    assert_eq!(
        bodies(posted),
        [
            "Why sleep here?".to_string(),
            format!("{VETTED}The loop retries 3 times."),
            format!("{VETTED}It sleeps 2 s to back off."),
        ]
    );
}

/// Writes overview.json in the run with place p1 on orders.go's lines 40–42, which suggests a
/// comment, and place p2, which suggests none.
fn write_overview_with_a_suggestion(s: &Submit) {
    let place = |id: &str| {
        json!({"id": id, "title": "Bad JSON returns 500", "does": "d", "risk": "r", "check": "c",
            "evidence": {"kind": "read", "detail": "Read Create."},
            "path": "services/orders/internal/api/orders.go", "start_line": 40, "end_line": 42})
    };
    let mut p1 = place("p1");
    p1["suggested_comment"] = json!({"body": "**question:** Could this return 400?", "line": 41});
    let overview = json!({"verdict_reason": "v", "places": [p1, place("p2")],
        "layers": [], "flow": null, "checked": [], "not_checked": []});
    fs::write(s.run.join("overview.json"), overview.to_string()).unwrap();
}

#[test]
fn a_places_suggested_comment_added_as_a_draft_posts_with_the_vetted_marker_and_a_dismissal_is_kept()
 {
    let s = Submit::new();
    s.leave_all_out();
    write_overview_with_a_suggestion(&s);
    let orders = "services/orders/internal/api/orders.go";
    let text = "**question:** Could this return 400?";
    let drafts = s.draft(&["add", orders, "RIGHT", "41", text, "--from-place", "p1"]);
    assert_eq!(
        drafts["comments"],
        json!([{"id": "you-1", "path": orders, "line": 41, "side": "RIGHT", "text": text, "origin": "place", "place": "p1"}])
    );
    s.draft(&["dismiss", "p1"]);
    let drafts = s.draft(&["dismiss", "p1"]);
    assert_eq!(drafts["dismissed"], json!(["p1"]));
    for (change, why) in [
        (
            &["add", orders, "RIGHT", "40", "x", "--from-place", "p2"][..],
            "no place p2 with a suggested comment",
        ),
        (
            &["add", orders, "RIGHT", "40", "x", "--from-place", "p9"],
            "no place p9 with a suggested comment",
        ),
        (&["dismiss", "p2"], "no place p2 with a suggested comment"),
        (
            &[
                "add",
                orders,
                "RIGHT",
                "40",
                "x",
                "--from-place",
                "p1",
                "--from-chat",
                CHATS[0],
            ],
            "usage",
        ),
        (&["dismiss"], "usage"),
    ] {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        let out = s.w.run(&args);
        assert_eq!(code(&out), Some(1), "{change:?}");
        assert!(err(&out).contains(why), "{change:?}: {}", err(&out));
    }
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(bodies(&s.posted()[0]), [format!("{VETTED}{text}")]);
}

#[test]
fn a_comment_saved_before_comments_had_an_origin_posts_as_the_users() {
    let s = Submit::new();
    let orders = "services/orders/internal/api/orders.go";
    let drafts = json!({"event": "COMMENT", "message": "", "findings": {"you-1": {"included": true}},
        "comments": [{"id": "you-1", "path": orders, "line": 42, "side": "RIGHT", "text": "Why sleep here?"}]});
    fs::write(s.run.join("drafts.json"), drafts.to_string()).unwrap();
    s.draft(&["text", "you-1", "Why sleep 2 s here?"]);
    let result = s.submit(&[]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(bodies(&s.posted()[0]), ["Why sleep 2 s here?"]);
}

#[test]
fn draft_refuses_from_chat_without_a_chat_of_the_run() {
    let s = Submit::new();
    list_chats(&s);
    let orders = "services/orders/internal/api/orders.go";
    let other = "00000000000000000000000000000000";
    for (change, why) in [
        (
            &["add", orders, "RIGHT", "40", "x", "--from-chat", other][..],
            "no Ask conversation 00000000000000000000000000000000",
        ),
        (
            &["add", orders, "RIGHT", "40", "x", "--from-chat", "one"],
            "no Ask conversation one",
        ),
        (&["add", orders, "RIGHT", "40", "x", "--from-chat"], "usage"),
        (&["text", "1", "--from-chat", CHATS[0]], "usage"),
        // The old asks' flag is gone with them.
        (
            &["add", orders, "RIGHT", "40", "x", "--from-ask", "1"],
            "usage",
        ),
    ] {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        let out = s.w.run(&args);
        assert_eq!(code(&out), Some(1), "{change:?}");
        assert!(err(&out).contains(why), "{change:?}: {}", err(&out));
    }
    assert!(!s.run.join("drafts.json").exists());
}

#[test]
fn remove_deletes_an_added_comment_of_either_origin_and_nothing_else() {
    let s = Submit::new();
    s.leave_all_out();
    list_chats(&s);
    let orders = "services/orders/internal/api/orders.go";
    s.draft(&["include", "2"]);
    s.draft(&["add", orders, "RIGHT", "40", "Mine"]);
    s.draft(&[
        "add",
        orders,
        "RIGHT",
        "41",
        "It retries.",
        "--from-chat",
        CHATS[0],
    ]);
    s.draft(&["add", orders, "RIGHT", "42", "Mine too"]);
    let drafts = s.draft(&["remove", "you-2"]);
    let ids: Vec<&str> = drafts["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["you-1", "you-3"]);
    assert_eq!(
        drafts["findings"],
        json!({"2": {"included": true}, "you-1": {"included": true}, "you-3": {"included": true}})
    );
    let drafts = s.draft(&["remove", "you-1"]);
    assert_eq!(drafts["comments"].as_array().unwrap().len(), 1);
    assert_eq!(read_json(&s.run.join("drafts.json")), drafts);
    s.shown(&[]);
    let comments = s.request()["comments"].clone();
    assert_eq!(comments.as_array().unwrap().len(), 2, "{comments}");
    assert_eq!(comments[1]["body"], "Mine too");

    for (change, why) in [
        (&["remove", "2"][..], "is Whooper's finding"),
        (&["remove", "you-1"], "no added comment you-1"),
        (&["remove"], "usage"),
        (&["remove", "you-3", "extra"], "usage"),
    ] {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        let out = s.w.run(&args);
        assert_eq!(code(&out), Some(1), "{change:?}");
        assert!(err(&out).contains(why), "{change:?}: {}", err(&out));
    }
    assert_eq!(read_json(&s.run.join("drafts.json")), drafts);
}

#[test]
fn remove_refuses_a_review_that_was_submitted_or_is_posting() {
    let s = Submit::new();
    let orders = "services/orders/internal/api/orders.go";
    s.draft(&["add", orders, "RIGHT", "40", "Mine"]);
    for submit in [json!({"status": "posting"}), json!({"status": "posted"})] {
        fs::write(s.run.join("submit.json"), submit.to_string()).unwrap();
        let out = s.w.run(&["draft", RUN_ID, "remove", "you-1"]);
        assert_eq!(code(&out), Some(1));
        assert!(err(&out).contains("was already submitted"), "{}", err(&out));
    }
    assert_eq!(
        read_json(&s.run.join("drafts.json"))["comments"][0]["id"],
        "you-1"
    );
}

#[test]
fn draft_refuses_a_comment_it_cannot_place() {
    let s = Submit::new();
    let orders = "services/orders/internal/api/orders.go";
    for (change, why) in [
        (
            &["add", orders, "RIGHT", "200", "x"][..],
            "outside the PR's diff",
        ),
        (
            &["add", "other.go", "RIGHT", "40", "x"],
            "outside the PR's diff",
        ),
        (&["add", orders, "MIDDLE", "40", "x"], "not LEFT"),
        (&["add", orders, "RIGHT", "0", "x"], "not a line number"),
        (&["add", orders, "RIGHT", "forty", "x"], "not a line number"),
        (&["add", orders, "RIGHT", "40", " "], "text is empty"),
        (&["add", orders, "RIGHT", "40"], "usage"),
        (&["include", "you-1"], "no finding you-1"),
    ] {
        let mut args = vec!["draft", RUN_ID];
        args.extend(change);
        let out = s.w.run(&args);
        assert_eq!(code(&out), Some(1), "{change:?}");
        assert!(err(&out).contains(why), "{change:?}: {}", err(&out));
    }
    assert!(!s.run.join("drafts.json").exists());
}

/// A candidate the review left out: d1 a question on a line of the diff, d2 one with no label, and
/// d3 a nit, each with why the review left it out.
fn candidates() -> Vec<Value> {
    let orders = "services/orders/internal/api/orders.go";
    vec![
        json!({"id": "d1", "path": orders, "line": 41, "side": "RIGHT", "title": "Is the retry bounded?",
            "body": "**question:** Does the retry stop after three tries?", "reason": "The test at line 40 already covers this."}),
        json!({"id": "d2", "path": orders, "line": 50, "side": "RIGHT", "title": "Name the constant",
            "body": "`3` could be a named constant.", "reason": "The file names no other constant."}),
        json!({"id": "d3", "path": "services/orders/README.md", "side": "LEFT", "title": "Old wording",
            "body": "**nit:** Old wording.", "reason": "It's on no line of the diff."}),
    ]
}

impl Submit {
    /// Writes findings.json with these findings and the left-out candidates dropped.
    fn write_dropped(&self, verdict: &str, findings: Vec<Value>, dropped: Value) {
        let result = json!({"status": "reviewed", "skip_reason": "",
            "approval": {"verdict": verdict, "reason": reason(verdict)}, "findings": findings, "dropped": dropped});
        fs::write(self.run.join("findings.json"), result.to_string()).unwrap();
    }

    fn show(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap()
    }
}

#[test]
fn a_left_out_candidate_starts_left_out_and_posts_with_the_vetted_line_once_included() {
    let s = Submit::new();
    s.write_dropped("approve_once_ci_passes", vec![nit()], json!(candidates()));
    // The candidates start left out, and leave the safe run an approval of its nit.
    assert_eq!(
        s.draft(&[]),
        json!({"event": "APPROVE", "message": "", "findings": {"3": {"included": true}}})
    );
    s.shown(&[]);
    assert_eq!(s.request()["comments"], json!([nit_comment()]));
    // As a comment, so including a suggestion leaves nothing to approve anyway.
    s.draft(&["comment"]);
    let before = s.shown(&[]);
    // Included, d2 posts with the vetted line and, lacking a label, as a suggestion; the fingerprint
    // names the new request.
    s.draft(&["include", "d2"]);
    let included = s.shown(&[]);
    assert_ne!(included, before);
    let d2 = json!({"path": "services/orders/internal/api/orders.go", "line": 50, "side": "RIGHT",
        "body": format!("{VETTED}**suggestion:** `3` could be a named constant.")});
    assert_eq!(s.request()["comments"], json!([nit_comment(), d2]));
    // Edited, it posts the user's text; left out again, the request is as before.
    s.draft(&["text", "d2", "**nit:** Name it `maxTries`."]);
    s.shown(&[]);
    assert_eq!(
        s.request()["comments"][1]["body"],
        format!("{VETTED}**nit:** Name it `maxTries`.")
    );
    s.draft(&["leave-out", "d2"]);
    assert_eq!(s.shown(&[]), before);
    // Discarded, it leaves the drafts, and no change can bring it back.
    let drafts = s.draft(&["remove", "d2"]);
    assert_eq!(drafts["discarded"], json!(["d2"]));
    assert!(drafts["findings"].get("d2").is_none());
    let again = s.w.run(&["draft", RUN_ID, "include", "d2"]);
    assert_eq!(code(&again), Some(1));
    assert!(err(&again).contains("no finding d2"), "{}", err(&again));
    // One on no line of the diff can't post: submit names it as it names a finding there.
    s.draft(&["include", "d3"]);
    let outside = s.submit(&["--print"]);
    assert_eq!(code(&outside), Some(14));
    assert_eq!(
        listed(&outside),
        ["finding d3: Old wording (services/orders/README.md)"]
    );
    assert_eq!(s.posted(), Vec::<Value>::new());
}

#[test]
fn an_included_candidate_counts_against_approving_as_a_finding_of_its_label_would() {
    let s = Submit::new();
    s.write_dropped("approve_once_ci_passes", vec![nit()], json!(candidates()));
    let safe = |s: &Submit| {
        let printed = s.submit(&["--print"]);
        let status = s.w.status()["reviews"][0]["safe_to_approve"].clone();
        let shown = s.show()["safe_to_approve"].clone();
        assert_eq!(status, shown);
        (code(&printed), status)
    };
    s.draft(&["approve"]);
    assert_eq!(safe(&s), (Some(0), json!(true)));
    // A nit, included, is no concern, as a nit finding is none.
    s.draft(&["include", "d3"]);
    s.draft(&["leave-out", "d3"]);
    s.draft(&["text", "d1", "**nit:** Bound the retry."]);
    s.draft(&["include", "d1"]);
    assert_eq!(safe(&s), (Some(0), json!(true)));
    // A question, or a comment with no label, which posts as a suggestion, is one.
    s.draft(&[
        "text",
        "d1",
        "**question:** Does the retry stop after three tries?",
    ]);
    let refused = s.submit(&["--print"]);
    assert_eq!(code(&refused), Some(11));
    assert_eq!(
        listed(&refused),
        [
            "left-out comment d1, which you included, is a question: Is the retry bounded? (services/orders/internal/api/orders.go:41)"
        ]
    );
    assert_eq!(safe(&s), (Some(11), json!(false)));
    s.draft(&["leave-out", "d1"]);
    s.draft(&["include", "d2"]);
    assert_eq!(safe(&s), (Some(11), json!(false)));
    s.draft(&["remove", "d2"]);
    assert_eq!(safe(&s), (Some(0), json!(true)));
}

#[test]
fn show_lists_the_candidates_whooper_keeps_and_why_it_skipped_each_other() {
    let s = Submit::new();
    let mut list = candidates();
    // A candidate with a finding's ID, one on line 0, and one with an extra field are skipped.
    list.push(json!({"id": "3", "path": "a.go", "side": "RIGHT", "title": "Taken", "body": "b", "reason": "r"}));
    list.push(json!({"id": "d5", "path": "a.go", "line": 0, "side": "RIGHT", "title": "Line 0", "body": "b", "reason": "r"}));
    list.push(json!({"id": "d6", "path": "a.go", "side": "RIGHT", "title": "Extra", "body": "b", "reason": "r", "kind": "nit"}));
    s.write_dropped("look_first", vec![nit()], json!(list));
    let shown = s.show();
    assert_eq!(shown["outcome"], "reviewed");
    let dropped = shown["findings"]["dropped"].as_array().unwrap();
    let kept: Vec<(&str, bool)> = dropped
        .iter()
        .map(|d| (d["id"].as_str().unwrap(), d["in_diff"] == true))
        .collect();
    assert_eq!(kept, [("d1", true), ("d2", true), ("d3", false)]);
    assert_eq!(
        shown["dropped_problems"],
        json!([
            {"action": "couldn't read", "item": "left-out comment", "at": "dropped[3]", "title": "Taken",
             "reason": "its ID 3 is taken by an earlier finding or comment"},
            {"action": "couldn't read", "item": "left-out comment", "at": "dropped[4]", "title": "Line 0",
             "reason": "dropped[4].line is below 1"},
            {"action": "couldn't read", "item": "left-out comment", "at": "dropped[5]", "title": "Extra",
             "reason": "dropped[5] has unexpected kind"},
        ])
    );
    // A dropped that is no list is one problem, and the review still reads as reviewed.
    s.write_dropped("look_first", vec![nit()], json!({"d1": "x"}));
    let shown = s.show();
    assert_eq!(shown["outcome"], "reviewed");
    assert_eq!(shown["findings"]["dropped"], json!([]));
    assert_eq!(
        shown["dropped_problems"][0]["reason"],
        "dropped is not a list"
    );
    // A review from before the list has neither.
    s.write_findings("look_first", vec![nit()], "");
    let shown = s.show();
    assert!(shown["findings"].get("dropped").is_none());
    assert_eq!(shown["dropped_problems"], json!([]));
}

/// Submit posts with the user's own login, as in their shell, never with the empty gh config of
/// agents' programs (src/agent/github.rs).
#[test]
fn a_submit_posts_with_the_users_login() {
    let s = Submit::new();
    let gh = fs::read_to_string(s.w.fakes.join("gh")).unwrap();
    s.w.fake(
        "gh",
        &gh.replacen(
            "#!/bin/bash --posix\n",
            "printf '%s|%s\\n' \"$GH_TOKEN\" \"$GH_CONFIG_DIR\" >> \"${0%/*}/gh-env\"\n",
            1,
        ),
    );
    s.draft(&["include", "1"]);
    let result =
        s.w.command(&["submit", RUN_ID])
            .env("GH_TOKEN", "user-full-token")
            .output_locked()
            .unwrap();
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(s.posted().len(), 1);
    let seen = fs::read_to_string(s.w.fakes.join("gh-env")).unwrap();
    assert!(
        !seen.is_empty() && seen.lines().all(|l| l == "user-full-token|"),
        "{seen}"
    );
}

/// GitHub refuses an approval of the user's own PR (422 "Can not approve your own pull request"), so
/// submit refuses one before it claims the run or posts, and says to post a comment instead, which
/// posts. whooper show says whether the user wrote the PR, so the page offers only Comment.
#[test]
fn an_approval_of_the_users_own_pr_is_refused_and_a_comment_posts() {
    let s = Submit::new();
    let own_pr = |author: Value| {
        fs::write(
            s.run.join("github.json"),
            json!({"pr": {"title": "Add retries", "author": author}}).to_string(),
        )
        .unwrap();
        let shown: Value = serde_json::from_str(&s.w.ok(&["show", RUN_ID])).unwrap();
        shown["own_pr"].clone()
    };
    assert_eq!(own_pr(Value::Null), false);
    assert_eq!(own_pr(json!("alice")), false);
    assert_eq!(own_pr(json!("sam-example")), true);
    s.draft(&["include", "1"]);
    s.draft(&["approve"]);
    for flags in [&["--print"][..], &["--approve-anyway"]] {
        let refused = s.submit(flags);
        assert_eq!(code(&refused), Some(1), "{}", err(&refused));
        assert!(
            err(&refused).contains(&format!("nothing pushed or posted: GitHub doesn't let you approve your own pull request, and sam-example wrote this one. Post the review as a comment instead: choose Comment on the review's page, or run bin/whooper draft {RUN_ID} comment.")),
            "{}",
            err(&refused)
        );
    }
    assert!(!s.run.join("submit.json").exists());
    assert!(!s.run.join("submit-request.json").exists());
    assert!(!s.gh_calls().iter().any(|c| c.contains("--method POST")));
    s.draft(&["comment"]);
    let posted = s.submit(&[]);
    assert_eq!(code(&posted), Some(0), "{}", err(&posted));
    assert_eq!(s.posted().len(), 1);
    assert_eq!(s.posted()[0]["event"], "COMMENT");
}

/// The submit.json a submit --with-fixes leaves when it pushed the fixes and GitHub then refused the
/// review: saying posting, with the request it would have posted at h1, the push's new head h2 and its
/// commit, and GitHub's answer. Returns the request.
fn stuck_at_posting(s: &Submit, event: &str) -> Value {
    let request = json!({"commit_id": "h1", "event": event, "body": "Pre-approving to unblock",
        "comments": [nit_comment()],
        "fixes": {"repo": "example-org/example-repo", "branch": "add-retries",
                  "commits": [{"comment": "1", "patch_sha256": "ab12"}], "if_refused": []}});
    let claim = json!({"status": "posting", "request": request,
        "fixes": {"head": "h2", "commits": [{"sha": "a1b2c3d", "subject": "Fix: Bad JSON", "comment": "1"}]},
        "error": "gh: Unprocessable Entity (HTTP 422)"});
    fs::write(s.run.join("submit.json"), claim.to_string()).unwrap();
    request
}

/// The review the stuck submit would have posted at the head its push made, as event.
fn at_pushed_head(event: &str) -> Value {
    json!({"commit_id": "h2", "event": event,
        "body": "Pre-approving to unblock\n\nPushed fixes:\n- a1b2c3d Fix: Bad JSON",
        "comments": [nit_comment()]})
}

fn shown_unposted(s: &Submit) -> Value {
    let shown: Value = serde_json::from_str(&s.w.ok(&["show", RUN_ID])).unwrap();
    shown["unposted"].clone()
}

#[test]
fn post_only_posts_the_saved_review_at_the_pushed_head_without_pushing() {
    let s = Submit::new();
    let request = stuck_at_posting(&s, "APPROVE");
    assert_ne!(shown_unposted(&s), Value::Null);
    let result = s.submit(&["--post-only"]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(s.posted(), [at_pushed_head("APPROVE")]);
    // It reads nothing from GitHub and posts only the review; the run has no clone to push from.
    let calls = s.gh_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].starts_with("api --method POST repos/example-org/example-repo/pulls/12/reviews "),
        "{calls:?}"
    );
    let response: Value = serde_json::from_str(RESPONSE).unwrap();
    assert_eq!(
        read_json(&s.run.join("submit.json")),
        json!({"status": "posted", "request": request, "response": response,
               "fixes": {"head": "h2", "commits": [{"sha": "a1b2c3d", "subject": "Fix: Bad JSON", "comment": "1"}]},
               "posted_after_fixes": true})
    );
    assert!(out(&result).contains(response["html_url"].as_str().unwrap()));
    assert_eq!(shown_unposted(&s), Value::Null);
    // It posts once.
    let again = s.submit(&["--post-only"]);
    assert_eq!(code(&again), Some(1));
    assert!(err(&again).contains("already submitted"), "{}", err(&again));
    assert_eq!(s.posted().len(), 1);
}

/// The stuck submit of the user's own PR, which GitHub refused to approve, posts as a comment, and
/// submit.json records the comment it posted.
#[test]
fn post_only_on_the_users_own_pr_posts_the_approval_as_a_comment() {
    let s = Submit::new();
    fs::write(
        s.run.join("github.json"),
        json!({"pr": {"title": "Add retries", "author": "sam-example"}}).to_string(),
    )
    .unwrap();
    let mut request = stuck_at_posting(&s, "APPROVE");
    let said = out(&s.submit(&["--post-only", "--print"]));
    assert!(
        said.contains("posts it as a comment, since GitHub doesn't let you approve your own pull request, and sam-example wrote this one"),
        "{said}"
    );
    assert_eq!(s.request(), at_pushed_head("COMMENT"));
    let result = s.submit(&["--post-only"]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(s.posted(), [at_pushed_head("COMMENT")]);
    request["event"] = json!("COMMENT");
    assert_eq!(read_json(&s.run.join("submit.json"))["request"], request);
}

#[test]
fn post_only_print_posts_nothing_and_expect_posts_only_the_review_it_showed() {
    let s = Submit::new();
    stuck_at_posting(&s, "COMMENT");
    let fingerprint = s.shown(&["--post-only"]);
    assert!(s.posted().is_empty());
    assert!(s.gh_calls().is_empty());
    let text = fs::read_to_string(s.run.join("submit-request.json")).unwrap();
    assert_eq!(
        fingerprint,
        format!("{:x}", Sha256::digest(text.as_bytes()))
    );
    assert_eq!(s.request(), at_pushed_head("COMMENT"));
    // The claim is untouched, so the review still waits on the user.
    assert_eq!(read_json(&s.run.join("submit.json"))["status"], "posting");
    // The saved review changes after the confirmation showed it.
    let mut claim = read_json(&s.run.join("submit.json"));
    claim["request"]["body"] = json!("Changed since.");
    fs::write(s.run.join("submit.json"), claim.to_string()).unwrap();
    let changed = s.submit(&["--post-only", "--expect", &fingerprint]);
    assert_eq!(code(&changed), Some(13), "{}", err(&changed));
    assert!(
        err(&changed).contains("nothing posted"),
        "{}",
        err(&changed)
    );
    assert!(s.posted().is_empty());
    let now = s.shown(&["--post-only"]);
    let result = s.submit(&["--post-only", "--expect", &now]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert_eq!(s.posted().len(), 1);
    assert_eq!(
        s.posted()[0]["body"],
        "Changed since.\n\nPushed fixes:\n- a1b2c3d Fix: Bad JSON"
    );
}

#[test]
fn post_only_and_posted_by_hand_refuse_a_run_not_stuck_at_posting() {
    let s = Submit::new();
    s.draft(&["include", "1"]);
    let refused = |flag: &str, why: &str| {
        let result = s.submit(&[flag]);
        assert_eq!(code(&result), Some(1), "{flag}: {}", out(&result));
        assert!(err(&result).contains(why), "{flag}: {}", err(&result));
    };
    // Nothing submitted yet.
    for flag in ["--post-only", "--posted-by-hand"] {
        refused(flag, "acts on a submit that did not finish");
    }
    // A submit posting that pushed no fixes, which may still post.
    let posting = r#"{"status": "posting", "request": {}}"#;
    fs::write(s.run.join("submit.json"), posting).unwrap();
    for flag in ["--post-only", "--posted-by-hand"] {
        refused(flag, "pushed none");
    }
    assert_eq!(
        fs::read_to_string(s.run.join("submit.json")).unwrap(),
        posting
    );
    // One that pushed them and then failed to post; the user posted it by hand, so it is submitted.
    fs::write(
        s.run.join("submit.json"),
        r#"{"status": "posting", "request": {}, "fixes": {"head": "h2"}}"#,
    )
    .unwrap();
    assert_eq!(code(&s.submit(&["--posted-by-hand"])), Some(0));
    for flag in ["--post-only", "--posted-by-hand"] {
        refused(flag, "was already submitted");
    }
    assert!(s.posted().is_empty());
    assert!(!s.run.join("submit-request.json").exists());
}

#[test]
fn posted_by_hand_keeps_submit_locked_and_show_drops_unposted() {
    let s = Submit::new();
    let request = stuck_at_posting(&s, "APPROVE");
    assert_ne!(shown_unposted(&s), Value::Null);
    let result = s.submit(&["--posted-by-hand"]);
    assert_eq!(code(&result), Some(0), "{}", err(&result));
    assert!(s.gh_calls().is_empty());
    let saved = read_json(&s.run.join("submit.json"));
    assert_eq!(saved["status"], "posted");
    assert_eq!(saved["by_hand"], true);
    assert_eq!(saved["request"], request);
    assert_eq!(saved["fixes"]["head"], "h2");
    assert_eq!(shown_unposted(&s), Value::Null);
    // No submit runs again, which would push the fixes twice.
    for flags in [&[][..], &["--with-fixes"], &["--post-only"]] {
        let again = s.submit(flags);
        assert_eq!(code(&again), Some(1), "{flags:?}");
        assert!(err(&again).contains("already submitted"), "{}", err(&again));
    }
    assert!(s.posted().is_empty());
}

#[test]
fn a_failed_post_only_keeps_the_claim_with_githubs_new_answer() {
    let s = Submit::new();
    let request = stuck_at_posting(&s, "COMMENT");
    fs::write(s.w.fakes.join("refuse"), "").unwrap();
    let result = s.submit(&["--post-only"]);
    assert_eq!(code(&result), Some(1));
    assert!(
        err(&result).contains("pushed the fixes, but posting the review failed"),
        "{}",
        err(&result)
    );
    let saved = read_json(&s.run.join("submit.json"));
    assert_eq!(saved["status"], "posting");
    assert_eq!(saved["request"], request);
    assert_eq!(saved["fixes"]["head"], "h2");
    let error = saved["error"].as_str().unwrap();
    assert!(error.contains("Line could not be resolved"), "{error}");
    assert_eq!(shown_unposted(&s)["error"], error);
    // Once GitHub takes it, it posts.
    fs::remove_file(s.w.fakes.join("refuse")).unwrap();
    assert_eq!(code(&s.submit(&["--post-only"])), Some(0));
    assert_eq!(s.posted(), [at_pushed_head("COMMENT")]);
}
