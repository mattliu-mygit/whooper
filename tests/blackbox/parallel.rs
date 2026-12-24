//! Black-box tests of a round that runs reviews at once ([review] local_parallel): how many run together and
//! in which order they start, a stop of every one, within Prompting Time's bounds, and what a stopped
//! round reports, a setup script that fails at a cause that stops
//! every review, and the clone's fetches and checkouts, which the reviews take turns at.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

/// Makes PRs prs of sample-org/plain-repo, all at the head of the PR pull_request makes, and has gh
/// list them as review requests in that order, answer the round's look right before a review starts
/// with look.json when a test writes one, answer a sync's read with graphql.json once a test
/// writes it, slackdump an ask channel with no posts, and claude
/// run review, lines of sh, in each review run, which starts in its head worktree and has
/// WHOOPER_RUN_ID, then answer with findings; a poll run finds no asks. Returns the head. The round
/// runs parallel reviews at once, whatever the Mac's load.
pub(crate) fn fake_prs(w: &Whooper, prs: &[i64], parallel: usize, review: &str) -> String {
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let head = read_json(&item)["head_sha"].as_str().unwrap().to_string();
    w.set_config(
        "timeout_minutes = 45\n",
        // The Mac's own load never holds the round below parallel here: busy_load_per_cpu is far above it.
        &format!("timeout_minutes = 45\nlocal_parallel = {parallel}\nbusy_load_per_cpu = 1000\n"),
    );
    let mut urls = String::new();
    for &number in prs {
        let mut p = pr(number, &[LOGIN], vec![]);
        let url = format!("https://github.com/sample-org/plain-repo/pull/{number}");
        p["url"] = json!(url);
        p["repository"]["nameWithOwner"] = json!("sample-org/plain-repo");
        p["headRefOid"] = json!(head);
        fs::write(
            w.fakes
                .join(format!("sample-org-plain-repo-pull-{number}.json")),
            p.to_string(),
        )
        .unwrap();
        urls += &format!("{url}\n");
    }
    fs::write(w.fakes.join("requested"), urls).unwrap();
    fs::write(w.fakes.join("head"), format!("{head}\n")).unwrap();
    w.fake("gh", &format!("case \"$*\" in\n  \"search prs user-review-requested:sam-example --owner sample-org\"*) cat \"${{0%/*}}/requested\" ;;\n  \"search prs \"*) ;;\n{GH_PULL_REQUESTS}  \"api graphql -f query=\"*\"defaultBranchRef {{ name }} pullRequest\"*) if [ -f \"${{0%/*}}/look.json\" ]; then cat \"${{0%/*}}/look.json\"; else cat \"${{0%/*}}/graphql.json\"; fi ;;\n  \"api graphql \"*) cat \"${{0%/*}}/graphql.json\" ;;\n  \"api repos/sample-org/plain-repo/pulls/\"*) cat \"${{0%/*}}/head\" ;;\n  *) exit 1 ;;\nesac"));
    fs::write(w.fakes.join("dump.json"), r#"{"messages": []}"#).unwrap();
    w.fake("slackdump", FAKE_SLACKDUMP);
    fs::write(
        w.fakes.join("answer.json"),
        json!({"type": "result", "subtype": "success", "structured_output": {"asks": [], "not_asks": []}})
            .to_string(),
    )
    .unwrap();
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    fake_review_agent(w, review);
    head
}

/// Has fake_prs's agent run review, lines of sh, in each review run, as counted's or gated's.
pub(crate) fn fake_review_agent(w: &Whooper, review: &str) {
    w.fake(
        "claude",
        &format!(
            "case \"$PWD\" in\n  */head)\n{review}\n  cat \"${{0%/*}}/result.json\" ;;\n  *) cat \"${{0%/*}}/answer.json\" ;;\nesac"
        ),
    );
}

/// A review run's lines of sh that count the review runs running as it starts, in <folder>/counts,
/// add its run ID to <folder>/order, and run for seconds.
pub(crate) fn counted(folder: &Path, seconds: f64) -> String {
    let d = folder.display();
    format!(
        "mkdir -p '{d}/running'\ntouch \"{d}/running/$WHOOPER_RUN_ID\"\nls '{d}/running' | wc -l | tr -d ' ' >> '{d}/counts'\necho \"$WHOOPER_RUN_ID\" >> '{d}/order'\nsleep {seconds}\nrm \"{d}/running/$WHOOPER_RUN_ID\""
    )
}

/// counted's agent, which runs until the file gate exists, or 10 minutes, instead of for a set time,
/// so a test that checks two reviews run at once does not depend on how fast a loaded Mac starts them.
pub(crate) fn gated(folder: &Path, gate: &Path) -> String {
    let (d, g) = (folder.display(), gate.display());
    format!(
        "mkdir -p '{d}/running'\ntouch \"{d}/running/$WHOOPER_RUN_ID\"\nls '{d}/running' | wc -l | tr -d ' ' >> '{d}/counts'\necho \"$WHOOPER_RUN_ID\" >> '{d}/order'\nn=0; while [ ! -e '{g}' ] && [ $n -lt 6000 ]; do sleep 0.1; n=$((n+1)); done\nrm \"{d}/running/$WHOOPER_RUN_ID\""
    )
}

pub(crate) fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// The PRs whose reviews the round's log says it started, in order.
pub(crate) fn started_reviews(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|l| l.strip_prefix("--- review "))
        .map(|l| l.split(' ').next().unwrap().to_string())
        .collect()
}

/// The PRs of items/selected.jsonl, in the order select chose them.
fn selected(w: &Whooper) -> Vec<String> {
    lines(&w.state.join("items/selected.jsonl"))
        .iter()
        .map(|l| {
            let item: Value = serde_json::from_str(l).unwrap();
            format!("{}#{}", item["repo"].as_str().unwrap(), item["pr"])
        })
        .collect()
}

/// Each review in last-round.json as (PR, outcome), sorted, since reviews run at once end in any order.
fn outcomes(w: &Whooper) -> Vec<(String, String)> {
    let last = read_json(&w.state.join("last-round.json"));
    let mut all: Vec<(String, String)> = last["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["pr"].as_str().unwrap().to_string(),
                r["outcome"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    all.sort();
    all
}

#[test]
fn a_round_starts_the_next_review_once_a_review_wrote_its_findings_while_its_cleanup_runs() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let d = agents.display();
    // One review at a time; the first review's teardown waits up to 20 s for the second's agent.
    fake_prs(
        &w,
        &[12, 13],
        1,
        &format!("mkdir -p '{d}/started'; touch \"{d}/started/$WHOOPER_RUN_ID\""),
    );
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nteardown = \"teardown.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("teardown.sh"),
        &format!(
            "if mkdir '{d}/first-teardown' 2>/dev/null; then\n  for i in $(seq 400); do [ \"$(ls '{d}/started' | wc -l)\" -ge 2 ] && {{ echo saw >> '{d}/teardowns'; exit 0; }}; sleep 0.05; done\n  echo alone >> '{d}/teardowns'\nfi"
        ),
    );
    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{printed}");
    wait_for("the first review's teardown", || {
        agents.join("teardowns").exists()
    });
    assert_eq!(lines(&agents.join("teardowns")), ["saw"], "{printed}");
    assert_eq!(
        outcomes(&w),
        [
            (
                "sample-org/plain-repo#12".to_string(),
                "reviewed".to_string()
            ),
            (
                "sample-org/plain-repo#13".to_string(),
                "reviewed".to_string()
            )
        ]
    );
}

#[test]
fn a_round_runs_parallel_reviews_at_once_in_the_order_it_chose_them_and_no_more() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    let prs = [12, 13, 14, 15];
    // The first two reviews' agents run until the test sees both at once, however slowly a loaded Mac
    // starts them; the gate then lets every review end.
    let head = fake_prs(&w, &prs, 2, &gated(&agents, &gate));
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    // While two run, the round lists both, and each has its row in Reviewing, which says its step.
    let rows = |status: &Value| {
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["group"] == "reviewing" && i["dot"] == "running")
            .count()
    };
    let mut two = Value::Null;
    wait_for("two reviews to run", || {
        let agents_running = fs::read_dir(agents.join("running")).map_or(0, |d| d.count());
        let status = w.status();
        let running = agents_running == 2
            && status["round"]["reviewing"].as_array().map_or(0, Vec::len) == 2
            && rows(&status) == 2;
        if running {
            two = status;
        }
        running || round.0.try_wait().unwrap().is_some()
    });
    assert_eq!(two["agent"]["words"], "Reviewing 2 PRs", "{two}");
    fs::write(&gate, "").unwrap();
    assert_eq!(
        ends(&mut round, 300),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(started_reviews(&text), selected(&w), "{text}");
    assert_eq!(selected(&w).len(), 4);
    let counts: Vec<usize> = lines(&agents.join("counts"))
        .iter()
        .map(|c| c.parse().unwrap())
        .collect();
    assert_eq!(counts.len(), 4, "{text}");
    assert_eq!(counts.iter().max(), Some(&2), "{counts:?} {text}");
    let expected: Vec<(String, String)> = prs
        .iter()
        .map(|n| (format!("sample-org/plain-repo#{n}"), "reviewed".to_string()))
        .collect();
    assert_eq!(outcomes(&w), expected);
    let last = read_json(&w.state.join("last-round.json"));
    assert_eq!(
        (&last["result"], &last["selected"]),
        (&json!("done"), &json!(4))
    );
    // Each PR's record says done, with no failure, and each review sent its notice.
    for n in prs {
        let record = read_json(&w.state.join(format!(
            "prs/sample-org-plain-repo-{n}/{head}.first_review.json"
        )));
        assert_eq!(
            (&record["status"], &record["failures"]),
            (&json!("done"), &json!(0))
        );
    }
    let notices = fs::read_to_string(w.root().join("notifications.log")).unwrap();
    assert_eq!(
        notices
            .matches("Whooper reviewed sample-org/plain-repo#")
            .count(),
        4
    );
    // Each review's error output comes out whole, its lines marked with its PR.
    assert!(text.contains("[sample-org/plain-repo#15] "), "{text}");
    assert!(!w.state.join("round.lock").exists());
}

#[test]
fn a_stop_of_whooper_run_ends_every_review_its_round_runs_before_prompting_times_sigkill() {
    // Each review run ignores TERM, so each review's stop takes the 4 seconds of a SIGKILL; the stops run
    // side by side, so the run still ends within Prompting Time's 5 seconds on a Mac that isn't loaded.
    let w = Whooper::new();
    let pids = w.root().join("pids");
    fs::create_dir_all(&pids).unwrap();
    let prs = [12, 13, 14];
    fake_prs(
        &w,
        &prs,
        3,
        &format!(
            "echo $$ > '{}/'\"$WHOOPER_RUN_ID\"\ntrap '' TERM\nexec sleep 600",
            pids.display()
        ),
    );
    let log = w.root().join("log");
    let mut run = w.start(&["run"], &log);
    wait_for("three review runs to start", || {
        fs::read_dir(&pids).unwrap().count() == 3 || run.0.try_wait().unwrap().is_some()
    });
    let mut started: Vec<(String, i32)> =
        vec![("round".into(), pid_in(&w.state.join("round.lock/pid")))];
    for n in prs {
        started.push((
            format!("review of #{n}"),
            pid_in(&w.state.join(format!("locks/sample-org-plain-repo-{n}/pid"))),
        ));
    }
    for entry in fs::read_dir(&pids).unwrap() {
        let path = entry.unwrap().path();
        started.push((format!("run {}", path.display()), pid_in(&path)));
    }
    assert_eq!(
        read_json(&w.state.join("round.lock/round.json"))["reviewing"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    // Nothing whooper run started may outlive it, and the review runs' stops run side by side: each
    // waits out proc::TERM_GRACE (4 s) before its SIGKILL, so stops one after another would end the
    // runs at least 4 s apart, and the three at least 8 s apart. How long the whole stop takes is
    // bounded generously, since a loaded Mac stretches it past Prompting Time's 5 seconds.
    let runs: Vec<i32> = started
        .iter()
        .filter(|(n, _)| n.starts_with("run "))
        .map(|&(_, p)| p)
        .collect();
    let mut ended: Vec<Option<Instant>> = vec![None; runs.len()];
    let stopped = Instant::now();
    unsafe { libc::killpg(run.0.id() as i32, libc::SIGTERM) };
    let mut exited = None;
    while stopped.elapsed() < std::time::Duration::from_secs(60) {
        for (at, &pid) in ended.iter_mut().zip(&runs) {
            if at.is_none() && !alive(pid) {
                *at = Some(Instant::now());
            }
        }
        if let Some(status) = run.0.try_wait().unwrap() {
            exited = status.code();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let took = stopped.elapsed();
    let left: Vec<&str> = started
        .iter()
        .filter(|(_, p)| running(*p))
        .map(|(n, _)| n.as_str())
        .collect();
    for (_, pid) in &started {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::kill(*pid, libc::SIGKILL);
        }
    }
    assert_eq!(
        (exited, left),
        (Some(130), Vec::<&str>::new()),
        "after {took:?}: {}",
        fs::read_to_string(&log).unwrap()
    );
    let ended: Vec<Instant> = ended
        .into_iter()
        .map(|at| at.unwrap_or(stopped + took))
        .collect();
    let spread = *ended.iter().max().unwrap() - *ended.iter().min().unwrap();
    assert!(
        spread < std::time::Duration::from_secs(6),
        "the review runs ended {spread:?} apart, so their stops ran one after another"
    );
}

#[test]
fn a_stopped_round_reports_every_review_it_ran_as_interrupted() {
    let w = Whooper::new();
    let pids = w.root().join("pids");
    fs::create_dir_all(&pids).unwrap();
    let prs = [12, 13, 14];
    fake_prs(
        &w,
        &prs,
        3,
        &format!(
            "echo $$ > '{}/'\"$WHOOPER_RUN_ID\"\nexec sleep 600",
            pids.display()
        ),
    );
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    wait_for("three review runs to start", || {
        fs::read_dir(&pids).unwrap().count() == 3 || round.0.try_wait().unwrap().is_some()
    });
    unsafe { libc::killpg(round.0.id() as i32, libc::SIGTERM) };
    assert_eq!(
        ends(&mut round, 60),
        Some(130),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let interrupted: Vec<(String, String)> = prs
        .iter()
        .map(|n| {
            (
                format!("sample-org/plain-repo#{n}"),
                "interrupted".to_string(),
            )
        })
        .collect();
    assert_eq!(outcomes(&w), interrupted);
    assert_eq!(
        read_json(&w.state.join("last-round.json"))["result"],
        "interrupted"
    );
    assert!(!w.state.join("round.lock").exists());
    for entry in fs::read_dir(&pids).unwrap() {
        assert!(ends_within(pid_in(&entry.unwrap().path()), 30));
    }
}

#[test]
fn a_setup_script_that_fails_for_every_review_starts_no_more_reviews_and_lets_running_ones_end() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let prs = [12, 13, 14];
    fake_prs(&w, &prs, 2, &counted(&agents, 3.0));
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        "case \"$WHOOPER_RUN_ID\" in\n  *-12) echo 'Cannot connect to the Docker daemon' >&2; exit 1 ;;\nesac\necho 'Nothing to set up.'",
    );
    let out = w.run(&["round"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert_eq!(
        outcomes(&w),
        vec![
            ("sample-org/plain-repo#12".to_string(), "failed".to_string()),
            (
                "sample-org/plain-repo#13".to_string(),
                "reviewed".to_string()
            ),
            (
                "sample-org/plain-repo#14".to_string(),
                "waiting".to_string()
            ),
        ],
        "{text}"
    );
    // Only #13's review run ran: #12 stopped at its setup, and #14 never started.
    let order = lines(&agents.join("order"));
    assert_eq!(order.len(), 1, "{order:?}");
    assert!(order[0].ends_with("-13"), "{order:?}");
    assert!(
        w.state
            .join("rechecks/sample-org-plain-repo-14.json")
            .exists()
    );
    let history = fs::read_to_string(w.state.join("rounds.jsonl")).unwrap();
    assert!(
        history.contains("Docker isn't running, so 1 review(s) wait for the next round"),
        "{history}"
    );
}

#[test]
fn reviews_running_at_once_take_turns_at_the_clones_fetches_and_checkouts() {
    // A git on PATH before the real one runs each fetch, worktree add, worktree remove, and checkout
    // for 0.3 seconds inside a folder only one may hold, and notes any that finds it held.
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let prs = [12, 13, 14];
    fake_prs(&w, &prs, 3, &counted(&agents, 0.5));
    let real = Command::new("/bin/sh")
        .args(["-c", "command -v git"])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
        .unwrap();
    let real = PathBuf::from(String::from_utf8_lossy(&real.stdout).trim());
    let calls = w.root().join("git");
    fs::create_dir_all(&calls).unwrap();
    w.fake(
        "git",
        &format!(
            "case \" $* \" in\n  *\" fetch \"*|*\" worktree add \"*|*\" worktree remove \"*|*\" checkout \"*)\n    if mkdir '{c}/inside' 2>/dev/null; then\n      echo \"$*\" >> '{c}/calls'; sleep 0.3; '{r}' \"$@\"; code=$?; rmdir '{c}/inside'; exit $code\n    fi\n    echo \"$*\" >> '{c}/overlaps'; sleep 0.3; exec '{r}' \"$@\" ;;\n  *) exec '{r}' \"$@\" ;;\nesac",
            c = calls.display(),
            r = real.display()
        ),
    );
    let out = w.run(&["round"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert_eq!(
        outcomes(&w).iter().filter(|(_, o)| o == "reviewed").count(),
        3,
        "{text}"
    );
    assert_eq!(lines(&calls.join("overlaps")), Vec::<String>::new());
    // A fetch, two checkouts (new worktrees, or ones an earlier review left), and two cleanups a review.
    assert_eq!(lines(&calls.join("calls")).len(), 15, "{text}");
}

/// The counts counted saved, one a review run as it started.
fn counts(folder: &Path) -> Vec<usize> {
    lines(&folder.join("counts"))
        .iter()
        .map(|c| c.parse().unwrap())
        .collect()
}

#[test]
fn a_round_runs_parallel_reviews_at_once_when_each_is_one_you_asked_for() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    let prs = [12, 13, 14, 15, 16];
    let head = fake_prs(&w, &prs, 5, &gated(&agents, &gate));
    // GitHub requests none; every PR is the user's own request on the recheck list.
    fs::write(w.fakes.join("requested"), "").unwrap();
    fs::create_dir_all(w.state.join("rechecks")).unwrap();
    for n in prs {
        let mut item = work_item("sample-org/plain-repo", n, &head);
        item["source"] = json!("request");
        fs::write(
            w.state
                .join(format!("rechecks/sample-org-plain-repo-{n}.json")),
            item.to_string(),
        )
        .unwrap();
    }
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    wait_for("five reviews to run", || {
        fs::read_dir(agents.join("running")).map_or(0, |d| d.count()) == 5
            || round.0.try_wait().unwrap().is_some()
    });
    fs::write(&gate, "").unwrap();
    assert_eq!(
        ends(&mut round, 300),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(
        counts(&agents).iter().max(),
        Some(&5),
        "{:?} {:?} {text}",
        counts(&agents),
        lines(&agents.join("order"))
    );
    assert!(!text.contains("waits until fewer than"), "{text}");
    assert_eq!(
        outcomes(&w).iter().filter(|(_, o)| o == "reviewed").count(),
        5,
        "{text}"
    );
}

#[test]
fn a_round_runs_at_most_2_reviews_at_once_while_the_load_average_is_above_busy_load_per_cpu() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13, 14], 3, &gated(&agents, &gate));
    // A limit of 0 a core: any load holds the round to 2.
    w.set_config("busy_load_per_cpu = 1000\n", "busy_load_per_cpu = 0\n");
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    // While two run, the third's queued row says why it waits.
    let mut held = Value::Null;
    wait_for("the round to hold the third review", || {
        let row = w.status()["queued"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|q| q["pr"] == 14 && q["words"].as_str().is_some_and(|s| s.contains("held: ")))
            .cloned();
        if let Some(row) = row {
            held = row;
            return true;
        }
        round.0.try_wait().unwrap().is_some()
    });
    assert!(
        held["words"].as_str().is_some_and(
            |s| s.starts_with("first review · starts next · held: the Mac is busy (load ")
        ),
        "{held}"
    );
    fs::write(&gate, "").unwrap();
    assert_eq!(
        ends(&mut round, 300),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let text = fs::read_to_string(&log).unwrap();
    let counts = counts(&agents);
    assert_eq!(counts.len(), 3, "{text}");
    assert!(counts.iter().all(|&c| c <= 2), "{counts:?} {text}");
    assert!(
        text.contains(
            "--- sample-org/plain-repo#14 waits until fewer than 2 reviews run: the Mac is busy (load "
        ),
        "{text}"
    );
    // A limit that is not a number, 0 or more, is refused.
    w.set_config("busy_load_per_cpu = 0\n", "busy_load_per_cpu = -1\n");
    let refused = w.run(&["round"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("[review] busy_load_per_cpu takes a number, 0 or more"),
        "{refused:?}"
    );
}

#[test]
fn an_automatic_fixer_holds_a_review_slot() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let gate = w.root().join("gate");
    fake_prs(&w, &[12, 13], 1, "");
    w.set_config("[fixes]\nauto = false\n", "[fixes]\nauto = true\n");
    w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nfixes_level = \"auto\"\n",
    );
    // Each review finds a nit on the line its PR changes, which its fix agent, in a swarm folder,
    // fixes only once the gate exists.
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "", "findings": [
            {"id": "1", "path": "a.txt", "line": 1, "side": "RIGHT", "title": "Line 1",
             "draft": "Line 1 is wrong.", "kind": "nit"}],
        "approval": {"verdict": "look_first", "reason": "A nit."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    let (d, g) = (agents.display(), gate.display());
    w.fake(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
mkdir -p '{d}'
case "$PWD" in
  */swarm-*/head)
    echo fixer >> '{d}/fixers'
    n=0; while [ ! -e '{g}' ] && [ $n -lt 6000 ]; do sleep 0.1; n=$((n+1)); done
    echo '{{"type": "result", "subtype": "success", "result": "Fixed none."}}'; exit 0 ;;
  */head) echo "$WHOOPER_RUN_ID" >> '{d}/order'; cat "$fakes/result.json" ;;
  *) cat "$fakes/answer.json" ;;
esac"#
        ),
    );
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    wait_for("the first review's fixer", || {
        agents.join("fixers").exists() || round.0.try_wait().unwrap().is_some()
    });
    let first = lines(&agents.join("order"));
    assert_eq!(first.len(), 1, "{}", fs::read_to_string(&log).unwrap());
    assert!(
        w.state.join("fixing").join(&first[0]).is_file(),
        "{:?} {}",
        fs::read_dir(w.state.join("fixing"))
            .map(|d| d.map(|e| e.unwrap().file_name()).collect::<Vec<_>>()),
        fs::read_to_string(&log).unwrap()
    );
    // The first review ended, its cleanup too, yet its fixer holds the only slot.
    wait_for("the first review's end", || {
        !w.state.join("locks/sample-org-plain-repo-12").exists()
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(lines(&agents.join("order")), first, "{text}");
    assert!(round.0.try_wait().unwrap().is_none(), "{text}");
    let held = read_json(&w.state.join("round.lock/round.json"))["held"].clone();
    assert_eq!(held, "an automatic fix agent runs", "{text}");
    fs::write(&gate, "").unwrap();
    assert_eq!(
        ends(&mut round, 300),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert_eq!(
        lines(&agents.join("order")).len(),
        2,
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    // The fixer's ask ended, which forgot it.
    assert!(!w.state.join("fixing").join(&first[0]).exists());
}

#[test]
fn without_a_review_model_a_round_polls_but_starts_no_review_until_settings_set_one() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    fake_prs(&w, &[12], 1, &counted(&agents, 0.0));
    w.set_config("review_model = \"review-model\"\n", "");
    let blocker = json!({"id": "no_review_model", "title": "Choose a review model for Claude Code in Settings",
                         "dot": "error", "route": "/settings", "action": null});
    assert_eq!(w.status()["blockers"], json!([blocker]));
    let out = w.run(&["round"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains(" poll\n"), "{text}");
    assert_eq!(
        outcomes(&w),
        vec![(
            "sample-org/plain-repo#12".to_string(),
            "waiting".to_string()
        )],
        "{text}"
    );
    assert!(lines(&agents.join("order")).is_empty(), "{text}");
    let history = fs::read_to_string(w.state.join("rounds.jsonl")).unwrap();
    assert!(
        history.contains(
            "Choose a review model for Claude Code in Settings, so 1 review(s) wait for the next round"
        ),
        "{history}"
    );
    let status = w.status();
    assert_eq!(status["blockers"], json!([blocker]), "{status}");
    // Once Settings sets one, nothing blocks, and the next round starts the review.
    w.ok(&[
        "settings",
        "set",
        r#"{"agents": {"claude": {"review_model": "review-model"}}}"#,
    ]);
    assert_eq!(w.status()["blockers"], json!([]));
    let out = w.run(&["round"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        outcomes(&w),
        vec![(
            "sample-org/plain-repo#12".to_string(),
            "reviewed".to_string()
        )]
    );
    assert_eq!(lines(&agents.join("order")).len(), 1);
}
