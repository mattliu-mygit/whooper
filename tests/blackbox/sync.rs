//! Black-box tests of whooper sync and of the syncs whooper round and whooper run start. gh is a fake
//! that saves each GraphQL query as calls/<n>.graphql beside it and answers with replies/<n>.json,
//! replies/<n>.err on its error output, and the exit code in replies/<n>.code, or by the function a
//! test gives it.

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::common::*;
use serde_json::{Value, json};

const REPO: &str = "example-org/example-repo";
/// The head every finished_run reviewed.
fn reviewed() -> String {
    "a".repeat(40)
}

fn run_id(pr: i64) -> String {
    format!("20310727T010000Z-{pr}")
}

struct Sync {
    w: Whooper,
}

impl Sync {
    /// A Whooper with a finished review that waits on the user for each PR in prs.
    fn new(prs: impl IntoIterator<Item = i64>) -> Sync {
        let w = Whooper::new();
        for pr in prs {
            w.finished_run(&run_id(pr), REPO, pr, findings(vec![], "look_first"));
        }
        w.fake(
            "gh",
            r#"dir="${0%/*}"
query=""
for a in "$@"; do case "$a" in query=*) query="${a#query=}" ;; esac; done
case "$query" in *rateLimit*) ;; *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;; esac
mkdir -p "$dir/calls"
n=$(( $(ls "$dir/calls" | wc -l) + 1 ))
printf '%s' "$query" > "$dir/calls/$n.graphql"
echo "start $n" >> "$dir/log"
[ -f "$dir/sleep" ] && sleep "$(cat "$dir/sleep")"
echo "end $n" >> "$dir/log"
[ -f "$dir/replies/$n.err" ] && cat "$dir/replies/$n.err" >&2
[ -f "$dir/replies/$n.json" ] && cat "$dir/replies/$n.json"
exit "$(cat "$dir/replies/$n.code" 2>/dev/null || echo 0)""#,
        );
        fs::create_dir_all(w.fakes.join("replies")).unwrap();
        Sync { w }
    }

    fn calls(&self) -> Vec<String> {
        let dir = self.w.fakes.join("calls");
        let mut n = 1;
        let mut out = vec![];
        while let Ok(text) = fs::read_to_string(dir.join(format!("{n}.graphql"))) {
            out.push(text);
            n += 1;
        }
        out
    }

    /// Has gh answer its call n with GitHub's answer for prs, in the order the query asks for them,
    /// each as (state, head, commits oldest first), with remaining points left.
    fn reply(&self, n: usize, prs: &[(&str, String, Vec<String>)], remaining: i64) {
        let mut data = json!({"rateLimit": {"limit": 5000, "remaining": remaining, "resetAt": "2031-07-27T02:00:00Z", "cost": 1}});
        for (i, (state, head, commits)) in prs.iter().enumerate() {
            let nodes: Vec<Value> = commits
                .iter()
                .map(|c| json!({"commit": {"oid": c}}))
                .collect();
            data[format!("p{i}")] = json!({"pullRequest": {"state": state, "headRefOid": head, "commits": {"nodes": nodes}}});
        }
        self.raw(n, &json!({"data": data}).to_string(), "", 0);
    }

    /// Has gh answer its call n for open PRs, each as (base branch, head branch, whether its head is
    /// in a fork), in the order the query asks for them.
    fn reply_branches(&self, n: usize, prs: &[(&str, &str, bool)]) {
        let mut data = json!({"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1}});
        for (i, (base, head, fork)) in prs.iter().enumerate() {
            data[format!("p{i}")] = json!({"pullRequest": {"state": "OPEN", "headRefOid": reviewed(),
                "baseRefName": base, "headRefName": head, "isCrossRepository": fork,
                "commits": {"nodes": [{"commit": {"oid": reviewed()}}]}}});
        }
        self.raw(n, &json!({"data": data}).to_string(), "", 0);
    }

    fn raw(&self, n: usize, out: &str, err: &str, code: i32) {
        let dir = self.w.fakes.join("replies");
        fs::write(dir.join(format!("{n}.json")), out).unwrap();
        fs::write(dir.join(format!("{n}.err")), err).unwrap();
        fs::write(dir.join(format!("{n}.code")), code.to_string()).unwrap();
    }

    fn sync(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["sync"])).unwrap()
    }

    fn mark(&self, pr: i64) -> Option<String> {
        fs::read_to_string(
            self.w
                .state
                .join("runs")
                .join(run_id(pr))
                .join("skipped-by-user"),
        )
        .ok()
    }

    fn review(&self, pr: i64) -> Value {
        let status = self.w.status();
        status["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["pr"] == pr)
            .unwrap()
            .clone()
    }

    fn item(&self, pr: i64) -> Value {
        let status = self.w.status();
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == run_id(pr))
            .unwrap()
            .clone()
    }
}

fn open() -> (&'static str, String, Vec<String>) {
    ("OPEN", reviewed(), vec![reviewed()])
}

fn outcome(saved: &Value, pr: i64) -> Value {
    saved["prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pr"] == pr)
        .unwrap()
        .clone()
}

#[test]
fn a_sync_skips_merged_and_closed_prs_reviews_flags_new_commits_and_undo_skip_sticks() {
    let s = Sync::new([11, 12, 13, 14]);
    let new = |c: &str| format!("{c:0>40}");
    s.reply(
        1,
        &[
            ("MERGED", new("m"), vec![reviewed(), new("m")]),
            ("CLOSED", reviewed(), vec![reviewed()]),
            ("OPEN", new("c2"), vec![reviewed(), new("c1"), new("c2")]),
            open(),
        ],
        4900,
    );
    let saved = s.sync();
    let calls = s.calls();
    assert_eq!(calls.len(), 1);
    for (i, pr) in [11, 12, 13, 14].iter().enumerate() {
        assert!(
            calls[0].contains(&format!(
                r#"p{i}: repository(owner: "example-org", name: "example-repo") {{ pullRequest(number: {pr})"#
            )),
            "{}",
            calls[0]
        );
    }
    assert_eq!(saved["result"], "done");
    assert_eq!(saved["calls"], 1);
    assert_eq!(saved["asked"], 4);
    assert_eq!(
        saved["message"],
        "1 merged and skipped, 1 closed and skipped, 1 with new commits"
    );
    assert_eq!(saved["counts"]["open"], 1);
    assert_eq!(
        saved["rate_limit"],
        json!({"limit": 5000, "remaining": 4900, "reset_at": "2031-07-27T02:00:00Z", "cost": 1})
    );
    assert_eq!(outcome(&saved, 13)["new_commits"], 2);
    assert_eq!(s.mark(11).as_deref(), Some("merged\n"));
    assert_eq!(s.mark(12).as_deref(), Some("closed\n"));
    assert_eq!(s.mark(13), None);
    assert!(s.w.state.join("sync/last.json").exists());

    // The lists show the merged PR's review as done, with the word merged, and the open PR's new commits.
    let merged = s.review(11);
    assert_eq!(merged["needs_you"], false);
    assert_eq!(merged["skip_reason"], "merged");
    assert_eq!(merged["pr_state"], "merged");
    assert_eq!(s.item(11)["group"], "done");
    assert!(s.item(11)["detail"].as_str().unwrap().ends_with("· merged"));
    let moved = s.review(13);
    assert_eq!(moved["needs_you"], true);
    assert_eq!(moved["new_commits"], 2);
    assert_eq!(moved["pr_head_sha"], new("c2"));
    assert!(
        s.item(13)["detail"]
            .as_str()
            .unwrap()
            .ends_with("· 2 new commits since review"),
        "{}",
        s.item(13)["detail"]
    );
    let status = s.w.status();
    assert_eq!(status["sync"]["last"]["result"], "done");
    assert!(status["sync"]["last"].get("prs").is_none());
    // A merged PR is not asked about again.
    assert_eq!(status["sync"]["to_ask"], 3);

    // Undo skip stays undone: the merged PR is not asked again, and the closed one is not skipped again.
    s.w.ok(&["skip", &run_id(11), "--undo"]);
    s.w.ok(&["skip", &run_id(12), "--undo"]);
    s.reply(
        2,
        &[
            ("CLOSED", reviewed(), vec![reviewed()]),
            ("OPEN", new("c2"), vec![reviewed(), new("c1"), new("c2")]),
            open(),
        ],
        4899,
    );
    let again = s.sync();
    assert_eq!(s.calls().len(), 2);
    assert!(!s.calls()[1].contains("number: 11)"));
    assert_eq!(outcome(&again, 11)["outcome"], "not_asked");
    assert_eq!(outcome(&again, 12)["outcome"], "closed");
    assert_eq!(again["message"], "1 closed, 1 with new commits");
    assert_eq!(s.mark(11), None);
    assert_eq!(s.mark(12), None);
    assert_eq!(s.review(11)["needs_you"], true);
}

#[test]
fn a_closed_pr_that_reopens_gets_its_review_back_and_skip_closed_off_leaves_closed_prs_alone() {
    let s = Sync::new([12]);
    s.reply(1, &[("CLOSED", reviewed(), vec![reviewed()])], 4900);
    s.sync();
    assert_eq!(s.mark(12).as_deref(), Some("closed\n"));
    s.reply(2, &[open()], 4900);
    let saved = s.sync();
    assert_eq!(outcome(&saved, 12)["outcome"], "reopened");
    assert_eq!(s.mark(12), None);

    let s = Sync::new([12]);
    s.w.set_config("[repos.", "[sync]\nskip_closed = false\n\n[repos.");
    s.reply(1, &[("CLOSED", reviewed(), vec![reviewed()])], 4900);
    let saved = s.sync();
    assert_eq!(outcome(&saved, 12)["outcome"], "closed");
    assert_eq!(s.mark(12), None);
    assert_eq!(s.review(12)["pr_state"], "closed");
}

#[test]
fn a_sync_leaves_alone_a_posted_review_and_a_removed_one_and_never_posts() {
    let s = Sync::new([11, 12]);
    let run = s.w.state.join("runs").join(run_id(11));
    fs::write(
        run.join("submit.json"),
        json!({"status": "posted", "request": {"event": "APPROVE"}, "response": {}}).to_string(),
    )
    .unwrap();
    s.w.ok(&["remove", &run_id(12)]);
    s.reply(1, &[("MERGED", reviewed(), vec![reviewed()])], 4900);
    let saved = s.sync();
    assert_eq!(saved["asked"], 1);
    assert_eq!(outcome(&saved, 11)["outcome"], "merged");
    assert_eq!(s.mark(11), None);
    assert!(!s.calls()[0].contains("number: 12)"));
    // The only gh call is the GraphQL read: no mutation, no REST write.
    assert!(!s.calls()[0].contains("mutation"));
}

#[test]
fn ninety_prs_take_two_reads_and_one_pr_github_cannot_find_fails_alone() {
    let s = Sync::new(1..=90);
    let first: Vec<_> = (1..=50).map(|_| open()).collect();
    s.reply(1, &first, 4900);
    // GitHub answers the second read with one PR missing, and gh exits 1 for the error in it.
    let mut data = json!({"rateLimit": {"limit": 5000, "remaining": 4899, "resetAt": "2031-07-27T02:00:00Z", "cost": 1}});
    for i in 0..40 {
        data[format!("p{i}")] = json!({"pullRequest": {"state": "OPEN", "headRefOid": reviewed(), "commits": {"nodes": [{"commit": {"oid": reviewed()}}]}}});
    }
    data["p3"] = Value::Null;
    let answer = json!({"data": data, "errors": [{"type": "NOT_FOUND", "path": ["p3"], "message": "Could not resolve to a Repository"}]});
    s.raw(
        2,
        &answer.to_string(),
        "gh: Could not resolve to a Repository\n",
        1,
    );
    let saved = s.sync();
    let calls = s.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].contains("p49:") && !calls[0].contains("p50:"));
    assert!(calls[1].contains("p39:") && !calls[1].contains("p40:"));
    assert_eq!(saved["result"], "partial");
    assert_eq!(saved["counts"]["error"], 1);
    assert_eq!(saved["counts"]["open"], 89);
    assert_eq!(saved["rate_limit"]["cost"], 2);
    let missing = outcome(&saved, 54);
    assert_eq!(missing["outcome"], "error");
    assert_eq!(missing["error"], "Could not resolve to a Repository");
    assert_eq!(saved["message"], "1 couldn't be read");
}

#[test]
fn a_used_up_rate_limit_stops_the_sync_saves_why_and_fails() {
    let s = Sync::new(1..=60);
    s.raw(
        1,
        "",
        "gh: API rate limit exceeded for user ID 1. (HTTP 403)\n",
        1,
    );
    let out = s.w.run(&["sync"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("whooper-sync: gh: API rate limit exceeded"),
        "{err}"
    );
    // The second read is not tried.
    assert_eq!(s.calls().len(), 1);
    let saved = read_json(&s.w.state.join("sync/last.json"));
    assert_eq!(saved["result"], "failed");
    assert_eq!(saved["counts"]["error"], 60);
    assert_eq!(
        outcome(&saved, 60)["error"],
        "not read: gh: API rate limit exceeded for user ID 1. (HTTP 403)"
    );
    assert_eq!(s.mark(1), None);

    // Few points left after the first read stop the sync before the second.
    let s = Sync::new(1..=60);
    let first: Vec<_> = (1..=50).map(|_| open()).collect();
    s.reply(1, &first, 20);
    let saved = s.sync();
    assert_eq!(s.calls().len(), 1);
    assert_eq!(saved["result"], "partial");
    assert_eq!(saved["counts"]["error"], 10);
    assert_eq!(
        saved["errors"],
        json!(["not read: GitHub's rate limit has 20 points left until 2031-07-27T02:00:00Z"])
    );
}

#[test]
fn syncs_never_overlap_each_other_or_a_select() {
    let s = Sync::new([12]);
    fs::write(s.w.fakes.join("sleep"), "1").unwrap();
    for n in 1..=2 {
        s.reply(n, &[open()], 4900);
    }
    let spawn = || {
        s.w.command(&["sync"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let (mut a, mut b) = (spawn(), spawn());
    wait_for("a sync's gh call", || {
        s.w.fakes.join("calls/1.graphql").exists()
    });
    // A select waits for the sync that runs.
    let poll = s.w.state.join("poll");
    fs::create_dir_all(&poll).unwrap();
    fs::write(poll.join("20310727T010000Z.json"), r#"{"items": []}"#).unwrap();
    s.w.ok(&["select"]);
    assert!(
        fs::read_to_string(s.w.fakes.join("log"))
            .unwrap()
            .starts_with("start 1\nend 1\n")
    );
    assert!(a.wait().unwrap().success() && b.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(s.w.fakes.join("log")).unwrap(),
        "start 1\nend 1\nstart 2\nend 2\n"
    );
}

#[test]
fn a_round_starts_with_a_sync_and_goes_on_when_it_fails() {
    let s = Sync::new([12]);
    s.raw(1, "", "gh: Bad credentials (HTTP 401)\n", 1);
    let out = s.w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = printed.lines().collect();
    assert!(
        lines[0].ends_with("sync failed: gh: Bad credentials (HTTP 401)"),
        "{printed}"
    );
    assert!(lines[1].ends_with(" poll"), "{printed}");
    assert_eq!(s.calls().len(), 1);
}

/// A [schedule] whose only day is three days from today, so whooper run starts no round meanwhile.
fn not_today(s: &Sync) {
    let day = jiff::Zoned::now()
        .date()
        .checked_add(jiff::Span::new().days(3))
        .unwrap();
    let name = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
        [day.weekday().to_monday_zero_offset() as usize];
    s.w.set_config(
        r#"days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]"#,
        &format!("days = [\"{name}\"]"),
    );
}

/// Moves the last sync's start back by seconds, as if that much time had passed.
fn age_last_sync(s: &Sync, seconds: i64) {
    let path = s.w.state.join("sync/last.json");
    let mut saved = read_json(&path);
    let started: jiff::Timestamp = saved["started_at"].as_str().unwrap().parse().unwrap();
    saved["started_at"] = json!((started - jiff::SignedDuration::from_secs(seconds)).to_string());
    fs::write(&path, saved.to_string()).unwrap();
}

#[test]
fn whooper_run_syncs_every_interval_outside_the_schedule_hours_and_not_at_0() {
    let s = Sync::new([12]);
    not_today(&s);
    s.w.set_config("[repos.", "[sync]\ninterval_minutes = 1\n\n[repos.");
    for n in 1..=3 {
        s.reply(n, &[open()], 4900);
    }
    let mut run =
        s.w.command(&["run"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
    // The first sync comes at once, with no round.
    wait_for("the first sync", || s.calls().len() == 1);
    wait_for("its last.json", || {
        s.w.state.join("sync/last.json").exists()
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(s.calls().len(), 1);
    assert!(!s.w.state.join("rounds.jsonl").exists());
    // A minute later, by the last sync's clock, comes the next.
    age_last_sync(&s, 61);
    wait_for("the second sync", || s.calls().len() == 2);
    // At 0, none.
    s.w.set_config(
        "interval_minutes = 1\n\n[repos.",
        "interval_minutes = 0\n\n[repos.",
    );
    wait_for("the second sync's last.json", || {
        let saved = read_json(&s.w.state.join("sync/last.json"));
        let started: jiff::Timestamp = saved["started_at"].as_str().unwrap().parse().unwrap();
        jiff::Timestamp::now() - jiff::SignedDuration::from_secs(30) < started
    });
    age_last_sync(&s, 3600);
    let quiet = Instant::now() + Duration::from_secs(5);
    while Instant::now() < quiet {
        assert_eq!(s.calls().len(), 2);
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc_kill(run.id() as i32, 15) };
    assert_eq!(run.wait().unwrap().code(), Some(130));
}

#[test]
fn the_sync_settings_have_defaults_and_refuse_a_negative_interval() {
    let w = Whooper::new();
    let got: Value = serde_json::from_str(&w.ok(&["settings", "get"])).unwrap();
    assert_eq!(
        got["sync"],
        json!({"interval_minutes": 15, "skip_closed": true})
    );
    w.ok(&[
        "settings",
        "set",
        r#"{"sync": {"skip_closed": false, "interval_minutes": 0}}"#,
    ]);
    let text = fs::read_to_string(&w.config).unwrap();
    assert!(
        text.contains("[sync]\nskip_closed = false\ninterval_minutes = 0"),
        "{text}"
    );
    let out = w.run(&["settings", "set", r#"{"sync": {"interval_minutes": -1}}"#]);
    assert_eq!(out.status.code(), Some(1));
    w.set_config("interval_minutes = 0", "interval_minutes = 2.5");
    let out = w.run(&["status"]);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("[sync] interval_minutes takes a whole number")
    );
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, signal: i32) -> i32;
}

/// A review's place in its stack: position, size, parent, and children.
type Place = (i64, i64, Value, Value);

/// Each review's stack in whooper reviews, by PR, or None.
fn stacks(w: &Whooper) -> Vec<(i64, Option<Place>)> {
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let mut out: Vec<_> = listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let s = &r["stack"];
            (
                r["pr"].as_i64().unwrap(),
                s.is_object().then(|| {
                    (
                        s["position"].as_i64().unwrap(),
                        s["size"].as_i64().unwrap(),
                        s["parent"].clone(),
                        s["children"].clone(),
                    )
                }),
            )
        })
        .collect();
    out.sort_by_key(|(pr, _)| *pr);
    out
}

#[test]
fn a_sync_reads_each_prs_branches_and_the_lists_give_the_stacks_among_their_prs() {
    // 11 <- 12 <- 13 and 11 <- 16, by base branch; 14 alone; 15's head is in a fork, so though its
    // base is 12's head it is no PR's child.
    let s = Sync::new([11, 12, 13, 14, 15, 16]);
    s.reply_branches(
        1,
        &[
            ("main", "a", false),
            ("a", "b", false),
            ("b", "c", false),
            ("main", "d", false),
            ("b", "e", true),
            ("a", "f", false),
        ],
    );
    let saved = s.sync();
    assert!(s.calls()[0].contains("baseRefName headRefName isCrossRepository"));
    assert_eq!(
        saved["branches"][format!("{REPO}#12")],
        json!({"state": "open", "base_ref": "a", "head_ref": "b", "fork": false})
    );
    let name = |pr: i64| json!(format!("{REPO}#{pr}"));
    // Bottom to top, depth first, a PR's children by number: 11, 12, 13, then 16.
    assert_eq!(
        stacks(&s.w),
        vec![
            (11, Some((1, 4, Value::Null, json!([name(12), name(16)])))),
            (12, Some((2, 4, name(11), json!([name(13)])))),
            (13, Some((3, 4, name(12), json!([])))),
            (14, None),
            (15, None),
            (16, Some((4, 4, name(11), json!([])))),
        ]
    );
    let listed: Value = serde_json::from_str(&s.w.ok(&["reviews"])).unwrap();
    let thirteen = listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pr"] == 13)
        .unwrap();
    assert_eq!(thirteen["stack"]["id"], name(11));
    assert_eq!(thirteen["stack"]["bottom_base_ref"], "main");
    // whooper status gives each PR's newest review the same place.
    assert_eq!(s.review(12)["stack"]["position"], 2);
    assert!(s.w.status()["sync"]["last"].get("branches").is_none());

    // Removing 13 leaves a stack of three in Reviews and 13 alone in Past reviews; the next sync,
    // which no longer asks about 13, keeps its branches.
    s.w.ok(&["remove", &run_id(13)]);
    s.reply_branches(
        2,
        &[
            ("main", "a", false),
            ("a", "b", false),
            ("main", "d", false),
            ("b", "e", true),
            ("a", "f", false),
        ],
    );
    let saved = s.sync();
    assert!(!s.calls()[1].contains("number: 13)"));
    assert_eq!(saved["branches"][format!("{REPO}#13")]["head_ref"], "c");
    let after = stacks(&s.w);
    assert_eq!(
        after[0],
        (11, Some((1, 3, Value::Null, json!([name(12), name(16)]))))
    );
    assert_eq!(after[2], (13, None));
    assert_eq!(after[5].1.as_ref().unwrap().0, 3);
}

#[test]
fn before_any_sync_the_lists_take_the_stack_a_request_read() {
    let s = Sync::new([20, 21, 22]);
    let entry = |pr: i64, base: &str, head: &str| json!({"repo": REPO, "pr": pr, "state": "open", "base_ref": base, "head_ref": head});
    let prs = json!([
        entry(20, "main", "g"),
        entry(21, "g", "h"),
        entry(23, "h", "i")
    ]);
    for (pr, position) in [(20, 1), (21, 2)] {
        let path = s.w.state.join("runs").join(run_id(pr)).join("run.json");
        let mut item: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        item["stack"] = json!({"position": position, "size": 3, "prs": prs});
        fs::write(&path, item.to_string()).unwrap();
    }
    // 23, which the request read, has no review in the lists, so the stack the lists show is 20 and 21.
    let name = |pr: i64| json!(format!("{REPO}#{pr}"));
    assert_eq!(
        stacks(&s.w),
        vec![
            (20, Some((1, 2, Value::Null, json!([name(21)])))),
            (21, Some((2, 2, name(20), json!([])))),
            (22, None),
        ]
    );
}

#[test]
fn a_sync_saves_each_prs_details_for_the_pr_tab_from_the_same_read() {
    let s = Sync::new([11, 12]);
    let mut data = json!({"rateLimit": {"limit": 5000, "remaining": 4900, "resetAt": "2031-07-27T02:00:00Z", "cost": 1}});
    for (i, label) in ["backend", "docs"].iter().enumerate() {
        data[format!("p{i}")] = json!({"pullRequest": {"state": "OPEN", "headRefOid": reviewed(),
            "baseRefName": "main", "headRefName": format!("sam/{label}"), "isCrossRepository": false,
            "commits": {"nodes": [{"commit": {"oid": reviewed()}}]},
            "body": format!("About {label}."), "labels": {"nodes": [{"name": label}]},
            "checksAt": {"nodes": [{"commit": {"oid": reviewed(), "statusCheckRollup": {"state": "SUCCESS",
                "contexts": {"totalCount": 1, "nodes": [{"__typename": "StatusContext", "context": "ci/build",
                "state": "SUCCESS", "targetUrl": null, "description": null}]}}}}]}}});
    }
    // 11's description shows an image, which the first sync downloads.
    data["p0"]["pullRequest"]["bodyHTML"] =
        json!(r#"<img src="https://private-user-images.githubusercontent.com/1/2-a.png?jwt=1">"#);
    s.w.fake("curl", FAKE_CURL);
    s.raw(1, &json!({"data": data}).to_string(), "", 0);
    s.sync();
    let calls = s.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains("statusCheckRollup"), "{}", calls[0]);
    for (pr, label) in [(11, "backend"), (12, "docs")] {
        let details = read_json(
            &s.w.state
                .join("runs")
                .join(run_id(pr))
                .join("pr-details.json"),
        );
        assert_eq!(details["labels"], json!([label]));
        assert_eq!(details["body"], format!("About {label}."));
        assert_eq!(details["checks"]["items"][0]["state"], "passed");
    }
    let run = s.w.state.join("runs").join(run_id(11));
    let curl_calls = || {
        fs::read_to_string(s.w.fakes.join("curl-calls"))
            .unwrap_or_default()
            .matches("-q -g ")
            .count()
    };
    assert_eq!(curl_calls(), 1);
    assert!(run.join("description/1.png").is_file());

    // A sync that finds the same body keeps the images saved, though GitHub signed them anew.
    data["p0"]["pullRequest"]["bodyHTML"] =
        json!(r#"<img src="https://private-user-images.githubusercontent.com/1/2-a.png?jwt=2">"#);
    s.raw(2, &json!({"data": data}).to_string(), "", 0);
    s.sync();
    assert_eq!(curl_calls(), 1);
    assert!(run.join("description/1.png").is_file());

    // One that finds the body changed downloads them again.
    data["p0"]["pullRequest"]["body"] = json!("About backend, edited.");
    s.raw(3, &json!({"data": data}).to_string(), "", 0);
    s.sync();
    assert_eq!(curl_calls(), 2);
    assert_eq!(
        read_json(&run.join("description/description.json"))["body"],
        "About backend, edited."
    );
}
