//! Black-box tests of a review with several sessions of its agent ([review] sessions): the sessions run
//! at once, each in its own worktrees and folder with its own setup and teardown, as one of the reviews
//! a round runs at once; their findings merge by place, and a check session settles a disputed one,
//! the checks at once, one in each session's worktrees; the poll model decides near comments the rules
//! leave apart.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use crate::parallel::{fake_prs, gated, lines};
use serde_json::{Value, json};

/// Each session's agent writes its WHOOPER_RUN_ID to <agents>/order: the review's run ID, and for a
/// second session the run ID with -s2.
#[test]
fn two_sessions_of_a_review_run_at_once_and_take_one_of_the_reviews_at_once() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 2\n");
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    // One review at a time, with two sessions each: the first review's two agents run until the test
    // sees both at once.
    fake_prs(&w, &[12, 13], 1, &gated(&agents, &gate));
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    let mut status = Value::Null;
    wait_for("both sessions of the first review to run", || {
        let running = fs::read_dir(agents.join("running")).map_or(0, |d| d.count());
        if running == 2 {
            status = w.status();
        }
        running == 2 || round.0.try_wait().unwrap().is_some()
    });
    // Two agents run, for one review.
    assert_eq!(
        status["round"]["reviewing"].as_array().map(Vec::len),
        Some(1),
        "{status}"
    );
    fs::write(&gate, "").unwrap();
    assert_eq!(
        ends(&mut round, 60),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let counts: Vec<usize> = lines(&agents.join("counts"))
        .iter()
        .map(|c| c.parse().unwrap())
        .collect();
    assert_eq!(counts.len(), 4);
    assert_eq!(counts.iter().max(), Some(&2), "{counts:?}");
    // The first review's two sessions start before the second review's.
    let order = lines(&agents.join("order"));
    let mut first: Vec<&str> = order[..2].iter().map(String::as_str).collect();
    first.sort();
    let run_id = first[0].to_string();
    assert_eq!(first, [run_id.clone(), format!("{run_id}-s2")]);
    let run = w.state.join("runs").join(&run_id);
    let record = read_json(&run.join("sessions.json"));
    assert_eq!((&record["count"], &record["of"]), (&json!(2), &json!(2)));
    // Each session read the PR in worktrees of its own.
    let head_of = |n: usize| {
        let prompt = fs::read_to_string(run.join(format!("sessions/{n}/prompt.md"))).unwrap();
        prompt
            .lines()
            .find(|l| l.starts_with("- Head: "))
            .unwrap()
            .to_string()
    };
    assert_ne!(head_of(1), head_of(2));
}

/// A finding at line 40, lines of 50 in app.py, each changed.
fn changed_file() -> (String, String) {
    let base: String = (1..=50).map(|i| format!("x{i}\n")).collect();
    let head: String = (1..=50).map(|i| format!("y{i}\n")).collect();
    (base, head)
}

/// claude's answer line for a review with structured output.
fn answer(output: Value) -> String {
    json!({"type": "result", "subtype": "success", "total_cost_usd": 0.5, "duration_ms": 60000,
           "num_turns": 3, "structured_output": output})
    .to_string()
}

fn finding(id: &str, line: i64, title: &str) -> Value {
    json!({"id": id, "path": "app.py", "line": line, "side": "RIGHT", "title": title,
           "draft": format!("{title}. Could this return 400?"), "kind": "caller_visible_bug"})
}

#[test]
fn two_sessions_merge_their_findings_by_place_and_a_check_settles_a_disputed_one() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 2\n");
    let (base, head) = changed_file();
    let (item, _) = w.pull_request(&[("app.py", &base)], &[("app.py", &head)]);
    // Each session runs the setup script with its own run ID and worktree, and the teardown after.
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let scripts = w.root().join("scripts.log");
    let dir = w.config.parent().unwrap().to_path_buf();
    script(
        &dir.join("setup.sh"),
        &format!(
            "echo \"setup $WHOOPER_RUN_ID $WHOOPER_HEAD\" >> '{}'\necho \"Database for $WHOOPER_RUN_ID\"",
            scripts.display()
        ),
    );
    script(
        &dir.join("teardown.sh"),
        &format!(
            "echo \"teardown $WHOOPER_RUN_ID\" >> '{}'",
            scripts.display()
        ),
    );
    let one = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Ran TestList at head: a bad cursor returns 500."},
        "findings": [finding("f1", 10, "A bad cursor returns 500"),
                     finding("f2", 40, "An empty cursor pages from the start")]});
    let two = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Ran the list test."},
        "findings": [finding("f1", 12, "A malformed cursor gives 500")],
        "dropped": [{"id": "d1", "path": "app.py", "line": 41, "side": "RIGHT", "title": "Empty cursor",
                     "body": "**question:** Does an empty cursor page from the start?",
                     "reason": "TestEmptyCursor passes at head"}]});
    let check = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "approve_once_ci_passes",
        "reason": "Ran TestEmptyCursor at head and base."}, "findings": [],
        "dropped": [{"id": "d1", "path": "app.py", "line": 40, "side": "RIGHT", "title": "Empty cursor",
                     "body": "An empty cursor pages from the start.",
                     "reason": "Page 2 starts after page 1 at both."}]});
    for (name, output) in [("one", one), ("two", two), ("check", check)] {
        fs::write(w.fakes.join(format!("{name}.json")), answer(output)).unwrap();
    }
    // Session 1's overview marks f2's lines ran, but only a check settles a dispute: that label is the
    // session's own word, and a bad session can claim it.
    let claimed = json!({"verdict_reason": "A bad cursor returns 500.", "flow": null,
        "checked": ["Ran TestEmptyCursor."], "not_checked": [],
        "places": [{"id": "p1", "title": "An empty cursor pages from the start", "does": "d", "risk": "r",
                    "check": "c", "evidence": {"kind": "ran", "detail": "Ran TestEmptyCursor: page 2 repeats page 1."},
                    "path": "app.py", "start_line": 38, "end_line": 41}],
        "layers": [{"id": "l1", "title": "app.py", "intent": "i", "read_hint": "read",
                    "ranges": [{"path": "app.py", "start_line": 1, "end_line": 50}]}]});
    fs::write(w.fakes.join("overview-one.json"), claimed.to_string()).unwrap();
    w.fake(
        "claude",
        "case \"$(cat)\" in\n  *\"check-1. Write\"*) f=check ;;\n  *\"sessions/1. Write\"*) f=one ;;\n  *\"sessions/2. Write\"*) f=two ;;\n  *) exit 1 ;;\nesac\nif [ $f = one ]; then cp \"${0%/*}/overview-one.json\" \"$WHOOPER_RUN/overview.json\"; fi\necho \"# log of $f\" > \"$WHOOPER_RUN/log.md\"\npwd > \"$WHOOPER_RUN/cwd.txt\"\ncat \"${0%/*}/$f.json\"",
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());

    // The two sessions' f1, at lines 10 and 12 with one kind, are one comment in session 1's words; the
    // check found session 1's f2, which session 2 left out, does not hold, so it starts left out.
    let findings = read_json(&run.join("findings.json"));
    assert_eq!(findings["approval"]["verdict"], "look_first");
    assert_eq!(
        findings["approval"]["reason"],
        "Ran TestList at head: a bad cursor returns 500."
    );
    let titles: Vec<&str> = findings["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["A bad cursor returns 500"]);
    let left_out = &findings["dropped"][0];
    assert_eq!(left_out["id"], "s1-f2");
    assert_eq!(
        left_out["reason"],
        "Disputed: session 2 left it out (TestEmptyCursor passes at head), and the check found it does not hold: Ran TestEmptyCursor at head and base. Page 2 starts after page 1 at both."
    );
    assert_eq!(findings["dropped"].as_array().unwrap().len(), 1);
    let record = read_json(&run.join("sessions.json"));
    assert_eq!(record["findings"]["s1-f1"]["found_by"], json!([1, 2]));
    assert_eq!(
        record["dropped"]["s1-f2"]["disputed"]["check"],
        json!({"valid": false, "evidence": "Ran TestEmptyCursor at head and base. Page 2 starts after page 1 at both."})
    );
    assert_eq!(record["shown"], 1);
    // The overview that claimed ran is the one the review keeps, and the check ran anyway.
    let kept = read_json(&run.join("overview.json"));
    assert_eq!(kept["places"][0]["evidence"]["kind"], "ran");

    // The check ran in session 1's worktrees; session 2 in its own.
    let cwd = |folder: &str| fs::read_to_string(run.join(folder).join("cwd.txt")).unwrap();
    assert_eq!(cwd("sessions/check-1"), cwd("sessions/1"));
    assert_ne!(cwd("sessions/1"), cwd("sessions/2"));
    let check_prompt = fs::read_to_string(run.join("sessions/check-1/prompt.md")).unwrap();
    assert!(
        check_prompt.contains("Why it left it out: TestEmptyCursor passes at head"),
        "{check_prompt}"
    );
    assert!(check_prompt.contains("with `id` `s1-f2`"), "{check_prompt}");

    // The review's log keeps each session's log.
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    for part in [
        "## Session 1\n\n# log of one",
        "## Session 2\n\n# log of two",
        "- s1-f2 (left out): found by session 1; disputed: session 2 left it out as s2-d1",
    ] {
        assert!(log.contains(part), "{part}: {log}");
    }
    // Each session's prompt names what its own setup printed.
    let run_id = run.file_name().unwrap().to_str().unwrap().to_string();
    let prompt2 = fs::read_to_string(run.join("sessions/2/prompt.md")).unwrap();
    assert!(
        prompt2.contains(&format!("- Repository setup: Database for {run_id}-s2")),
        "{prompt2}"
    );
    let calls = lines(&scripts);
    assert_eq!(calls.len(), 4, "{calls:?}");
    assert!(calls[0].starts_with(&format!("setup {run_id} ")));
    assert!(calls[1].starts_with(&format!("setup {run_id}-s2 ")));
    assert_ne!(calls[0].split(' ').nth(2), calls[1].split(' ').nth(2));
    assert_eq!(
        calls[2..],
        [
            format!("teardown {run_id}"),
            format!("teardown {run_id}-s2")
        ]
    );
    // Each session's cost line reaches the error output.
    assert_eq!(
        err.matches("whooper-review: $0.5 in 1 minutes, 3 turns")
            .count(),
        3,
        "{err}"
    );

    // The activity's check and examples rows fold every check and session, so each line names its own.
    let activity = fs::read_to_string(run.join("activity.jsonl")).unwrap();
    let said = |step: &str| -> Vec<String> {
        activity
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e["step"] == step && e.get("line").is_some())
            .map(|e| e["line"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(said("check"), ["Check s1-f2: it does not hold"]);
    let mut examples = said("examples");
    examples.sort();
    assert_eq!(examples, ["Session 1: done", "Session 2: done"]);

    // whooper show gives the record, with session 2's overview for the page's switch.
    let shown: Value = serde_json::from_str(&w.ok(&["show", &run_id])).unwrap();
    assert_eq!(shown["outcome"], "reviewed");
    assert_eq!(shown["sessions"]["shown"], 1);
    assert_eq!(shown["sessions"]["sessions"][1]["n"], 2);
    assert!(shown["sessions"]["sessions"][1].get("overview").is_some());
    assert!(shown["sessions"]["sessions"][0].get("overview").is_none());
    // Scratch folders of the sessions go; their records stay.
    assert!(!run.join("sessions/2/tmp").exists());
    assert!(run.join("sessions/2/findings.json").exists());
}

#[test]
fn checks_of_disputed_findings_run_at_once_one_in_each_sessions_worktrees() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 2\n");
    let (base, head) = changed_file();
    let (item, _) = w.pull_request(&[("app.py", &base)], &[("app.py", &head)]);
    // Session 1 reports three findings, and session 2 leaves out each at the same place, so each takes
    // a check.
    let one = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Ran the tests."},
        "findings": [finding("f1", 10, "A bad cursor returns 500"),
                     finding("f2", 25, "A zero limit returns every row"),
                     finding("f3", 40, "An empty cursor pages from the start")]});
    let dropped = |id: &str, line: i64| {
        json!({"id": id, "path": "app.py", "line": line, "side": "RIGHT",
        "title": "Not a bug", "body": "**question:** Is it?", "reason": "Its test passes at head"})
    };
    let two = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "approve_once_ci_passes",
        "reason": "Ran the tests."}, "findings": [],
        "dropped": [dropped("d1", 11), dropped("d2", 26), dropped("d3", 41)]});
    let check = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "approve_once_ci_passes",
        "reason": "Ran its test at head and base."}, "findings": [],
        "dropped": [{"id": "d1", "path": "app.py", "line": 10, "side": "RIGHT", "title": "Not a bug",
                     "body": "It holds up.", "reason": "Both runs pass."}]});
    for (name, output) in [("one", one), ("two", two), ("check", check)] {
        fs::write(w.fakes.join(format!("{name}.json")), answer(output)).unwrap();
    }
    // Checks 1 and 2 each wait up to 10 s for the other to start; each check notes how many ran at once.
    let running = w.root().join("running");
    fs::create_dir_all(&running).unwrap();
    w.fake(
        "claude",
        &format!(
            "r='{}'\ncase \"$(cat)\" in\n  *\"check-1. Write\"*) f=check; n=1; other=2 ;;\n  *\"check-2. Write\"*) f=check; n=2; other=1 ;;\n  *\"check-3. Write\"*) f=check; n=3; other= ;;\n  *\"sessions/1. Write\"*) f=one ;;\n  *\"sessions/2. Write\"*) f=two ;;\n  *) exit 1 ;;\nesac\nif [ -n \"$n\" ]; then touch \"$r/$n\"; ls \"$r\" | wc -l | tr -d ' ' >> \"$r.counts\"; if [ -n \"$other\" ]; then for i in $(seq 200); do [ -e \"$r/$other\" ] || [ -e \"$r.done-$other\" ] && break; sleep 0.05; done; fi; pwd > \"$WHOOPER_RUN/cwd.txt\"; fi\necho \"# log of $f\" > \"$WHOOPER_RUN/log.md\"\ncat \"${{0%/*}}/$f.json\"\n[ -n \"$n\" ] && rm \"$r/$n\" && touch \"$r.done-$n\"\nexit 0",
            running.display()
        ),
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    // Checks 1 and 2 ran at once, and no more than the 2 sessions' worth: one after another, each
    // would have counted only itself. The counts, not the time taken, so a busy machine can't fail it.
    let counts: Vec<usize> = lines(&w.root().join("running.counts"))
        .iter()
        .map(|c| c.parse().unwrap())
        .collect();
    assert_eq!(counts.len(), 3);
    assert_eq!(counts.iter().max(), Some(&2), "{counts:?}");
    // Check 1 and 3 ran in session 1's worktrees, check 2 in session 2's.
    let cwd = |folder: &str| fs::read_to_string(run.join(folder).join("cwd.txt")).unwrap();
    let session = |n: usize| {
        read_json(&run.join(format!("sessions/{n}/run.json")))["worktrees"]["head"]
            .as_str()
            .unwrap()
            .to_string()
            + "\n"
    };
    assert_eq!(cwd("sessions/check-1"), session(1));
    assert_eq!(cwd("sessions/check-2"), session(2));
    assert_eq!(cwd("sessions/check-3"), session(1));
    // Every ruling reached the findings: each finding does not hold, so each starts left out.
    let findings = read_json(&run.join("findings.json"));
    assert_eq!(findings["findings"], json!([]));
    let reasons: Vec<&str> = findings["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(
        reasons
            .iter()
            .all(|r| r.contains("the check found it does not hold")),
        "{reasons:?}"
    );
}

#[test]
fn a_check_starts_without_the_untracked_files_a_session_left_in_its_worktrees() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 2\n");
    let (base, head) = changed_file();
    let (item, _) = w.pull_request(&[("app.py", &base)], &[("app.py", &head)]);
    let one = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Ran the tests."}, "findings": [finding("f1", 10, "A bad cursor returns 500")]});
    let two = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "approve_once_ci_passes",
        "reason": "Ran the tests."}, "findings": [],
        "dropped": [{"id": "d1", "path": "app.py", "line": 11, "side": "RIGHT", "title": "Not a bug",
                     "body": "**question:** Is it?", "reason": "Its test passes at head"}]});
    let check = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Ran it at head and base."}, "findings": [], "dropped": []});
    for (name, output) in [("one", one), ("two", two), ("check", check)] {
        fs::write(w.fakes.join(format!("{name}.json")), answer(output)).unwrap();
    }
    // Session 1 copies a probe test into the merge base's worktree, as the review prompt suggests; the
    // check lists what the base worktree holds when it starts.
    w.fake(
        "claude",
        "case \"$(cat)\" in\n  *\"check-1. Write\"*) f=check; ls ../base > \"$WHOOPER_RUN/base.txt\" ;;\n  *\"sessions/1. Write\"*) f=one; echo probe > ../base/probe_test.py ;;\n  *\"sessions/2. Write\"*) f=two ;;\n  *) exit 1 ;;\nesac\necho \"# log of $f\" > \"$WHOOPER_RUN/log.md\"\ncat \"${0%/*}/$f.json\"",
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let listed = fs::read_to_string(run.join("sessions/check-1/base.txt")).unwrap();
    assert!(listed.contains("app.py"), "{listed}");
    assert!(!listed.contains("probe_test.py"), "{listed}");
}

#[test]
fn the_poll_model_decides_whether_near_comments_the_rules_leave_apart_are_the_same() {
    let w = Whooper::new();
    w.set_config("sessions = 1\n", "sessions = 2\n");
    let (base, head) = changed_file();
    let (item, _) = w.pull_request(&[("app.py", &base)], &[("app.py", &head)]);
    let titled = |id: &str, line: i64, kind: &str, title: &str| {
        json!({"id": id, "path": "app.py", "line": line, "side": "RIGHT", "title": title,
               "draft": format!("{title}."), "kind": kind})
    };
    // One problem, worded with few shared words and another kind, 4 lines apart.
    let one = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first",
        "reason": "Read it."}, "findings": [titled("f1", 10, "nit",
        "Mean and the interval now come from two copies of one formula")]});
    let two = json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "approve_once_ci_passes",
        "reason": "Read it."}, "findings": [titled("f1", 14, "other",
        "The mean is now computed twice, here and inside intervalFor")]});
    let same = json!({"pairs": [{"id": "p1", "same": true}]});
    for (name, output) in [("one", one), ("two", two), ("same", same)] {
        fs::write(w.fakes.join(format!("{name}.json")), answer(output)).unwrap();
    }
    w.fake(
        "claude",
        "case \"$(cat)\" in\n  *\"Two sessions of one code review\"*) printf '%s\\n' \"$@\" > \"${0%/*}/judge-args\"; f=same ;;\n  *\"sessions/1. Write\"*) f=one ;;\n  *\"sessions/2. Write\"*) f=two ;;\n  *) exit 1 ;;\nesac\necho \"# log\" > \"$WHOOPER_RUN/log.md\" 2>/dev/null\ncat \"${0%/*}/$f.json\"",
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let findings = read_json(&run.join("findings.json"));
    assert_eq!(
        findings["findings"].as_array().unwrap().len(),
        1,
        "{findings}"
    );
    let record = read_json(&run.join("sessions.json"));
    assert_eq!(record["findings"]["s1-f1"]["found_by"], json!([1, 2]));
    assert!(
        err.contains("poll model found 1 of 1 nearby comment pairs the same"),
        "{err}"
    );
    // It ran on the poll model, with the pair in its prompt, which stays with the review.
    let args = fs::read_to_string(w.fakes.join("judge-args")).unwrap();
    assert!(args.contains("\n--model=poll-model\n"), "{args}");
    let prompt = fs::read_to_string(run.join("sessions/same-findings.prompt.md")).unwrap();
    assert!(
        prompt.contains("app.py line 14 (RIGHT), kind `other`"),
        "{prompt}"
    );
}

/// A review with one session keeps everything in its run directory, as before sessions.
#[test]
fn a_review_with_one_session_has_no_sessions_folder() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert!(!run.join("sessions").exists() && !run.join("sessions.json").exists());
    assert_eq!(fs::read_to_string(run.join("log.md")).unwrap(), "# log\n");
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert!(shown["sessions"].is_null());
}
