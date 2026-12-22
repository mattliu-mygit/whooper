//! Black-box tests of Started (common.rs), the guard of a long-running whooper command a test starts:
//! however the test process ends, by a failed assertion, a SIGKILL, or a Ctrl-C, the whooper run it
//! started ends with it, so no whooper run polls on with a deleted throwaway folder.

use std::fs;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use crate::common::*;
use eevee_sandbox::spawn::Spawn;

/// The file in which starts_whooper_run_and_waits says the whooper run it started, and its folder.
const SAY: &str = "WHOOPER_TEST_STARTED_SAY";

/// Set to make starts_whooper_run_and_waits fail once its whooper run holds its lock.
const FAIL: &str = "WHOOPER_TEST_STARTED_FAIL";

/// Not a test of its own but the test process the tests below start and end: it starts whooper run,
/// writes the run's process ID and the Whooper's folder to the file $WHOOPER_TEST_STARTED_SAY names
/// once the run holds its lock, and then fails, or waits to be killed.
#[test]
#[ignore = "run by whooper_run_ends_when_* in a test process of its own"]
fn starts_whooper_run_and_waits() {
    let Ok(say) = std::env::var(SAY) else { return };
    let w = Whooper::new();
    let run = w.start(&["run"], &w.root().join("log"));
    wait_for("whooper run to take its lock", || {
        w.state.join("run.lock/pid").exists()
    });
    let written = format!("{say}.new");
    fs::write(&written, format!("{}\n{}\n", run.id(), w.root().display())).unwrap();
    fs::rename(&written, &say).unwrap();
    assert!(std::env::var(FAIL).is_err(), "failed as asked");
    std::thread::sleep(std::time::Duration::from_secs(600));
}

/// How the test process that started whooper run ends.
enum End {
    Fails,
    Killed,
    Interrupted,
}

/// Runs starts_whooper_run_and_waits in a test process of its own, ends that process as end says,
/// and fails unless the whooper run it started ends too, killing the run when it doesn't; then
/// deletes the run's folder, which a killed test process leaves.
fn whooper_run_ends_with_its_test(end: End) {
    let scratch = tempfile::tempdir().unwrap();
    let say = scratch.path().join("said");
    let mut test = Command::new(std::env::current_exe().unwrap());
    test.args([
        "started::starts_whooper_run_and_waits",
        "--exact",
        "--ignored",
    ])
    .env(SAY, &say)
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    // A group of its own, as cargo test's in a terminal is, so a Ctrl-C reaches it but not this test.
    .process_group(0);
    if matches!(end, End::Fails) {
        test.env(FAIL, "1");
    }
    let mut test = test.spawn_locked().unwrap();
    wait_for("the test to start whooper run", || {
        say.exists() || test.try_wait().unwrap().is_some()
    });
    let said = fs::read_to_string(&say).unwrap();
    let (pid, root) = said.trim_end().split_once('\n').unwrap();
    let pid: i32 = pid.parse().unwrap();
    match end {
        End::Fails => {}
        End::Killed => unsafe {
            libc::kill(test.id() as i32, libc::SIGKILL);
        },
        End::Interrupted => unsafe {
            libc::killpg(test.id() as i32, libc::SIGINT);
        },
    }
    let status = test.wait().unwrap();
    // Started stops a run with a TERM and gives it 8 seconds before a SIGKILL.
    let ended = ends_within(pid, 12);
    if !ended {
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    // A test process that a signal ended never dropped its Whooper, whose folder stays.
    let _ = fs::remove_dir_all(root);
    assert!(
        ended,
        "the test ended ({status}) and left whooper run, process {pid}, running"
    );
}

#[test]
fn whooper_run_ends_when_its_test_fails() {
    whooper_run_ends_with_its_test(End::Fails);
}

#[test]
fn whooper_run_ends_when_its_test_is_killed() {
    whooper_run_ends_with_its_test(End::Killed);
}

#[test]
fn whooper_run_ends_when_its_test_is_interrupted() {
    whooper_run_ends_with_its_test(End::Interrupted);
}
