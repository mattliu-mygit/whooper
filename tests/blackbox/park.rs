//! Black-box tests of whooper park: a parked PR's review sits in Parked, waits on no one, and gets no
//! review at any head until the user unparks it. The PR lives in a local origin (rebases::Rebases),
//! and the helpers come from follow_ups.rs.

use crate::follow_ups::{changed_pr, listed, on_github, sync};
use crate::rebases::RUN_ID;
use serde_json::{Value, json};

fn review(r: &crate::rebases::Rebases) -> Value {
    r.w.status()["reviews"][0].clone()
}

#[test]
fn a_parked_review_stays_parked_across_new_commits_and_unparked_its_new_head_is_reviewed() {
    let (r, _run, _first, second) = changed_pr();
    let group = r.item_of(RUN_ID)["group"].clone();
    assert!(group == "ready" || group == "look", "{group}");
    assert_eq!(review(&r)["needs_you"], true);

    r.w.ok(&["park", RUN_ID]);
    assert_eq!(r.item_of(RUN_ID)["group"], "parked");
    assert_eq!(
        (&review(&r)["hold"], &review(&r)["needs_you"]),
        (&json!("parked"), &json!(false))
    );

    // New commits queue no re-review, and the PR stays parked.
    on_github(&r, "OPEN", &second);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["rereview_queued"], Value::Null, "{synced}");
    assert_eq!(listed(&r), None);
    assert_eq!(r.item_of(RUN_ID)["group"], "parked");

    // Unparked, the review is back where it was, and the next round reviews the new head.
    r.w.ok(&["park", RUN_ID, "--undo"]);
    assert_eq!(r.item_of(RUN_ID)["group"], group);
    assert_eq!(review(&r)["needs_you"], true);
    let synced = sync(&r);
    assert_eq!(synced["prs"][0]["rereview_queued"], true, "{synced}");
    r.poll(&[]);
    let (work, said) = r.select();
    assert_eq!(work.len(), 1, "{said}");
    assert_eq!(work[0]["head_sha"], json!(second));
}

#[test]
fn a_parked_request_with_no_review_shows_in_parked_until_unparked_or_rerun() {
    use crate::common::{Whooper, head_of};
    let w = Whooper::new();
    crate::request::four(&w);
    crate::request::request(&w, &["#102", "--queue"]);
    let pr = "example-org/example-repo#102";
    let request = |w: &Whooper| {
        let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
        let found = listed["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["pr"] == 102)
            .cloned()
            .unwrap_or(Value::Null);
        (found["group"].clone(), found["actions"].clone())
    };
    assert_eq!(
        request(&w),
        (json!("reviewing"), json!(["park", "unqueue"]))
    );

    // Parked, it shows in Parked, which reruns it or unparks it, as its group says.
    w.ok(&["park", pr]);
    assert_eq!(request(&w), (json!("parked"), json!(["rerun"])));
    w.ok(&["park", pr, "--undo"]);
    assert_eq!(
        request(&w),
        (json!("reviewing"), json!(["park", "unqueue"]))
    );

    // A rerun of the parked request unparks it and queues it at the PR's head now.
    w.ok(&["park", pr]);
    w.fake(
        "gh",
        &format!(
            "[ \"$*\" = 'api repos/example-org/example-repo/pulls/102 --jq .head.sha' ] && echo {}",
            head_of(102)
        ),
    );
    let said = w.ok(&["rerun", pr]);
    assert!(
        said.starts_with(&format!("unparked {pr}, and queued another review of {pr}")),
        "{said}"
    );
    assert_eq!(
        request(&w),
        (json!("reviewing"), json!(["park", "unqueue"]))
    );
}
