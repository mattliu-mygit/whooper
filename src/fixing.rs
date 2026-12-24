//! The fix agents reviews start on their own ([fixes] auto), each a marker <state>/fixing/<run-id>
//! that names its ask, {"ask": n}, written once the ask started; before that, from right before the
//! review began to finish, it names the review's process, {"review": pid} (hold), so the review slot
//! the fix agent takes over is never free in between.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::fsx::{self, Result};

/// The folder of the markers in state.
const DIR: &str = "fixing";

fn marker(state: &Path, run_id: &str) -> PathBuf {
    state.join(DIR).join(run_id)
}

/// Marks ask of run_id as the fix agent its review started.
pub fn mark(state: &Path, run_id: &str, ask: u64) -> Result<()> {
    fs::create_dir_all(state.join(DIR))?;
    eevee_os::fs::write_atomic(
        &marker(state, run_id),
        json!({"ask": ask}).to_string().as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// Holds a review slot for the fix agent the review run_id, this process, is about to start.
pub fn hold(state: &Path, run_id: &str) -> Result<()> {
    fs::create_dir_all(state.join(DIR))?;
    eevee_os::fs::write_atomic(
        &marker(state, run_id),
        json!({"review": std::process::id()}).to_string().as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// Forgets run_id's fix agent, once its ask ended.
pub fn clear(state: &Path, run_id: &str) {
    let _ = fs::remove_file(marker(state, run_id));
}

/// How many fix agents reviews started still run, each of which holds a review slot (round.rs): the
/// markers whose ask reads as asking (ask::read_ask, which reads one whose process is gone as
/// interrupted), or whose review, about to start the ask, still runs. It deletes the rest, such as one
/// whose ask ended or whose run was deleted.
pub fn running(state: &Path) -> usize {
    look(state, true).0
}

/// How many markers running would delete, deleting them only with remove; each sweep calls it
/// (clean::sweep), as a round calls running only while reviews run on this Mac.
pub fn stale(state: &Path, remove: bool) -> usize {
    look(state, remove).1
}

/// How many markers name a fix agent that still runs (running), and how many name none, which it
/// deletes with remove.
fn look(state: &Path, remove: bool) -> (usize, usize) {
    let (mut asking, mut stale) = (0, 0);
    for path in fsx::entries(&state.join(DIR))
        .into_iter()
        // Not a marker a whole-file write still writes, under a name that starts with a dot.
        .filter(|path| !fsx::name_of(path).starts_with('.'))
    {
        let run_id = fsx::name_of(&path);
        let marker = fsx::read_json(&path).unwrap_or_default();
        let runs = match (marker["ask"].as_u64(), marker["review"].as_i64()) {
            (Some(n), _) => {
                let asks = state.join("runs").join(&run_id).join("asks");
                crate::ask::read_ask(&asks.join(format!("{n}.json")))
                    .is_some_and(|ask| ask["status"] == "asking")
            }
            (None, Some(pid)) => {
                // A live process ps didn't list means ps failed, as it can on a loaded Mac,
                // which says nothing about the review: its marker stays until a look that can.
                holds(&crate::lock::Processes::of([pid]), pid)
            }
            (None, None) => false,
        };
        if runs {
            asking += 1;
        } else {
            stale += 1;
            if remove {
                clear(state, &run_id);
            }
        }
    }
    (asking, stale)
}

/// Whether review pid still holds its slot, given what ps listed: it runs whooper-review, or ps
/// didn't list it though it lives.
fn holds(seen: &crate::lock::Processes, pid: i64) -> bool {
    seen.runs(pid, "whooper-review") || (!seen.listed(pid) && alive(pid))
}

/// Whether a process pid exists, by kill's check, which needs no other program.
pub(crate) fn alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// Forgets run_id's fix agent once ask, its ask, ended; a marker that names another ask stays.
pub fn ended(state: &Path, run_id: &str, ask: u64) {
    if fsx::read_json(&marker(state, run_id)).is_some_and(|m| m["ask"] == json!(ask)) {
        clear(state, run_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eevee_os::spawn::Spawn;
    use serde_json::Value;

    #[test]
    fn a_marker_names_the_ask_until_cleared() {
        let state = tempfile::tempdir().unwrap();
        hold(state.path(), "r1").unwrap();
        let path = state.path().join("fixing/r1");
        let pid = std::process::id();
        assert_eq!(fsx::read_json(&path), Some(json!({"review": pid})));
        mark(state.path(), "r1", 3).unwrap();
        assert_eq!(fsx::read_json(&path), Some(json!({"ask": 3})));
        ended(state.path(), "r1", 2);
        assert!(path.exists());
        ended(state.path(), "r1", 3);
        assert!(!path.exists());
        mark(state.path(), "r1", 3).unwrap();
        clear(state.path(), "r1");
        assert!(!path.exists());
    }

    #[test]
    fn a_review_ps_could_not_list_still_holds_its_slot_while_it_lives() {
        let me = i64::from(std::process::id());
        // ps that failed lists nothing: a live review keeps its slot, a gone one doesn't.
        let failed = crate::lock::Processes::listing(&[]);
        assert!(holds(&failed, me));
        assert!(!holds(&failed, 99_998_765));
        // ps that listed it as something else, a reused process ID, frees the slot.
        let other = crate::lock::Processes::listing(&[(me, "/bin/zsh")]);
        assert!(!holds(&other, me));
        let review = crate::lock::Processes::listing(&[(me, "/x/whooper review item.json")]);
        assert!(holds(&review, me));
    }

    #[test]
    fn running_counts_only_asking_fixers_and_drops_stale_markers() {
        let state = tempfile::tempdir().unwrap();
        // A process whose command line names whooper-ask, as an ask's does.
        let asker = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "whooper", "ask"])
            .spawn_locked()
            .unwrap();
        let ask = |run_id: &str, n: u64, record: Value| {
            let asks = state.path().join("runs").join(run_id).join("asks");
            fs::create_dir_all(&asks).unwrap();
            fs::write(asks.join(format!("{n}.json")), record.to_string()).unwrap();
        };
        let asking = json!({"status": "asking", "pid": asker.id(), "started_at": fsx::utc_stamp()});
        ask("running", 2, asking.clone());
        mark(state.path(), "running", 2).unwrap();
        // The marker names ask 2; ask 1 of the run is another conversation.
        ask("other", 1, asking.clone());
        ask(
            "other",
            2,
            json!({"status": "answered", "answer": "Fixed."}),
        );
        mark(state.path(), "other", 2).unwrap();
        // Its process is gone.
        ask(
            "dead",
            1,
            json!({"status": "asking", "pid": 999_999_999, "started_at": fsx::utc_stamp()}),
        );
        mark(state.path(), "dead", 1).unwrap();
        mark(state.path(), "no-run", 1).unwrap();
        // A review about to start its fix agent, and one that ended before it did.
        let reviewer = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "whooper", "review"])
            .spawn_locked()
            .unwrap();
        for (run_id, pid) in [("held", reviewer.id()), ("gone", 999_999_999)] {
            fs::write(
                state.path().join(DIR).join(run_id),
                json!({"review": pid}).to_string(),
            )
            .unwrap();
        }
        assert_eq!(running(state.path()), 2);
        let left: Vec<String> = fsx::entries(&state.path().join(DIR))
            .iter()
            .map(|p| fsx::name_of(p).to_string())
            .collect();
        assert_eq!(left, ["held", "running"]);
        for mut process in [asker, reviewer] {
            let _ = process.kill();
            let _ = process.wait();
        }
        assert_eq!(running(state.path()), 0);
        assert_eq!(running(&state.path().join("none")), 0);
    }

    #[test]
    fn stale_counts_the_markers_running_would_drop_and_drops_them_only_with_remove() {
        let state = tempfile::tempdir().unwrap();
        // An ask its process left asking, which reads as interrupted, and a run since deleted.
        let asks = state.path().join("runs/dead/asks");
        fs::create_dir_all(&asks).unwrap();
        fs::write(
            asks.join("1.json"),
            json!({"status": "asking", "pid": 999_999_999}).to_string(),
        )
        .unwrap();
        mark(state.path(), "dead", 1).unwrap();
        mark(state.path(), "no-run", 1).unwrap();
        assert_eq!(stale(state.path(), false), 2);
        assert_eq!(fsx::entries(&state.path().join(DIR)).len(), 2);
        assert_eq!(stale(state.path(), true), 2);
        assert!(fsx::entries(&state.path().join(DIR)).is_empty());
        assert_eq!(stale(state.path(), true), 0);
        assert_eq!(stale(&state.path().join("none"), false), 0);
    }
}
