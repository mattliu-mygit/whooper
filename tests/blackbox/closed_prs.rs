//! Black-box tests of reviews of PRs GitHub merged or closed after the round's data was read: a round
//! looks just before each start and starts none of them, a review that loses that race while it fetches
//! ends as not reviewed instead of failed, and a review that fails for another reason keeps its error
//! output where its page shows it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::parallel::{fake_prs, lines};
use serde_json::{Value, json};

/// Has gh answer the look at whether PRs are still open, a GraphQL read of each PR's state and head,
/// with each PR's state from the file state-<number> beside the fakes, OPEN without one, or fail it
/// with HTTP 502 while look-fails exists. Each look adds a line to looks with the PRs it asked about.
/// Any other call goes to the gh the test made before. Returns the path of looks.
fn fake_states(w: &Whooper) -> PathBuf {
    fs::rename(w.fakes.join("gh"), w.fakes.join("gh-before")).unwrap();
    w.fake(
        "gh",
        r#"dir="${0%/*}"
case "$*" in
  "api graphql -f query="*"isCrossRepository commits(last: 100)"*)
    prs=$(printf '%s\n' "$*" | grep -o 'pullRequest(number: [0-9]*)' | tr -dc '0-9\n')
    printf '%s\n' "$prs" | paste -sd' ' - >> "$dir/looks"
    if [ -f "$dir/look-fails" ]; then echo 'gh: HTTP 502' >&2; exit 1; fi
    out='' i=0
    for n in $prs; do
      st=OPEN; [ -f "$dir/state-$n" ] && st=$(cat "$dir/state-$n")
      out="$out${out:+,}\"p$i\":{\"pullRequest\":{\"state\":\"$st\",\"headRefOid\":\"$(cat "$dir/head" 2>/dev/null)\",\"baseRefName\":\"main\",\"headRefName\":\"pr-$n\",\"isCrossRepository\":false,\"commits\":{\"nodes\":[]}}}"
      i=$((i+1))
    done
    printf '{"data":{%s}}\n' "$out" ;;
  *) exec "$dir/gh-before" "$@" ;;
esac"#,
    );
    w.fakes.join("looks")
}

/// The round's output, stdout then stderr, failing the test unless it exited 0.
fn round(w: &Whooper, args: &[&str]) -> String {
    let out = w.run(args);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    text
}

/// The names of the run folders.
fn runs(w: &Whooper) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(w.state.join("runs"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Each review in last-round.json as (PR, outcome), in the order the round noted them.
fn outcomes(w: &Whooper) -> Vec<(String, String)> {
    read_json(&w.state.join("last-round.json"))["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["pr"].as_str().unwrap().to_string(),
                r["outcome"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn notifications(w: &Whooper) -> Vec<String> {
    lines(&w.root().join("notifications.log"))
}

fn item_of(status: &Value, run_id: &str) -> Value {
    status["status_v2"]["items"]
        .as_array()
        .or_else(|| status["items"].as_array())
        .unwrap()
        .iter()
        .find(|i| i["id"] == run_id)
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn a_round_starts_no_review_of_a_pr_github_merged_since_its_data_was_read() {
    let w = Whooper::new();
    fake_prs(&w, &[12, 13], 2, "");
    let looks = fake_states(&w);
    fs::write(w.fakes.join("state-12"), "MERGED").unwrap();
    let text = round(&w, &["round"]);
    assert!(
        text.contains("--- sample-org/plain-repo#12 first_review not started: merged on GitHub, so there is nothing to review"),
        "{text}"
    );
    // One look asked about both PRs, whose reviews start at once.
    assert_eq!(lines(&looks), ["12 13"], "{text}");
    // #12 has no run, so no failure, and no notification; #13's review ran.
    let names = runs(&w);
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with("-13"), "{names:?}");
    assert_eq!(
        outcomes(&w),
        [
            ("sample-org/plain-repo#12".into(), "not_reviewed".into()),
            ("sample-org/plain-repo#13".into(), "reviewed".into()),
        ]
    );
    let sent = notifications(&w);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].starts_with("Whooper reviewed sample-org/plain-repo#13 | "),
        "{sent:?}"
    );
}

#[test]
fn a_round_starts_no_review_of_a_pr_github_closed() {
    let w = Whooper::new();
    fake_prs(&w, &[12], 1, "");
    fake_states(&w);
    fs::write(w.fakes.join("state-12"), "CLOSED").unwrap();
    let text = round(&w, &["round"]);
    assert!(
        text.contains("--- sample-org/plain-repo#12 first_review not started: closed on GitHub, so there is nothing to review"),
        "{text}"
    );
    assert_eq!(runs(&w), Vec::<String>::new());
    assert_eq!(
        outcomes(&w),
        [("sample-org/plain-repo#12".into(), "not_reviewed".into())]
    );
    assert_eq!(notifications(&w), Vec::<String>::new());
}

#[test]
fn a_queued_review_of_a_merged_pr_leaves_the_recheck_list_and_its_last_review_is_done() {
    let w = Whooper::new();
    let head = fake_prs(&w, &[12], 1, "");
    fake_states(&w);
    fs::write(w.fakes.join("state-12"), "MERGED").unwrap();
    // The PR's earlier review, and a rerun of it at the head it has now that the user queued, as
    // whooper rerun leaves it: the item on the recheck list and its record saying retry.
    let earlier = "20310727T010000Z-12";
    w.finished_run(
        earlier,
        "sample-org/plain-repo",
        12,
        json!({"status": "reviewed", "skip_reason": "", "findings": [],
               "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}),
    );
    let item = work_item("sample-org/plain-repo", 12, &head);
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
    let text = round(&w, &["round", "--user"]);
    assert!(
        text.contains("--- sample-org/plain-repo#12 first_review not started: merged on GitHub"),
        "{text}"
    );
    assert_eq!(runs(&w), [earlier]);
    assert!(!listed.exists());
    assert_eq!(notifications(&w), Vec::<String>::new());
    // The PR's sync entry says merged, as a sync's does, which puts its earlier review in Done.
    let synced = read_json(&w.state.join("sync/last.json"));
    let entry = synced["prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pr"] == 12)
        .cloned()
        .unwrap();
    assert_eq!(
        (&entry["state"], &entry["outcome"], &entry["run_id"]),
        (&json!("merged"), &json!("merged"), &json!(earlier))
    );
    let status = w.status();
    let row = status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == earlier)
        .cloned()
        .unwrap();
    assert_eq!(
        (&row["group"], &row["detail"]),
        (&json!("done"), &json!("plain-repo#12 · merged"))
    );
    assert!(
        !w.state
            .join("runs")
            .join(earlier)
            .join("skipped-by-user")
            .exists()
    );
}

#[test]
fn a_round_whose_look_at_github_fails_starts_the_reviews_as_before() {
    let w = Whooper::new();
    fake_prs(&w, &[12], 1, "");
    let looks = fake_states(&w);
    fs::write(w.fakes.join("state-12"), "MERGED").unwrap();
    fs::write(w.fakes.join("look-fails"), "").unwrap();
    let text = round(&w, &["round"]);
    assert!(
        text.contains("could not check on GitHub that sample-org/plain-repo#12 is still open, so its review starts as before: gh: HTTP 502"),
        "{text}"
    );
    assert_eq!(lines(&looks), ["12"]);
    assert_eq!(
        outcomes(&w),
        [("sample-org/plain-repo#12".into(), "reviewed".into())]
    );
}

#[test]
fn a_review_whose_fetch_fails_on_a_pr_github_merged_meanwhile_is_not_reviewed_not_failed() {
    let w = Whooper::new();
    let (item_path, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let looks = fake_states(&w);
    fs::write(w.fakes.join("state-12"), "MERGED").unwrap();
    // The PR merged into its parent's branch, which GitHub then deleted, so the base fetch fails.
    let mut item = read_json(&item_path);
    item["base_ref"] = json!("parent-branch");
    fs::write(&item_path, item.to_string()).unwrap();
    // An earlier review of the PR, an hour ago, which names its repo, and the item on the recheck list.
    let ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
    let earlier = format!("{}-12", ago.strftime("%Y%m%dT%H%M%SZ"));
    w.finished_run(
        &earlier,
        "sample-org/plain-repo",
        12,
        json!({"status": "reviewed", "skip_reason": "", "findings": [],
               "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}),
    );
    let listed = w.state.join("rechecks/sample-org-plain-repo-12.json");
    fs::create_dir_all(listed.parent().unwrap()).unwrap();
    fs::write(&listed, item.to_string()).unwrap();

    let out = w.run(&["review", item_path.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("GitHub merged sample-org/plain-repo#12 before the review started, so there is nothing to review"),
        "{err}"
    );
    assert_eq!(lines(&looks), ["12"]);
    let run: PathBuf = String::from_utf8_lossy(&out.stdout).trim().into();
    let run_id = run.file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!(
        read_json(&run.join("not-reviewed.json")),
        json!({"state": "merged"})
    );
    for file in ["failure.txt", "failure.json"] {
        assert!(!run.join(file).exists(), "{file}");
    }
    let head = item["head_sha"].as_str().unwrap();
    let record = read_json(&w.state.join(format!(
        "prs/sample-org-plain-repo-12/{head}.first_review.json"
    )));
    assert_eq!(
        (&record["status"], &record["failures"]),
        (&json!("not_reviewed"), &json!(0))
    );
    assert!(!listed.exists());

    let status = w.status();
    let review = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run_id"] == run_id.as_str())
        .cloned()
        .unwrap();
    assert_eq!(
        (&review["outcome"], &review["needs_you"], &review["cause"]),
        (&json!("not_reviewed"), &json!(false), &Value::Null)
    );
    let row = item_of(&status, &run_id);
    assert_eq!(
        (&row["group"], &row["dot"], &row["detail"], &row["actions"]),
        (
            &json!("done"),
            &json!("idle"),
            &json!("plain-repo#12 · Merged before the review started · nothing to review"),
            &json!(["remove"]),
        )
    );
    let shown: Value = serde_json::from_str(&w.ok(&["show", &run_id])).unwrap();
    assert_eq!(
        (&shown["outcome"], &shown["nothing_to_review"]),
        (
            &json!("not_reviewed"),
            &json!("Merged before the review started · nothing to review")
        )
    );
}

#[test]
fn a_failed_reviews_error_output_is_kept_where_its_page_shows_it_and_its_notification_says_why() {
    let w = Whooper::new();
    // The review's agent fails with no findings, a cause whooper-review saves no log for.
    fake_prs(&w, &[12], 1, "echo 'the agent lost its way' >&2; exit 3");
    let text = round(&w, &["round"]);
    let names = runs(&w);
    assert_eq!(names.len(), 1, "{text}");
    let run: &Path = &w.state.join("runs").join(&names[0]);
    let log = run.join("whooper-review.log");
    let kept = fs::read_to_string(&log).unwrap();
    assert!(!kept.trim().is_empty());
    let failure = read_json(&run.join("failure.json"));
    assert_eq!(
        (&failure["id"], &failure["log"]),
        (&json!("agent_no_findings"), &json!("whooper-review.log"))
    );
    let last = kept.trim_end().lines().last().unwrap();
    assert!(failure["detail"].as_str().unwrap().ends_with(last));
    let reason = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(
        reason.contains(&format!(
            "\n\nThe last lines of {}, which holds all it printed:\n",
            log.display()
        )),
        "{reason}"
    );
    let shown: Value = serde_json::from_str(&w.ok(&["show", &names[0]])).unwrap();
    assert_eq!(shown["failure_log"], json!(log.display().to_string()));
    assert_eq!(
        notifications(&w),
        [
            "Whooper: sample-org/plain-repo#12 review failed | The review agent left no usable findings. Its review page says more."
        ]
    );
}
