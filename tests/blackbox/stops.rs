//! Black-box tests of how Whooper's commands stop: an interrupted review, a setup or teardown script
//! that ignores TERM, what a stopped review leaves behind, a stop of whooper run before Prompting
//! Time's SIGKILL, a second signal, a round stopped during a review, a park while a round runs the
//! review, a failed command's fixed reason, and what a stopped poll leaves behind.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

/// Less than a stop takes that waits out proc::TERM_GRACE twice, one after another (8 s), and more
/// than one (4 s) on a loaded Mac.
pub(crate) const STOP_TOOK: Duration = Duration::from_secs(7);

fn kill_groups(pids: &[i32]) {
    for &pid in pids {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

fn set_script(w: &Whooper, name: &str, body: &str) {
    let table = "[repos.\"sample-org/plain-repo\"]\n";
    let line = format!("{name} = \"{name}.sh\"\n");
    let text = fs::read_to_string(&w.config).unwrap();
    if !text.contains(&format!("{table}{line}")) && !text.contains(&line) {
        w.set_config(table, &format!("{table}{line}"));
    }
    script(&w.config.parent().unwrap().join(format!("{name}.sh")), body);
}

/// Has gh report a review request for PR 12 of sample-org/plain-repo at head, slackdump an ask
/// channel with no posts, and claude run review, lines of sh, in a review run, which starts in the
/// head's worktree, and find no asks in a poll run.
fn fake_round(w: &Whooper, head: &str, review: &str) {
    let mut p = pr(12, &[LOGIN], vec![]);
    p["url"] = json!("https://github.com/sample-org/plain-repo/pull/12");
    p["repository"]["nameWithOwner"] = json!("sample-org/plain-repo");
    p["headRefOid"] = json!(head);
    fs::write(
        w.fakes.join("sample-org-plain-repo-pull-12.json"),
        p.to_string(),
    )
    .unwrap();
    w.fake("gh", &format!("case \"$*\" in\n  \"search prs user-review-requested:sam-example --owner sample-org\"*) echo https://github.com/sample-org/plain-repo/pull/12 ;;\n  \"search prs \"*) ;;\n{GH_PULL_REQUESTS}  \"api repos/sample-org/plain-repo/pulls/12 \"*) cat \"${{0%/*}}/head\" ;;\n  *) exit 1 ;;\nesac"));
    fs::write(w.fakes.join("head"), format!("{head}\n")).unwrap();
    fs::write(w.fakes.join("dump.json"), r#"{"messages": []}"#).unwrap();
    w.fake("slackdump", FAKE_SLACKDUMP);
    fs::write(
        w.fakes.join("answer.json"),
        json!({"type": "result", "subtype": "success", "structured_output": {"asks": [], "not_asks": []}})
            .to_string(),
    )
    .unwrap();
    w.fake(
        "claude",
        &format!("case \"$PWD\" in\n  */head)\n{review}\n  ;;\n  *) cat \"${{0%/*}}/answer.json\" ;;\nesac"),
    );
}

fn head_of(item: &Path) -> String {
    read_json(item)["head_sha"].as_str().unwrap().to_string()
}

fn only_run(w: &Whooper) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs[0].clone()
}

#[test]
fn an_interrupted_review_saves_that_it_was_interrupted() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let agent = w.root().join("agent.pid");
    w.fake_claude(&format!("echo $$ > '{}'; exec sleep 30;", agent.display()));
    // The teardown script copies the PR's record as it finds it.
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{}.first_review.json",
        head_of(&item)
    ));
    let at_teardown = w.root().join("record-at-teardown.json");
    set_script(
        &w,
        "teardown",
        &format!("cp '{}' '{}'", record.display(), at_teardown.display()),
    );
    let mut review = w.start(&["review", item.to_str().unwrap()], &w.root().join("log"));
    wait_for("the review run to start", || agent.exists());
    // README.md stops a review with a TERM to whooper review alone.
    unsafe { libc::kill(review.id() as i32, libc::SIGTERM) };
    assert_eq!(ends(&mut review, 30), Some(130));
    let run = only_run(&w);
    assert_eq!(
        fs::read_to_string(run.join("failure.txt")).unwrap(),
        "the review was interrupted\n"
    );
    assert_eq!(read_json(&run.join("failure.json"))["id"], "unknown");
    // The record counted the failure before the teardown script ran, so a SIGKILL that cuts the
    // cleanup short there leaves it right.
    let seen = read_json(&at_teardown);
    assert_eq!(
        (&seen["status"], &seen["failures"]),
        (&json!("failed"), &json!(1))
    );
    assert!(ends_within(pid_in(&agent), 30));
}

#[test]
fn a_stop_reaches_the_setup_or_teardown_script_and_kills_it_4_seconds_later_if_it_ignores_term() {
    // Here the script ignores TERM and waits 10 minutes. whooper review stops it, with a SIGKILL once
    // it ignores the TERM for 4 seconds, and exits within 8 seconds: 130 when the stop came during the
    // setup script, whose review it interrupted, and 1 when it came during the teardown script of a
    // review that had already failed, which then removes its worktrees and lock as usual.
    for (hung, code) in [("setup", 130), ("teardown", 1)] {
        let w = Whooper::new();
        let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
        w.fake_claude("exit 1;");
        let pid = w.root().join("hung.pid");
        for name in ["setup", "teardown"] {
            let body = if name == hung {
                format!(
                    "echo $$ > '{}'\ntrap '' TERM\nexec sleep 600",
                    pid.display()
                )
            } else {
                "exit 0".into()
            };
            set_script(&w, name, &body);
        }
        let log = w.root().join("log");
        let mut review = w.start(&["review", item.to_str().unwrap()], &log);
        wait_for("the script to start", || {
            pid.exists() || review.try_wait().unwrap().is_some()
        });
        let script = pid_in(&pid);
        unsafe { libc::kill(review.id() as i32, libc::SIGTERM) };
        let exited = ends(&mut review, 30);
        let script_ended = ends_within(script, 30);
        let run = only_run(&w);
        let lock = w.state.join("locks/sample-org-plain-repo-12");
        let result = (
            exited,
            script_ended,
            lock.exists(),
            run.join("head").exists(),
            run.join("base").exists(),
        );
        kill_groups(&[script, review.id() as i32]);
        let _ = review.wait();
        assert_eq!(
            result,
            (Some(code), true, false, false, false),
            "{hung}: {}",
            fs::read_to_string(&log).unwrap()
        );
    }
}

/// A review stopped while a program it started waited, as stop_review leaves it.
struct StoppedReview {
    w: Whooper,
    item: PathBuf,
    exited: Option<i32>,
    /// What is left in the TMPDIR of the commands.
    left: Vec<String>,
    /// Whether the teardown script found the files the review made for it.
    saw: bool,
    lock: PathBuf,
    log: String,
}

/// Starts a review of PR 12 and stops it once the program waits names waits. For "setup script",
/// "review run", or "teardown script", a TERM goes to whooper review, as README.md stops a review,
/// and the setup script ignores it until the review kills the script 4 seconds later. For "round" or
/// "run", a TERM goes to the group of that command, which runs the review, while the review's run
/// waits. The run and the teardown script then ignore TERM, so the command kills the review 4 seconds
/// later, before the review gets past its teardown script. The teardown script first notes whether it
/// found the files the review made for it.
fn stop_review(waits: &str) -> StoppedReview {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let tmp = w.root().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let killed = waits == "round" || waits == "run";
    let pid = |program: &str| w.root().join(format!("{program}.pid"));
    // A script that writes its process ID to <program>.pid and waits.
    let wait = |program: &str, ignores_term: bool| {
        format!(
            "echo $$ > '{}'\n{}exec sleep 600",
            pid(program).display(),
            if ignores_term { "trap '' TERM\n" } else { "" }
        )
    };
    let setup = match waits {
        "setup script" => wait("setup", true),
        _ => "exit 0".into(),
    };
    set_script(&w, "setup", &setup);
    let saw = w.root().join("saw");
    // Killed, the review leaves its teardown script to whooper cleanup --pending, which runs it once
    // the review is gone (src/cleanups.rs): the script then notes that and ends.
    let teardown = match waits {
        "teardown script" => wait("teardown", false),
        _ if killed => format!(
            "kill -0 \"$(cat '{}')\" 2>/dev/null || {{ touch '{}'; exit 0; }}\n{}",
            w.state.join("locks/sample-org-plain-repo-12/pid").display(),
            w.root().join("torn-after-kill").display(),
            wait("teardown", true)
        ),
        _ => "exit 0".into(),
    };
    set_script(
        &w,
        "teardown",
        &format!(
            "[ -f \"$WHOOPER_CHANGED\" ] && [ -f \"$WHOOPER_SETUP_ENV\" ] && touch '{}'\n{teardown}",
            saw.display()
        ),
    );
    let args = if killed {
        fake_round(&w, &head_of(&item), &wait("run", true));
        vec![waits]
    } else {
        w.fake_claude(&match waits {
            "review run" => wait("run", false),
            _ => "exit 1;".into(),
        });
        vec!["review", item.to_str().unwrap()]
    };
    let caught = pid(match waits {
        "setup script" => "setup",
        "teardown script" => "teardown",
        _ => "run",
    });
    let log = w.root().join("log");
    let out = fs::File::create(&log).unwrap();
    let mut command = Started::spawn(
        w.command(&args)
            .env("TMPDIR", &tmp)
            .stdout(out.try_clone().unwrap())
            .stderr(out),
    );
    wait_for("the program the stop catches to wait", || {
        fs::read_to_string(&caught).is_ok_and(|t| !t.is_empty())
            || command.try_wait().unwrap().is_some()
    });
    let id = command.id() as i32;
    unsafe { libc::kill(if killed { -id } else { id }, libc::SIGTERM) };
    let exited = ends(&mut command, 15);
    let mut started: Vec<i32> = ["setup", "run", "teardown"]
        .into_iter()
        .filter_map(|p| fs::read_to_string(pid(p)).ok()?.trim().parse().ok())
        .collect();
    started.push(id);
    kill_groups(&started);
    // The GitHub reader's folder of sockets outlives each review in the user's temporary folder, which
    // is TMPDIR on Linux and another folder on macOS, so only what it holds counts.
    let names = |folder: &Path| -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    let left = names(&tmp)
        .into_iter()
        .flat_map(|name| match name.as_str() {
            "whooper-readers" => names(&tmp.join(&name))
                .into_iter()
                .map(|socket| format!("{name}/{socket}"))
                .collect(),
            _ => vec![name],
        })
        .collect();
    StoppedReview {
        lock: w.state.join("locks/sample-org-plain-repo-12"),
        log: fs::read_to_string(&log).unwrap(),
        saw: saw.exists(),
        w,
        item,
        exited,
        left,
    }
}

#[test]
fn a_review_stopped_by_a_term_leaves_nothing_in_tmpdir_and_its_teardown_script_finds_its_files() {
    for waits in ["setup script", "review run", "teardown script"] {
        let s = stop_review(waits);
        let code = if waits == "teardown script" { 1 } else { 130 };
        assert_eq!(
            (s.exited, s.left, s.saw, s.lock.exists()),
            (Some(code), vec![], true, false),
            "{waits}: {}",
            s.log
        );
    }
}

#[test]
fn a_killed_review_leaves_its_files_in_its_lock_for_the_next_review_not_in_tmpdir() {
    for waits in ["round", "run"] {
        let s = stop_review(waits);
        assert_eq!(
            (s.exited, s.left, s.lock.join("work/changed.txt").exists()),
            (Some(130), vec![], true),
            "{waits}: {}",
            s.log
        );
        wait_for("the teardown script to run once the review is gone", || {
            s.w.root().join("torn-after-kill").exists()
        });
        // The next review of the PR takes the lock over, and with it removes those files.
        set_script(&s.w, "teardown", "exit 0");
        s.w.fake_claude("");
        let out =
            s.w.command(&["review", s.item.to_str().unwrap()])
                .env("TMPDIR", s.w.root().join("tmp"))
                .output_locked()
                .unwrap();
        assert!(
            out.status.success(),
            "{waits}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!s.lock.exists(), "{waits}");
    }
}

/// A slackdump dump that keeps its database as the real one (4.5) does, in a slackdump-<n> folder it
/// makes in TMPDIR and deletes only when it ends on its own, and then waits: a TERM, which slackdump
/// does not catch, ends it with the folder left.
const SLACKDUMP_WAITS: &str = r#"dir="${0%/*}"
mktemp -d "${TMPDIR%/}/slackdump-XXXXXXXX" > "$dir/slackdump-folder" || exit 1
exec sleep 600"#;

#[test]
fn a_stopped_poll_leaves_nothing_in_tmpdir_where_slackdump_keeps_its_database() {
    let w = Whooper::new();
    w.fake("slackdump", SLACKDUMP_WAITS);
    let mut poll = w.start(&["poll"], &w.root().join("log"));
    let folder = w.fakes.join("slackdump-folder");
    wait_for("slackdump to make its folder", || {
        fs::read_to_string(&folder).is_ok_and(|t| t.ends_with('\n'))
            || poll.try_wait().unwrap().is_some()
    });
    let made = fs::read_to_string(&folder).unwrap();
    assert!(Path::new(made.trim()).is_dir(), "{made}");
    // A round's stop of the poll: a TERM to its process group (proc::stop_tree).
    unsafe { libc::kill(-(poll.id() as i32), libc::SIGTERM) };
    assert_eq!(ends(&mut poll, 15), Some(130));
    let left: Vec<_> = fs::read_dir(w.temp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        left,
        Vec::<std::ffi::OsString>::new(),
        "slackdump made {made}"
    );
}

#[test]
fn a_review_its_round_kills_still_runs_its_teardown_script_which_stops_what_its_setup_started() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // The setup script starts a server in a session of its own, as a database's start does, which no
    // stop of the review reaches.
    let server = w.root().join("server.pid");
    set_script(
        &w,
        "setup",
        &format!(
            r#"/usr/bin/perl -MPOSIX -e 'POSIX::setsid() or die; open(my $f, ">", "$ARGV[0].tmp") or die; print $f $$; close $f; rename("$ARGV[0].tmp", $ARGV[0]); exec "/bin/sleep", "600"' '{}' </dev/null >/dev/null 2>&1 &
while [ ! -s '{}' ]; do /bin/sleep 0.05; done"#,
            server.display(),
            server.display()
        ),
    );
    // The teardown script stops the server, but while the review runs it hangs, ignoring TERM, so
    // only the teardown that runs once the round's stop killed the review can stop it.
    let lock_pid = w.state.join("locks/sample-org-plain-repo-12/pid");
    set_script(
        &w,
        "teardown",
        &format!(
            "kill -0 \"$(cat '{}')\" 2>/dev/null && {{ trap '' TERM; exec sleep 600; }}\nkill \"$(cat '{}')\"",
            lock_pid.display(),
            server.display()
        ),
    );
    // The review's run ignores TERM, so the review is still stopping it when the round kills it.
    let run_pid = w.root().join("run.pid");
    fake_round(
        &w,
        &head_of(&item),
        &format!(
            "echo $$ > '{}'\ntrap '' TERM\nexec sleep 600",
            run_pid.display()
        ),
    );
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    wait_for("the review run to start", || {
        run_pid.exists() || round.try_wait().unwrap().is_some()
    });
    let (server, review) = (pid_in(&server), pid_in(&lock_pid));
    unsafe { libc::killpg(round.id() as i32, libc::SIGTERM) };
    let exited = ends(&mut round, 30);
    let review_ended = ends_within(review, 30);
    let server_ended = ends_within(server, 60);
    kill_groups(&[server, review, pid_in(&run_pid)]);
    assert_eq!(
        (exited, review_ended, server_ended),
        (Some(130), true, true),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    // The teardown script is no longer pending once it ran.
    let pending = w
        .state
        .join("cleanups/pending/sample-org-plain-repo-0.json");
    wait_for("the pending teardown's file to go", || !pending.exists());
}

#[test]
fn a_review_runs_the_teardown_script_an_earlier_review_left_pending_before_its_own_setup() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // An earlier review of the folder was killed, and so was what waited to run its teardown script.
    let folder = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/0");
    fs::create_dir_all(&folder).unwrap();
    let order = w.root().join("order");
    let earlier = w.root().join("earlier-teardown.sh");
    script(
        &earlier,
        &format!("echo \"earlier $DB_URL\" >> '{}'", order.display()),
    );
    let earlier_log = w.root().join("earlier-teardown.log");
    let pending = w
        .state
        .join("cleanups/pending/sample-org-plain-repo-0.json");
    fs::create_dir_all(pending.parent().unwrap()).unwrap();
    fs::write(
        &pending,
        json!({"id": "earlier-1", "kind": "review", "repo": "sample-org/plain-repo", "pr": 12,
               "run_id": "earlier", "script": earlier, "folder": folder, "log": earlier_log,
               "env": [["DB_URL", "postgres://earlier"]]})
        .to_string(),
    )
    .unwrap();
    set_script(&w, "setup", &format!("echo setup >> '{}'", order.display()));
    set_script(
        &w,
        "teardown",
        &format!("echo teardown >> '{}'", order.display()),
    );
    w.fake_claude("");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(&order).unwrap(),
        "earlier postgres://earlier\nsetup\nteardown\n"
    );
    assert!(!pending.exists());
}

#[test]
fn a_stop_of_whooper_run_ends_its_round_review_and_run_before_prompting_times_sigkill() {
    // Prompting Time stops whooper run with a TERM to its process group and, 5 seconds later, a SIGKILL.
    // The round and the review run in process groups of their own, which neither signal reaches. Here
    // either the review run ignores TERM, or the teardown script does and waits 10 minutes.
    for (what, run_ignores, teardown_hangs) in [
        ("the run ignores TERM", true, false),
        ("the teardown hangs", false, true),
    ] {
        let w = Whooper::new();
        let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
        let pids = w.root().join("pids");
        fs::create_dir_all(&pids).unwrap();
        fake_round(
            &w,
            &head_of(&item),
            &format!(
                "echo $$ > '{}/run'\n{}exec sleep 600",
                pids.display(),
                if run_ignores { "trap '' TERM\n" } else { "" }
            ),
        );
        set_script(
            &w,
            "teardown",
            &format!(
                "echo $$ > '{}/teardown'\n{}",
                pids.display(),
                if teardown_hangs {
                    "trap '' TERM\nexec sleep 600"
                } else {
                    "exit 0"
                }
            ),
        );
        let log = w.root().join("log");
        let mut run = w.start(&["run"], &log);
        wait_for("the review run to start", || {
            pids.join("run").exists() || run.try_wait().unwrap().is_some()
        });
        let mut started = vec![
            ("round", pid_in(&w.state.join("round.lock/pid"))),
            (
                "review",
                pid_in(&w.state.join("locks/sample-org-plain-repo-12/pid")),
            ),
            ("the run", pid_in(&pids.join("run"))),
        ];
        // whooper run waits up to proc::TERM_GRACE, 4 s, before its SIGKILLs, which a const assert
        // keeps under the 5 s; a loaded Mac can stretch the whole stop past 5 s, so the test checks
        // that nothing whooper run started outlives it, and that the stop took less than the 8 s of
        // two graces one after another.
        let stopped = Instant::now();
        unsafe { libc::killpg(run.id() as i32, libc::SIGTERM) };
        let exited = ends(&mut run, 30);
        let took = stopped.elapsed();
        if exited.is_none() {
            unsafe { libc::killpg(run.id() as i32, libc::SIGKILL) };
            let _ = run.wait();
        }
        if pids.join("teardown").exists() {
            started.push(("the teardown script", pid_in(&pids.join("teardown"))));
        }
        if teardown_hangs {
            assert!(
                started.iter().any(|(n, _)| *n == "the teardown script"),
                "{what}"
            );
        }
        let left: Vec<&str> = started
            .iter()
            .filter(|(_, p)| running(*p))
            .map(|(n, _)| *n)
            .collect();
        kill_groups(&started.iter().map(|(_, p)| *p).collect::<Vec<_>>());
        assert_eq!(
            (exited, left),
            (Some(130), vec![]),
            "{what}: {}",
            fs::read_to_string(&log).unwrap()
        );
        assert!(took < STOP_TOOK, "{what}: the stop took {took:?}");
    }
}

#[test]
fn a_second_signal_while_whooper_run_or_a_round_stops_its_child_leaves_no_lock_behind() {
    // The review run ignores TERM, so each stop of the command's child takes 4 seconds, and the test
    // sends a second TERM to the command's group meanwhile.
    for (command, lock) in [("run", "run.lock"), ("round", "round.lock")] {
        let w = Whooper::new();
        let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
        let agent = w.root().join("agent.pid");
        fake_round(
            &w,
            &head_of(&item),
            &format!(
                "echo $$ > '{}'\ntrap '' TERM\nexec sleep 600",
                agent.display()
            ),
        );
        let log = w.root().join("log");
        let mut child = w.start(&[command], &log);
        wait_for("the review run to start", || {
            agent.exists() || child.try_wait().unwrap().is_some()
        });
        let agent = pid_in(&agent);
        unsafe { libc::killpg(child.id() as i32, libc::SIGTERM) };
        std::thread::sleep(Duration::from_millis(1000));
        unsafe { libc::killpg(child.id() as i32, libc::SIGTERM) };
        let exited = ends(&mut child, 12);
        kill_groups(&[agent, child.id() as i32]);
        let _ = child.wait();
        assert_eq!(
            (exited, w.state.join(lock).exists()),
            (Some(130), false),
            "{command}: {}",
            fs::read_to_string(&log).unwrap()
        );
        if command == "round" {
            assert_eq!(
                read_json(&w.state.join("last-round.json"))["result"],
                "interrupted"
            );
        }
    }
}

#[test]
fn a_round_stopped_during_a_review_reports_that_review_as_interrupted() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let agent = w.root().join("agent.pid");
    fake_round(
        &w,
        &head_of(&item),
        &format!("echo $$ > '{}'\nexec sleep 600", agent.display()),
    );
    let log = w.root().join("log");
    let mut run = w.start(&["run"], &log);
    wait_for("the review run to start", || agent.exists());
    let status = w.status();
    let running = status["round"].clone();
    assert_eq!(
        (&running["running"], &running["reviewing"]),
        (&json!(true), &json!(["sample-org/plain-repo#12"])),
        "{status}"
    );
    unsafe { libc::killpg(run.id() as i32, libc::SIGTERM) };
    assert_eq!(
        ends(&mut run, 10),
        Some(130),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let last = read_json(&w.state.join("last-round.json"));
    assert_eq!(
        w.status()["last_round"]["started_at"],
        running["started_at"]
    );
    assert_eq!(
        (&last["result"], &last["selected"], &last["reviews"]),
        (
            &json!("interrupted"),
            &json!(1),
            &json!([{"pr": "sample-org/plain-repo#12", "outcome": "interrupted"}])
        )
    );
    let history: Vec<Value> = fs::read_to_string(w.state.join("rounds.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(history.last().unwrap()["result"], "interrupted");
    assert!(!w.state.join("round.lock").exists());
    assert!(ends_within(pid_in(&agent), 30));
}

#[test]
fn parking_a_review_a_round_runs_stops_it_quietly_and_holds_back_its_pr_until_unparked() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let agent = w.root().join("agent.pid");
    fake_round(
        &w,
        &head_of(&item),
        &format!("echo $$ > '{}'\nexec sleep 30", agent.display()),
    );
    let log = w.root().join("log");
    let mut round = w.start(&["round"], &log);
    wait_for("the review run to start", || agent.exists());
    let run = only_run(&w);
    let id = run.file_name().unwrap().to_str().unwrap();
    let parked = w.ok(&["park", id]);
    assert!(parked.contains("stopped its review"), "{parked}");
    // The round goes on, and sends no notice of a review the user stopped.
    assert_eq!(
        ends(&mut round, 60),
        Some(0),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let out = fs::read_to_string(&log).unwrap();
    assert!(
        out.contains("review of sample-org/plain-repo#12 stopped: parked by the user\n"),
        "{out}"
    );
    assert!(!w.root().join("notifications.log").exists());
    assert_eq!(
        fs::read_to_string(run.join("failure.txt")).unwrap(),
        "the review was interrupted\n"
    );
    let status = w.status();
    let review = &status["reviews"][0];
    assert_eq!(
        (&review["outcome"], &review["hold"], &review["needs_you"]),
        (&json!("failed"), &json!("parked"), &json!(false))
    );
    // The poll still lists the PR, and select drops it until the PR is unparked.
    let out = w.run(&["select"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("dropped sample-org/plain-repo#12 first_review: parked by you")
    );
    w.ok(&["park", id, "--undo"]);
    let selected = w.ok(&["select"]);
    let prs: Vec<i64> = selected
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["pr"]
                .as_i64()
                .unwrap()
        })
        .collect();
    assert_eq!(prs, [12]);
}

#[test]
fn a_fetch_of_a_base_branch_github_deleted_names_the_branch_and_keeps_what_git_printed() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // origin has no such branch, as after the parent PR merged and GitHub deleted its branch, so the
    // fetch fails once the run directory exists. The fake gh fails, so the review can't tell whether
    // the PR itself merged, and fails as before.
    let mut work = read_json(&item);
    work["base_ref"] = json!("no-such-branch");
    fs::write(&item, work.to_string()).unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = only_run(&w);
    assert_eq!(out.status.code(), Some(128));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("couldn't find remote ref no-such-branch"),
        "{err}"
    );
    assert!(err.contains("couldn't look at the PR on GitHub"), "{err}");
    let log = run.join("fetch.log");
    assert_eq!(
        fs::read_to_string(run.join("failure.txt")).unwrap(),
        format!(
            "GitHub has no branch no-such-branch any more, the PR's base, so the review couldn't fetch it; the PR may have merged, or its base branch was deleted\n\nThe last lines of {}, which holds all it printed:\nfatal: couldn't find remote ref no-such-branch\n",
            log.display()
        )
    );
    assert_eq!(
        read_json(&run.join("failure.json")),
        json!({"id": "base_branch_gone", "summary": "The PR's base branch is gone from GitHub",
               "scope": "pr", "log": "fetch.log", "detail": "fatal: couldn't find remote ref no-such-branch"})
    );
    // whooper show gives the page the log's path, which the failed review's screen shows.
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["failure_log"], json!(log.display().to_string()));
}

/// Writes the result a fake claude's review run prints, with findings that fit.
fn review_result(w: &Whooper) -> String {
    let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
        "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}});
    fs::write(w.fakes.join("result.json"), result.to_string()).unwrap();
    "cat \"${0%/*}/result.json\"".into()
}

#[test]
fn whooper_restart_restarts_run_in_place_and_the_new_run_waits_for_the_round_and_its_review() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let (agent, go) = (w.root().join("agent.pid"), w.root().join("go"));
    // The review run waits until the test lets it end, then answers with findings.
    fake_round(
        &w,
        &head_of(&item),
        &format!(
            "echo $$ > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\n{}",
            agent.display(),
            go.display(),
            review_result(&w)
        ),
    );
    let refused = w.run(&["restart"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("whooper run is not running"),
        "{refused:?}"
    );
    let log = w.root().join("log");
    let mut run = w.start(&["run"], &log);
    wait_for("the review run to start", || {
        agent.exists() || run.try_wait().unwrap().is_some()
    });
    let round = pid_in(&w.state.join("round.lock/pid"));
    let review = pid_in(&w.state.join("locks/sample-org-plain-repo-12/pid"));
    w.ok(&["pause"]);
    let said = w.ok(&["restart"]);
    assert!(
        said.contains(&format!("whooper run, process {}, restarted", run.id())),
        "{said}"
    );
    let waiting = format!("waiting for the round in process {round}");
    wait_for("the new run to wait for the round", || {
        fs::read_to_string(&log).unwrap().contains(&waiting)
    });
    // Same process, and the round, the review, and its run go on; a restart in place keeps a pause.
    assert!(run.try_wait().unwrap().is_none());
    assert_eq!(pid_in(&w.state.join("run.lock/pid")), run.id() as i32);
    for pid in [round, review, pid_in(&agent)] {
        assert!(alive(pid), "{pid}: {}", fs::read_to_string(&log).unwrap());
    }
    assert!(w.state.join("paused").exists());
    assert!(!w.state.join("restart").exists());
    // The review ends and the round records it as reviewed, with the new run still waiting on its
    // schedule.
    fs::write(&go, "").unwrap();
    wait_for("the round to end", || {
        w.state.join("last-round.json").exists()
    });
    let last = read_json(&w.state.join("last-round.json"));
    assert_eq!(
        (&last["result"], &last["reviews"]),
        (
            &json!("done"),
            &json!([{"pr": "sample-org/plain-repo#12", "outcome": "reviewed"}])
        ),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-12/{}.first_review.json",
        head_of(&item)
    ));
    assert_eq!(read_json(&record)["status"], "done");
    assert!(ends_within(round, 30));
    assert!(run.try_wait().unwrap().is_none());
}

#[test]
fn whooper_restart_calls_a_run_too_old_only_when_run_lock_does_not_say_it_takes_restarts() {
    let w = Whooper::new();
    let run_lock = w.state.join("run.lock");
    let old = w.holder("whooper-run");
    w.hold(&run_lock, old.id());
    // A stand-in for a whooper run from before whooper restart: it never takes the request.
    let out = w.run(&["restart"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("from before whooper restart existed"), "{err}");
    assert!(!w.state.join("restart").exists());
    // A whooper run that says it takes restart requests is busy, not old.
    fs::write(run_lock.join("takes-restart"), "").unwrap();
    let out = w.run(&["restart"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains(&format!(
            "whooper run, process {}, did not take the request within 5 seconds",
            old.id()
        )) && !err.contains("from before"),
        "{err}"
    );
}

#[test]
fn whooper_restart_waits_for_the_sync_of_a_run_that_takes_the_request_only_once_its_sync_ends() {
    let w = Whooper::new();
    let old = w.holder("whooper-run");
    w.hold(&w.state.join("run.lock"), old.id());
    // The test holds the sync lock as a whooper run from before takes it while it syncs.
    let folder = w.state.join("sync");
    fs::create_dir_all(&folder).unwrap();
    let sync = fs::File::open(&folder).unwrap();
    assert_eq!(
        unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&sync), libc::LOCK_EX) },
        0
    );
    let err = w.root().join("restart.err");
    let mut restart = w
        .command(&["restart"])
        .stdout(std::process::Stdio::piped())
        .stderr(fs::File::create(&err).unwrap())
        .spawn_locked()
        .unwrap();
    wait_for("restart to say it waits for the sync", || {
        fs::read_to_string(&err)
            .unwrap()
            .contains("a sync runs, and whooper run")
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(restart.try_wait().unwrap().is_none());
    // The sync ends, and the run takes the request.
    drop(sync);
    fs::remove_file(w.state.join("restart")).unwrap();
    let out = restart.wait_with_output().unwrap();
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout)
                .contains(&format!("whooper run, process {}, restarted", old.id())),
        "{out:?}: {}",
        fs::read_to_string(&err).unwrap()
    );
}

#[test]
fn a_stop_after_a_restart_in_place_still_stops_the_round_and_its_review_before_the_sigkill() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let agent = w.root().join("agent.pid");
    fake_round(
        &w,
        &head_of(&item),
        &format!("echo $$ > '{}'\nexec sleep 600", agent.display()),
    );
    let log = w.root().join("log");
    let mut run = w.start(&["run"], &log);
    wait_for("the review run to start", || {
        agent.exists() || run.try_wait().unwrap().is_some()
    });
    let started = [
        pid_in(&w.state.join("round.lock/pid")),
        pid_in(&w.state.join("locks/sample-org-plain-repo-12/pid")),
        pid_in(&agent),
    ];
    w.ok(&["restart"]);
    let waiting = format!("waiting for the round in process {}", started[0]);
    wait_for("the new run to wait for the round", || {
        fs::read_to_string(&log).unwrap().contains(&waiting)
    });
    // Prompting Time's Stop: a TERM to whooper run's group, and a SIGKILL 5 seconds later.
    let stopped = Instant::now();
    unsafe { libc::killpg(run.id() as i32, libc::SIGTERM) };
    let exited = ends(&mut run, 30);
    let took = stopped.elapsed();
    let left: Vec<i32> = started.iter().copied().filter(|&p| running(p)).collect();
    kill_groups(&started);
    assert_eq!(
        (exited, left),
        (Some(130), vec![]),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    assert!(took < STOP_TOOK, "the stop took {took:?}");
    let last = read_json(&w.state.join("last-round.json"));
    assert_eq!(
        (&last["result"], &last["reviews"]),
        (
            &json!("interrupted"),
            &json!([{"pr": "sample-org/plain-repo#12", "outcome": "interrupted"}])
        )
    );
    assert!(!w.state.join("run.lock").exists());
}

// A Go module whose PR changes Clamp, so the connections step starts gopls.
const GO_BASE: &[(&str, &str)] = &[
    ("go.mod", "module example.com/c\n\ngo 1.21\n"),
    (
        "calc/calc.go",
        "package calc\n\nfunc Clamp(n int) int {\n\treturn n\n}\n",
    ),
];
const GO_HEAD: &[(&str, &str)] = &[
    ("go.mod", "module example.com/c\n\ngo 1.21\n"),
    (
        "calc/calc.go",
        "package calc\n\nfunc Clamp(n int) int {\n\tif n > 9 {\n\t\treturn 9\n\t}\n\treturn n\n}\n",
    ),
];

/// A fake gopls that notes its start in events and its process ID in gopls.pid, and answers nothing,
/// so the connections step falls back to name search once it exits: when the file release exists.
fn fake_gopls(w: &Whooper, events: &Path, release: &Path) {
    w.fake(
        "gopls",
        &format!(
            "echo \"gopls start\" >> '{e}'\necho $$ > '{p}'\nwhile [ ! -e '{r}' ]; do sleep 0.1; done\nsleep 0.5\necho \"gopls end\" >> '{e}'",
            e = events.display(),
            p = w.root().join("gopls.pid").display(),
            r = release.display()
        ),
    );
}

#[test]
fn the_connections_step_runs_beside_the_agent_and_the_review_waits_for_it_before_teardown() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(GO_BASE, GO_HEAD);
    let (events, done) = (w.root().join("events"), w.root().join("agent-done"));
    fake_gopls(&w, &events, &done);
    // The agent waits up to 20 seconds for gopls to start, which it does only beside the agent, then
    // ends and lets gopls end.
    w.fake_claude(&format!(
        "for i in $(seq 200); do grep -q 'gopls start' '{e}' 2>/dev/null && break; sleep 0.1; done; echo \"agent start\" >> '{e}'; echo \"agent end\" >> '{e}'; touch '{d}';",
        e = events.display(),
        d = done.display()
    ));
    set_script(
        &w,
        "teardown",
        &format!("echo teardown >> '{}'", events.display()),
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // gopls starts once a side, the head's first; each gopls ends before the teardown script runs.
    let text = fs::read_to_string(&events).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..4],
        ["gopls start", "agent start", "agent end", "gopls end"],
        "{text}"
    );
    assert_eq!(lines.last(), Some(&"teardown"), "{text}");
    assert_eq!(
        text.matches("gopls start").count(),
        text.matches("gopls end").count(),
        "{text}"
    );
    let run = only_run(&w);
    assert!(run.join("connections.json").is_file());
}

#[test]
fn a_review_stopped_while_its_connections_step_runs_stops_the_step() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(GO_BASE, GO_HEAD);
    let events = w.root().join("events");
    // gopls waits for a file that never comes; the agent waits too.
    fake_gopls(&w, &events, &w.root().join("never"));
    let agent = w.root().join("agent.pid");
    w.fake_claude(&format!("echo $$ > '{}'; exec sleep 60;", agent.display()));
    let mut review = w.start(&["review", item.to_str().unwrap()], &w.root().join("log"));
    let gopls = w.root().join("gopls.pid");
    wait_for("gopls and the agent to start", || {
        (gopls.exists() && agent.exists()) || review.try_wait().unwrap().is_some()
    });
    unsafe { libc::kill(review.id() as i32, libc::SIGTERM) };
    let exited = ends(&mut review, 15);
    let gopls = pid_in(&gopls);
    let stopped = ends_within(gopls, 30);
    kill_groups(&[gopls, pid_in(&agent)]);
    assert_eq!(
        (exited, stopped),
        (Some(130), true),
        "{}",
        fs::read_to_string(w.root().join("log")).unwrap()
    );
}

#[test]
fn a_command_a_reviews_agent_detached_ends_with_the_run() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // The agent starts a sleeper in a session of its own, as a detached dev server runs, from a
    // process that stays in the agent's process group, as a tool's shell does, then answers.
    let pid_file = w.root().join("sleeper.pid");
    let pid = pid_file.display();
    w.fake_claude(&format!(
        r#"/usr/bin/perl -MPOSIX -e 'my $p = fork() // die; if ($p) {{ sleep 300; exit 0 }} POSIX::setsid() or die; open(my $f, ">", "$ARGV[0].tmp") or die; print $f $$; close $f; rename("$ARGV[0].tmp", $ARGV[0]); exec "/bin/sleep", "300"' '{pid}' </dev/null >/dev/null 2>&1 &
    while [ ! -f '{pid}' ]; do /bin/sleep 0.05; done;"#
    ));
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sleeper = pid_in(&pid_file);
    let ended = ends_within(sleeper, 30);
    if !ended {
        unsafe { libc::kill(sleeper, libc::SIGKILL) };
    }
    assert!(
        ended,
        "the agent's detached sleeper {sleeper} outlived the review"
    );
}
