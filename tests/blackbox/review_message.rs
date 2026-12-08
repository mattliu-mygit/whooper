//! Black-box tests of whooper review-message, on a run of example-org/example-repo#12 whose submit
//! posted review 7001. gh is a fake: it records each call in calls.log, answers a read of review 7001
//! with the file review.json (GitHub's copy, with its body and state), or 404 without it, saves the
//! input of each PUT as put-<n>.json and answers with the review it updated, refuses the PUT with a 422
//! when the file refuse exists, and fails any other call, so no test reaches GitHub.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const RUN_ID: &str = "20310727T010246Z-12";
const URL: &str = "https://github.com/example-org/example-repo/pull/12#pullrequestreview-7001";
const READ: &str = "api repos/example-org/example-repo/pulls/12/reviews/7001";

struct Posted {
    w: Whooper,
    run: PathBuf,
}

impl Posted {
    /// A run whose submit posted an approval with message, which GitHub still has as posted.
    fn new(message: &str) -> Posted {
        let w = Whooper::new();
        w.fake(
            "gh",
            r#"fakes="${0%/*}"
echo "$*" >> "$fakes/calls.log"
case "$*" in
  "api repos/example-org/example-repo/pulls/12/reviews/7001")
    if [ -e "$fakes/review.json" ]; then cat "$fakes/review.json"; exit 0; fi
    echo '{"message":"Not Found","status":"404"}'
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1 ;;
  "api --method PUT repos/example-org/example-repo/pulls/12/reviews/7001 --input "*)
    if [ -e "$fakes/refuse" ]; then
      echo '{"message": "Validation Failed", "status": "422"}'
      echo 'gh: Validation Failed (HTTP 422)' >&2
      exit 1
    fi
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    n=$(ls "$fakes" | grep -c '^put-')
    cp "$input" "$fakes/put-$n.json"
    echo '{"id": 7001, "state": "APPROVED"}' ;;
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
        let p = Posted { w, run };
        p.write_submit(json!({"status": "posted",
            "request": {"commit_id": "h1", "event": "APPROVE", "body": message, "comments": []},
            "response": {"id": 7001, "html_url": URL, "body": message, "state": "APPROVED"}}));
        p.on_github(message, "APPROVED");
        p
    }

    fn write_submit(&self, submit: Value) {
        fs::write(self.run.join("submit.json"), fsx_pretty(&submit)).unwrap();
    }

    fn submit(&self) -> Value {
        read_json(&self.run.join("submit.json"))
    }

    /// Has GitHub hold the review with body, in state.
    fn on_github(&self, body: &str, state: &str) {
        fs::write(
            self.w.fakes.join("review.json"),
            json!({"id": 7001, "body": body, "state": state, "html_url": URL}).to_string(),
        )
        .unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.w.run(args)
    }

    fn show(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["review-message", "show", RUN_ID])).unwrap()
    }

    fn edit(&self, args: &[&str]) -> Output {
        let mut all = vec!["review-message", "edit", RUN_ID];
        all.extend(args);
        self.run(&all)
    }

    /// Runs edit --print with args, as Prompting Time's confirmation does, and returns the fingerprint.
    fn printed(&self, args: &[&str]) -> String {
        let mut all = args.to_vec();
        all.push("--print");
        let o = self.edit(&all);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        out(&o)
            .lines()
            .last()
            .unwrap()
            .strip_prefix("fingerprint: ")
            .unwrap()
            .to_string()
    }

    /// The bodies gh was asked to PUT, in order.
    fn puts(&self) -> Vec<Value> {
        (0..)
            .map(|n| self.w.fakes.join(format!("put-{n}.json")))
            .take_while(|p| p.exists())
            .map(|p| read_json(&p))
            .collect()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.w.fakes.join("calls.log"))
            .map(|t| t.lines().map(String::from).collect())
            .unwrap_or_default()
    }
}

fn fsx_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn show_reads_the_message_from_github_and_says_whether_it_changed_there_since_whooper_posted_it() {
    let p = Posted::new("Looks good.");
    let shown = p.show();
    assert_eq!(shown["review_id"], 7001);
    assert_eq!(shown["url"], URL);
    assert_eq!(shown["event"], "APPROVE");
    assert_eq!(shown["state"], "APPROVED");
    assert_eq!(shown["body"], "Looks good.");
    assert_eq!(shown["posted"], "Looks good.");
    assert_eq!(shown["changed_on_github"], false);
    assert_eq!(shown["was"], sha("Looks good."));
    assert_eq!(shown["edits"], json!([]));
    assert_eq!(p.calls(), [READ]);

    // GitHub keeps \r\n line ends; that alone is no change.
    p.write_submit(
        json!({"status": "posted", "request": {"event": "COMMENT", "body": "One.\nTwo."},
        "response": {"id": 7001, "html_url": URL}}),
    );
    p.on_github("One.\r\nTwo.", "COMMENTED");
    assert_eq!(p.show()["changed_on_github"], false);

    p.on_github("Edited on GitHub.", "COMMENTED");
    let shown = p.show();
    assert_eq!(shown["body"], "Edited on GitHub.");
    assert_eq!(shown["posted"], "One.\nTwo.");
    assert_eq!(shown["changed_on_github"], true);
    assert_eq!(shown["was"], sha("Edited on GitHub."));
}

#[test]
fn edit_prints_the_request_for_the_confirmation_then_puts_exactly_that_and_records_the_edit() {
    let p = Posted::new("Looks good.");
    let new = "Looks good.\n\nAI comment (vetted)\n\nThe retry is safe.";
    let was = sha("Looks good.");
    let fingerprint = p.printed(&["--was", &was, new]);
    // --print posts nothing and writes the request Prompting Time shows, whose SHA-256 is the fingerprint.
    assert!(p.puts().is_empty());
    let file = p.run.join("message-edit-request.json");
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(sha(&text), fingerprint);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"review_id": 7001, "url": URL, "body": new, "replaces": "Looks good."})
    );
    assert!(p.submit().get("message_edits").is_none());

    let o = p.edit(&["--was", &was, new, "--expect", &fingerprint]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        out(&o),
        format!("saved the review's message on GitHub: {URL}\n")
    );
    // The text posts as written: Whooper adds no marker and keeps the one it has.
    assert_eq!(p.puts(), [json!({"body": new})]);
    let edits = p.submit()["message_edits"].clone();
    assert_eq!(edits.as_array().unwrap().len(), 1);
    assert_eq!(edits[0]["old"], "Looks good.");
    assert_eq!(edits[0]["new"], new);
    assert!(edits[0]["at"].as_str().unwrap().ends_with("+00:00"));
    // What submit posted stays as it was.
    assert_eq!(p.submit()["request"]["body"], "Looks good.");

    // Whooper's message is now the edit's, and a second edit adds to the list.
    p.on_github(new, "APPROVED");
    let shown = p.show();
    assert_eq!(shown["posted"], new);
    assert_eq!(shown["changed_on_github"], false);
    let o = p.edit(&["Third."]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let edits = p.submit()["message_edits"].clone();
    assert_eq!(edits[1]["old"], new);
    assert_eq!(edits[1]["new"], "Third.");
}

#[test]
fn edit_refuses_with_exit_13_when_githubs_message_changed_since_it_was_read_or_shown() {
    let p = Posted::new("Looks good.");
    // Changed on GitHub after show printed was: nothing is posted, and the refusal quotes GitHub's.
    let was = sha("Looks good.");
    p.on_github("Fixed a typo on GitHub.", "APPROVED");
    let o = p.edit(&["--was", &was, "Mine.", "--print"]);
    assert_eq!(o.status.code(), Some(13), "{}", err(&o));
    assert!(err(&o).contains("changed on GitHub since you opened it"));
    assert!(err(&o).ends_with("Fixed a typo on GitHub.\n"));
    assert!(!p.run.join("message-edit-request.json").exists());

    // Changed on GitHub between the confirmation and the edit: the fingerprint no longer matches.
    let fingerprint = p.printed(&["Mine."]);
    p.on_github("Changed again.", "APPROVED");
    let o = p.edit(&["Mine.", "--expect", &fingerprint]);
    assert_eq!(o.status.code(), Some(13), "{}", err(&o));
    assert!(err(&o).contains("Run with --print to show it again"));
    assert!(p.puts().is_empty());
    assert!(p.submit().get("message_edits").is_none());
}

#[test]
fn edit_and_show_refuse_a_run_with_no_posted_review_or_one_github_lost_or_dismissed() {
    let p = Posted::new("Looks good.");
    let refused = |p: &Posted, says: &str| {
        for args in [
            vec!["review-message", "show", RUN_ID],
            vec!["review-message", "edit", RUN_ID, "New."],
        ] {
            let o = p.run(&args);
            assert_eq!(o.status.code(), Some(1), "{args:?}: {}", err(&o));
            assert!(err(&o).contains(says), "{args:?}: {}", err(&o));
        }
        assert!(p.puts().is_empty());
    };

    p.on_github("Looks good.", "DISMISSED");
    refused(&p, "the review was dismissed on GitHub");
    fs::remove_file(p.w.fakes.join("review.json")).unwrap();
    refused(
        &p,
        "GitHub has no review 7001 on example-org/example-repo#12 any more",
    );

    p.write_submit(
        json!({"status": "posted", "request": {"event": "COMMENT", "body": ""},
        "response": null, "replies": [{"id": 9}]}),
    );
    refused(&p, "posted only thread replies, no review");
    p.write_submit(json!({"status": "posting", "request": {}}));
    refused(&p, "is posting or did not finish");
    fs::remove_file(p.run.join("submit.json")).unwrap();
    refused(&p, "nothing was posted from 20310727T010246Z-12");
    // Only the two reads while GitHub had the review, dismissed, and the two that found none.
    assert_eq!(p.calls().len(), 4);
}

#[test]
fn edit_adds_a_message_to_a_review_posted_without_one_and_refuses_one_github_already_has() {
    let p = Posted::new("");
    assert_eq!(p.show()["body"], "");
    let o = p.edit(&["  \n"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("already says that"));
    // A message from a file, and one that starts like a flag, before the flags Prompting Time adds.
    let file = p.w.root().join("message.md");
    fs::write(&file, "From a file.\n").unwrap();
    let o = p.edit(&["--file", file.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    p.on_github("From a file.", "APPROVED");
    let o = p.edit(&["--was", &sha("From a file."), "- a list item", "--print"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let request = read_json(&p.run.join("message-edit-request.json"));
    assert_eq!(request["body"], "- a list item");
    assert_eq!(p.puts(), [json!({"body": "From a file."})]);
    assert_eq!(p.submit()["message_edits"][0]["old"], "");
}

#[test]
fn a_put_github_refuses_records_nothing_and_says_why() {
    let p = Posted::new("Looks good.");
    fs::write(p.w.fakes.join("refuse"), "").unwrap();
    let o = p.edit(&["New."]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("saving the message on GitHub failed"));
    assert!(err(&o).contains("Validation Failed (HTTP 422)"));
    assert!(p.submit().get("message_edits").is_none());
}
