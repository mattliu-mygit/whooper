//! The fix agents reviews start on their own ([fixes] auto), each a marker <state>/fixing/<run-id>
//! that names its chat, {"chat": id}, written once the chat started (src/ask_chat.rs); before that,
//! from right before the review began to finish, it names the review's process, {"review": pid}
//! (hold), so the review slot the fix agent takes over is never free in between.

use std::fs;
use std::path::{Path, PathBuf};

use eevee_chat::ChatId;
use serde_json::json;

use crate::fsx::{self, Result};

/// The folder of the markers in state.
const DIR: &str = "fixing";

fn marker(state: &Path, run_id: &str) -> PathBuf {
    state.join(DIR).join(run_id)
}

/// Marks chat of run_id as the fix agent its review started.
pub fn mark(state: &Path, run_id: &str, chat: &ChatId) -> Result<()> {
    fs::create_dir_all(state.join(DIR))?;
    eevee_os::fs::write_atomic(
        &marker(state, run_id),
        json!({"chat": chat.as_str()}).to_string().as_bytes(),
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

/// Forgets run_id's fix agent, once its chat ended its turn.
pub fn clear(state: &Path, run_id: &str) {
    let _ = fs::remove_file(marker(state, run_id));
}

/// How many fix agents reviews started still run, each of which holds a review slot (round.rs): the
/// markers whose chat is busy (ask_chat::jobs), or whose review, about to start the chat, still
/// runs. It deletes the rest, such as one whose chat ended its turn or whose run was deleted.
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
        let runs = match (marker["chat"].as_str(), marker["review"].as_i64()) {
            (Some(chat), _) => {
                let run = state.join("runs").join(&run_id);
                crate::ask_chat::jobs(state, &run)
                    .iter()
                    .any(|job| job.id.as_str() == chat && job.busy)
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

/// Forgets run_id's fix agent once chat, its chat, ended its turn; a marker that names another
/// chat, or the review about to start one, stays.
pub fn ended(state: &Path, run_id: &str, chat: &ChatId) {
    if fsx::read_json(&marker(state, run_id)).is_some_and(|m| m["chat"] == chat.as_str()) {
        clear(state, run_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eevee_os::spawn::Spawn;

    /// A fix agent's chat of run_id in state's store, listed in its run's chats.json, with a message
    /// waiting when busy.
    fn fixer(state: &Path, run_id: &str, busy: bool) -> ChatId {
        let run = state.join("runs").join(run_id);
        fs::create_dir_all(&run).unwrap();
        let store = crate::ask_chat::store(state).unwrap();
        let settings = json!({"run_id": run_id, "agent": "claude", "kind": "fixes"});
        let chat = eevee_chat::actions::new_chat(&store, settings, None).unwrap();
        crate::ask_chat::list(&run, &chat).unwrap();
        if busy {
            eevee_chat::actions::send(&store, &chat, "Fix them.").unwrap();
        }
        chat
    }

    #[test]
    fn a_marker_names_the_chat_until_cleared() {
        let state = tempfile::tempdir().unwrap();
        hold(state.path(), "r1").unwrap();
        let path = state.path().join("fixing/r1");
        let pid = std::process::id();
        assert_eq!(fsx::read_json(&path), Some(json!({"review": pid})));
        let (chat, other) = (
            fixer(state.path(), "r1", false),
            fixer(state.path(), "r2", false),
        );
        mark(state.path(), "r1", &chat).unwrap();
        assert_eq!(fsx::read_json(&path), Some(json!({"chat": chat.as_str()})));
        ended(state.path(), "r1", &other);
        assert!(path.exists());
        ended(state.path(), "r1", &chat);
        assert!(!path.exists());
        mark(state.path(), "r1", &chat).unwrap();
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
    fn running_counts_only_busy_fixers_and_drops_stale_markers() {
        let state = tempfile::tempdir().unwrap();
        let running_chat = fixer(state.path(), "running", true);
        mark(state.path(), "running", &running_chat).unwrap();
        // Its chat ended its turn.
        let idle = fixer(state.path(), "idle", false);
        mark(state.path(), "idle", &idle).unwrap();
        // A chat its run no longer lists.
        let unlisted = fixer(state.path(), "other", true);
        fs::write(
            state.path().join(DIR).join("no-run"),
            json!({"chat": unlisted.as_str()}).to_string(),
        )
        .unwrap();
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
        let mut reviewer = reviewer;
        let _ = reviewer.kill();
        let _ = reviewer.wait();
        assert_eq!(running(state.path()), 1);
        assert_eq!(running(&state.path().join("none")), 0);
    }

    #[test]
    fn stale_counts_the_markers_running_would_drop_and_drops_them_only_with_remove() {
        let state = tempfile::tempdir().unwrap();
        // A chat that ended its turn, and a run since deleted.
        let idle = fixer(state.path(), "idle", false);
        mark(state.path(), "idle", &idle).unwrap();
        mark(state.path(), "no-run", &idle).unwrap();
        assert_eq!(stale(state.path(), false), 2);
        assert_eq!(fsx::entries(&state.path().join(DIR)).len(), 2);
        assert_eq!(stale(state.path(), true), 2);
        assert!(fsx::entries(&state.path().join(DIR)).is_empty());
        assert_eq!(stale(state.path(), true), 0);
        assert_eq!(stale(&state.path().join("none"), false), 0);
    }
}
