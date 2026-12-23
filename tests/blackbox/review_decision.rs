//! Black-box tests of whooper review-decision, on a run of example-org/example-repo#12 whose submit
//! posted review 7001 at commit h1. gh is a fake: it records each call in calls.log, answers a read of
//! the PR's head with the file head, a read of review <id> with review-<id>.json or 404 without it,
//! saves the input of each dismissal as dismiss-<n>.json and answers with the dismissed review, or
//! refuses it with the HTTP status the file refuse-dismiss holds, saves the input of each new review
//! as post-<n>.json and answers with review 800<n>, and fails any other call, so no test reaches
//! GitHub.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const RUN_ID: &str = "20310727T010246Z-12";
const URL: &str = "https://github.com/example-org/example-repo/pull/12#pullrequestreview-7001";

struct Decided {
    w: Whooper,
    run: PathBuf,
}

impl Decided {
    /// A run whose submit posted review 7001 at h1 with event, which GitHub holds in state; the PR's
    /// head on GitHub is head.
    fn new(event: &str, state: &str, head: &str) -> Decided {
        let w = Whooper::new();
        w.fake(
            "gh",
            r#"fakes="${0%/*}"
echo "$*" >> "$fakes/calls.log"
for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
case "$*" in
  "api repos/example-org/example-repo/pulls/12 --jq .head.sha")
    cat "$fakes/head" ;;
  "api repos/example-org/example-repo/pulls/12/reviews/"*)
    call="$*"
    id="${call##*/}"
    if [ -e "$fakes/review-$id.json" ]; then cat "$fakes/review-$id.json"; exit 0; fi
    echo '{"message":"Not Found","status":"404"}'
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1 ;;
  "api --method PUT repos/example-org/example-repo/pulls/12/reviews/"*"/dismissals --input "*)
    if [ -e "$fakes/refuse-dismiss" ]; then
      code=$(cat "$fakes/refuse-dismiss")
      echo "{\"message\":\"Must have admin rights to Repository.\",\"status\":\"$code\"}"
      echo "gh: Must have admin rights to Repository. (HTTP $code)" >&2
      exit 1
    fi
    n=$(ls "$fakes" | grep -c '^dismiss-')
    cp "$input" "$fakes/dismiss-$n.json"
    echo '{"id": 7001, "state": "DISMISSED"}' ;;
  "api --method POST repos/example-org/example-repo/pulls/12/reviews --input "*)
    n=$(ls "$fakes" | grep -c '^post-')
    cp "$input" "$fakes/post-$n.json"
    echo "{\"id\": 800$n, \"html_url\": \"https://github.com/example-org/example-repo/pull/12#pullrequestreview-800$n\", \"submitted_at\": \"2031-07-28T01:00:00Z\"}" ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
        );
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("run.json"),
            json!({"run_id": RUN_ID, "repo": "example-org/example-repo", "pr": 12, "head_sha": "h1"})
                .to_string(),
        )
        .unwrap();
        let submit = json!({"status": "posted",
            "request": {"commit_id": "h1", "event": event, "body": "Looks good.", "comments": []},
            "response": {"id": 7001, "html_url": URL, "state": state, "submitted_at": "2031-07-27T02:00:00Z"}});
        fs::write(run.join("submit.json"), submit.to_string()).unwrap();
        let d = Decided { w, run };
        d.review(7001, state, "h1");
        d.head(head);
        d
    }

    /// Has GitHub hold review id, on commit, in state.
    fn review(&self, id: i64, state: &str, commit: &str) {
        fs::write(
            self.w.fakes.join(format!("review-{id}.json")),
            json!({"id": id, "state": state, "commit_id": commit, "body": "Looks good."})
                .to_string(),
        )
        .unwrap();
    }

    fn head(&self, head: &str) {
        fs::write(self.w.fakes.join("head"), format!("{head}\n")).unwrap();
    }

    fn submit(&self) -> Value {
        read_json(&self.run.join("submit.json"))
    }

    fn changes(&self) -> Vec<Value> {
        self.submit()["decision_changes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn decide(&self, how: &str, args: &[&str]) -> Output {
        let mut all = vec!["review-decision", how, RUN_ID];
        all.extend(args);
        self.w.run(&all)
    }

    fn show(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["review-decision", "show", RUN_ID])).unwrap()
    }

    /// Runs how with args and --print, as Prompting Time's confirmation does, and returns the
    /// fingerprint and the request it wrote to file.
    fn printed(&self, how: &str, args: &[&str], file: &str) -> (String, Value) {
        let mut all = args.to_vec();
        all.push("--print");
        let o = self.decide(how, &all);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        let fingerprint = out(&o)
            .lines()
            .last()
            .unwrap()
            .strip_prefix("fingerprint: ")
            .unwrap()
            .to_string();
        let text = fs::read_to_string(self.run.join(file)).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(text.as_bytes())),
            fingerprint
        );
        (fingerprint, serde_json::from_str(&text).unwrap())
    }

    fn inputs(&self, kind: &str) -> Vec<Value> {
        (0..)
            .map(|n| self.w.fakes.join(format!("{kind}-{n}.json")))
            .take_while(|p| p.exists())
            .map(|p| read_json(&p))
            .collect()
    }

    /// The calls that would change something on GitHub.
    fn writes(&self) -> Vec<String> {
        fs::read_to_string(self.w.fakes.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .filter(|c| c.contains("--method"))
            .map(String::from)
            .collect()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn approve_after_a_comment_posts_a_new_approval_at_the_prs_head_after_the_confirmation_and_records_it()
 {
    let d = Decided::new("COMMENT", "COMMENTED", "h2");
    let shown = d.show();
    assert_eq!(
        (
            &shown["decision"],
            &shown["offers"],
            &shown["reviewed_commit"],
            &shown["pr_head"],
            &shown["head_moved"]
        ),
        (
            &json!("COMMENT"),
            &json!("approve"),
            &json!("h1"),
            &json!("h2"),
            &json!(true)
        )
    );

    // The head the user saw moved: nothing is printed or posted.
    let o = d.decide("approve", &["--head", "h1", "--print"]);
    assert_eq!(o.status.code(), Some(13), "{}", err(&o));
    assert!(
        err(&o).contains("the PR's head moved since you opened it: it is now h2, not h1"),
        "{}",
        err(&o)
    );

    let (fingerprint, request) = d.printed(
        "approve",
        &["--head", "h2", "--message", "Thanks, LGTM."],
        "approve-request.json",
    );
    assert_eq!(
        request,
        json!({"repo": "example-org/example-repo", "pr": "12", "replaces": "COMMENT",
               "reviewed_commit": "h1",
               "review": {"commit_id": "h2", "event": "APPROVE", "body": "Thanks, LGTM."},
               "note": "This approves h2, the PR's head now, which is not h1, the commit your review was on."})
    );
    assert!(d.writes().is_empty());

    let o = d.decide(
        "approve",
        &[
            "--head",
            "h2",
            "--message",
            "Thanks, LGTM.",
            "--expect",
            &fingerprint,
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        out(&o),
        "Approved the PR on GitHub at h2: https://github.com/example-org/example-repo/pull/12#pullrequestreview-8000\n"
    );
    assert_eq!(
        d.inputs("post"),
        [json!({"commit_id": "h2", "event": "APPROVE", "body": "Thanks, LGTM."})]
    );
    let changes = d.changes();
    assert_eq!(changes.len(), 1);
    assert!(changes[0]["at"].as_str().unwrap().ends_with("+00:00"));
    assert_eq!(
        json!({"from": changes[0]["from"], "to": changes[0]["to"], "method": changes[0]["method"],
               "review_id": changes[0]["review_id"], "url": changes[0]["url"],
               "commit_id": changes[0]["commit_id"], "message": changes[0]["message"]}),
        json!({"from": "COMMENT", "to": "APPROVE", "method": "approve", "review_id": 8000,
               "url": "https://github.com/example-org/example-repo/pull/12#pullrequestreview-8000",
               "commit_id": "h2", "message": "Thanks, LGTM."})
    );
    // What submit posted stays as it was.
    assert_eq!(d.submit()["request"]["event"], "COMMENT");

    // Now it approves: show offers Withdraw, and a second approval is refused.
    let shown = d.show();
    assert_eq!(
        (&shown["decision"], &shown["offers"]),
        (&json!("APPROVE"), &json!("withdraw"))
    );
    let o = d.decide("approve", &[]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("your review already approves the PR"));
    assert_eq!(d.writes().len(), 1);
}

#[test]
fn approve_without_a_message_at_the_reviewed_head_posts_no_body_and_no_note() {
    let d = Decided::new("COMMENT", "COMMENTED", "h1");
    let (_, request) = d.printed("approve", &[], "approve-request.json");
    assert_eq!(
        request["review"],
        json!({"commit_id": "h1", "event": "APPROVE"})
    );
    assert!(request.get("note").is_none());
}

/// GitHub refuses an approval of one's own PR, so approve refuses one of a PR [user] github_login
/// wrote, as the run's github.json says, before it reads GitHub or writes a request. Another author's
/// PR, or one whose author github.json doesn't name, approves as before.
#[test]
fn approve_refuses_the_users_own_pr_before_it_reads_github() {
    let d = Decided::new("COMMENT", "COMMENTED", "h1");
    let author = |author: &str| {
        fs::write(
            d.run.join("github.json"),
            json!({"pr": {"title": "Add retries", "author": author}}).to_string(),
        )
        .unwrap();
    };
    author("sam-example");
    for args in [&["--print"][..], &["--head", "h1"]] {
        let o = d.decide("approve", args);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(
            err(&o).contains("whooper review-decision approve: nothing posted: GitHub doesn't let you approve your own pull request, and sam-example wrote this one. Your review stays as posted."),
            "{}",
            err(&o)
        );
    }
    assert!(!d.w.fakes.join("calls.log").exists());
    assert!(!d.run.join("approve-request.json").exists());
    assert!(d.changes().is_empty());
    author("alice");
    d.printed("approve", &[], "approve-request.json");
}

#[test]
fn withdraw_dismisses_the_approval_after_the_confirmation_and_records_it() {
    let d = Decided::new("APPROVE", "APPROVED", "h2");
    let (fingerprint, request) = d.printed(
        "withdraw",
        &["--message", "Found a bug; withdrawing."],
        "withdraw-request.json",
    );
    assert_eq!(
        request,
        json!({"repo": "example-org/example-repo", "pr": "12",
               "dismiss": {"review_id": 7001, "url": URL, "message": "Found a bug; withdrawing."},
               "if_github_refuses": {"commit_id": "h2", "event": "REQUEST_CHANGES", "body": "Found a bug; withdrawing."}})
    );
    assert!(d.writes().is_empty());
    let o = d.decide(
        "withdraw",
        &[
            "--message",
            "Found a bug; withdrawing.",
            "--expect",
            &fingerprint,
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        out(&o),
        format!("Dismissed your approval on GitHub: {URL}\n")
    );
    assert_eq!(
        d.inputs("dismiss"),
        [json!({"message": "Found a bug; withdrawing.", "event": "DISMISS"})]
    );
    assert!(d.inputs("post").is_empty());
    let change = &d.changes()[0];
    assert_eq!(
        (
            &change["from"],
            &change["to"],
            &change["method"],
            &change["review_id"],
            &change["commit_id"]
        ),
        (
            &json!("APPROVE"),
            &json!("DISMISSED"),
            &json!("dismiss"),
            &json!(7001),
            &json!("h1")
        )
    );
    let shown = d.show();
    assert_eq!(
        (&shown["decision"], &shown["offers"]),
        (&json!("DISMISSED"), &json!("approve"))
    );
    // There is no approval left to withdraw.
    let o = d.decide("withdraw", &["--message", "Again."]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("there is no approval to withdraw"));
}

#[test]
fn withdraw_requests_changes_instead_when_github_refuses_the_dismissal_with_403_or_422() {
    for code in ["403", "422"] {
        let d = Decided::new("APPROVE", "APPROVED", "h2");
        fs::write(d.w.fakes.join("refuse-dismiss"), code).unwrap();
        let o = d.decide("withdraw", &["--message", "Found a bug."]);
        assert_eq!(o.status.code(), Some(0), "{code}: {}", err(&o));
        assert_eq!(
            out(&o),
            format!(
                "GitHub refused to dismiss your approval (HTTP {code}: Must have admin rights to Repository.), so Whooper requested changes instead, which replaces the approval: https://github.com/example-org/example-repo/pull/12#pullrequestreview-8000\n"
            )
        );
        assert!(d.inputs("dismiss").is_empty());
        assert_eq!(
            d.inputs("post"),
            [json!({"commit_id": "h2", "event": "REQUEST_CHANGES", "body": "Found a bug."})]
        );
        let change = &d.changes()[0];
        assert_eq!(
            (
                &change["to"],
                &change["method"],
                &change["review_id"],
                &change["commit_id"]
            ),
            (
                &json!("REQUEST_CHANGES"),
                &json!("request_changes"),
                &json!(8000),
                &json!("h2")
            )
        );
        assert_eq!(
            change["dismiss_refused"],
            format!("HTTP {code}: Must have admin rights to Repository.")
        );
        // Changes requested is no approval, so Approve is offered again.
        assert_eq!(d.show()["offers"], "approve");
    }
}

#[test]
fn withdraw_takes_back_an_approval_made_from_whooper_by_dismissing_that_review() {
    let d = Decided::new("COMMENT", "COMMENTED", "h2");
    assert_eq!(d.decide("approve", &[]).status.code(), Some(0));
    d.review(8000, "APPROVED", "h2");
    let o = d.decide("withdraw", &["--message", "Too soon."]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        d.writes()
            .iter()
            .any(|c| c.contains("pulls/12/reviews/8000/dismissals")),
        "{:?}",
        d.writes()
    );
    let changes = d.changes();
    assert_eq!(
        (
            &changes[1]["from"],
            &changes[1]["to"],
            &changes[1]["review_id"]
        ),
        (&json!("APPROVE"), &json!("DISMISSED"), &json!(8000))
    );
}

#[test]
fn withdraw_refuses_without_a_message_on_no_approval_and_on_one_github_no_longer_shows_approved() {
    let d = Decided::new("APPROVE", "APPROVED", "h1");
    let o = d.w.run(&["review-decision", "withdraw", RUN_ID]);
    assert!(!o.status.success());
    assert!(err(&o).contains("--message"), "{}", err(&o));
    let o = d.decide("withdraw", &["--message", "  "]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("GitHub requires a message"), "{}", err(&o));

    d.review(7001, "DISMISSED", "h1");
    let o = d.decide("withdraw", &["--message", "Why."]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains("GitHub shows your approval as dismissed, not approved"),
        "{}",
        err(&o)
    );

    let d = Decided::new("COMMENT", "COMMENTED", "h1");
    let o = d.decide("withdraw", &["--message", "Why."]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("your review does not approve the PR now"));
    assert!(d.writes().is_empty());
    assert!(d.changes().is_empty());
}

#[test]
fn a_message_option_last_never_takes_the_confirmations_print_as_its_text() {
    // A page that ends the arguments with --message: Prompting Time adds --print after them, which
    // must stay the preview's flag, not become the message, or the action would post unconfirmed.
    for (event, state, how) in [
        ("COMMENT", "COMMENTED", "approve"),
        ("APPROVE", "APPROVED", "withdraw"),
    ] {
        let d = Decided::new(event, state, "h1");
        let o = d.decide(how, &["--message", "--print"]);
        assert!(!o.status.success(), "{how}: {}", out(&o));
        assert!(err(&o).contains("--message"), "{how}: {}", err(&o));
        assert!(d.writes().is_empty(), "{how}");
        assert!(d.changes().is_empty(), "{how}");
    }
}

#[test]
fn a_dismissal_that_fails_otherwise_requests_no_changes() {
    let d = Decided::new("APPROVE", "APPROVED", "h1");
    // GitHub has no such review by the time of the dismissal: 404 is no refusal to fall back from.
    fs::write(d.w.fakes.join("refuse-dismiss"), "404").unwrap();
    let o = d.decide("withdraw", &["--message", "Why."]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains("dismissing your approval failed"),
        "{}",
        err(&o)
    );
    assert!(d.inputs("post").is_empty());
    assert!(d.changes().is_empty());
}
