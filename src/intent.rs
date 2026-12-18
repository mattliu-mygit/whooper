//! What the user decided about a PR, which no fact Whooper reads can tell it: parked, held out of the
//! reviews at every head until the user moves it out; done, or removed from the lists, at one head. It
//! is one file per PR, intent.json in the PR's folder of records under prs/; whooper status and select
//! read it through crate::decide::hold.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fsx::{self, Result, read_object, str_of};

/// The file of a PR's intent in its folder of records.
pub const FILE: &str = "intent.json";

/// The user's intent for a PR, as intent.json holds it: {"state": "parked", "at": <Unix seconds>},
/// or {"state": "done" or "removed", "head": <commit>, "at": <Unix seconds>}.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Held out of the reviews at every head since at, until whooper park --undo or a rerun.
    Parked { at: i64 },
    /// Finished with at head, without posting, since at (whooper done): no review at head, and new
    /// commits bring a re-review as for any finished review.
    Done { head: String, at: i64 },
    /// Off the user's lists at head since at (whooper remove): no review at head, while new commits
    /// or a new request bring the PR back.
    Removed { head: String, at: i64 },
}

impl Intent {
    fn to_json(&self) -> Value {
        match self {
            Intent::Parked { at } => json!({"state": "parked", "at": at}),
            Intent::Done { head, at } => json!({"state": "done", "head": head, "at": at}),
            Intent::Removed { head, at } => json!({"state": "removed", "head": head, "at": at}),
        }
    }

    fn of_json(value: &Value) -> Option<Intent> {
        let at = value["at"].as_i64()?;
        let head = || value["head"].as_str().map(String::from);
        match value["state"].as_str()? {
            "parked" => Some(Intent::Parked { at }),
            "done" => Some(Intent::Done { head: head()?, at }),
            "removed" => Some(Intent::Removed { head: head()?, at }),
            _ => None,
        }
    }
}

/// The intent file of repo's PR pr.
fn path(state: &Path, repo: &str, pr: i64) -> PathBuf {
    crate::status::records_folder(state, repo, pr).join(FILE)
}

/// The intent of repo's PR pr, or None when the user set none, or the file does not fit.
pub fn read(state: &Path, repo: &str, pr: i64) -> Option<Intent> {
    Intent::of_json(&fsx::read_json(&path(state, repo, pr))?)
}

/// Whether the user parked repo's PR pr.
pub fn parked(state: &Path, repo: &str, pr: i64) -> bool {
    matches!(read(state, repo, pr), Some(Intent::Parked { .. }))
}

/// Sets the intent of repo's PR pr, replacing any it had.
pub fn write(state: &Path, repo: &str, pr: i64, intent: &Intent) -> Result<()> {
    let path = path(state, repo, pr);
    fs::create_dir_all(path.parent().unwrap_or(state))?;
    fsx::write_file(&path, &fsx::pretty(&intent.to_json()), false)?;
    Ok(())
}

/// Clears the intent of repo's PR pr; returns whether it had one.
pub fn clear(state: &Path, repo: &str, pr: i64) -> Result<bool> {
    match fs::remove_file(path(state, repo, pr)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The empty file whooper skip left in the folder of a run the user skipped, before park replaced it;
/// a sync wrote it too, with merged or closed in it, for a PR GitHub merged or closed.
const SKIPPED_BY_USER: &str = "skipped-by-user";

/// The files that say each migration ran in the state folder.
const MIGRATED: &str = "migrations/intent-v1";
const MIGRATED_REMOVALS: &str = "migrations/intent-v2";

/// The record status whooper queue remove wrote at a queued review's head, before unqueue and remove
/// replaced it.
const UNQUEUED: &str = "unqueued";

/// Turns the marks of an older Whooper into intents, each kind once per state folder (skips, then
/// removals), so no reader of the old marks remains. A state folder with nothing to migrate is left as
/// it is. Commands that start together may run it at once, so each step is safe to repeat.
pub fn migrate(state: &Path) -> Result<()> {
    migrate_skips(state)?;
    migrate_removals(state)
}

/// Whether the migration whose file is done ran in the state folder.
fn ran(state: &Path, done: &str) -> bool {
    state.join(done).exists()
}

/// Leaves the file that says the migration done ran.
fn mark_ran(state: &Path, done: &str) -> Result<()> {
    let done = state.join(done);
    fs::create_dir_all(done.parent().unwrap_or(state))?;
    fsx::write_file(&done, "", false)?;
    Ok(())
}

/// Deletes the old mark at path; one already gone is fine, since a command that started at the same
/// time may be running the same migration.
fn remove_mark(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The modification time of path in Unix seconds, or now when it cannot be read.
fn written_at(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(
            || jiff::Timestamp::now().as_second(),
            |d| d.as_secs() as i64,
        )
}

/// A run's PR, from its run.json: its repo, number, and the head the run reviewed.
type RunPr = (String, i64, Option<String>);

/// The run folders, newest first, each with its PR, and whether it is the newest run of that PR; a run
/// whose run.json names no PR, such as local work's, has None.
fn runs_newest_first(state: &Path) -> Vec<(PathBuf, Option<RunPr>, bool)> {
    let mut seen = HashSet::new();
    fsx::entries(&state.join("runs"))
        .into_iter()
        .rev()
        .map(|run| {
            let ran = read_object(&run.join("run.json"));
            let pr = ran.as_ref().and_then(|r| {
                Some((
                    str_of(r, "repo")?.to_string(),
                    r.get("pr")?.as_i64()?,
                    str_of(r, "head_sha").map(String::from),
                ))
            });
            let newest = pr
                .as_ref()
                .is_some_and(|(repo, pr, _)| seen.insert((repo.clone(), *pr)));
            (run, pr, newest)
        })
        .collect()
}

/// Turns the skip marks of an older Whooper into intents, once per state folder: a PR whose newest run
/// the user skipped is parked, as of the mark's time; a mark a sync wrote for a merged or closed PR
/// becomes nothing, since status reads that from the PR's state. Every mark is then deleted. A state
/// folder with no runs has nothing to migrate and is left as it is.
fn migrate_skips(state: &Path) -> Result<()> {
    if ran(state, MIGRATED) || !state.join("runs").is_dir() {
        return Ok(());
    }
    for (run, pr, newest) in runs_newest_first(state) {
        let mark = run.join(SKIPPED_BY_USER);
        let Some(text) = fsx::read_text(&mark) else {
            continue;
        };
        if let Some((repo, pr, _)) = pr.filter(|_| newest && text.trim().is_empty()) {
            write(
                state,
                &repo,
                pr,
                &Intent::Parked {
                    at: written_at(&mark),
                },
            )?;
        }
        remove_mark(&mark)?;
    }
    mark_ran(state, MIGRATED)
}

/// Turns the removal marks of an older Whooper into intents, once per state folder, after
/// migrate_skips: a PR whose newest run the user removed is removed at that run's head, and a PR whose
/// review the user took off the queue is removed at the head of its newest unqueued record, as of the
/// mark's time, unless the PR has an intent already, such as parked, which holds at every head, or that
/// head is the one its newest run reviewed: the old unqueue held back a review at a new head but never
/// hid the one shown, such as after a rerun at the same head taken off the queue. Every
/// removal mark of a PR's run and every unqueued record is then deleted; local work, which has no PR,
/// keeps its removal mark (crate::status::LOCAL_REMOVED). A state folder with no runs and no records has
/// nothing to migrate and is left as it is.
fn migrate_removals(state: &Path) -> Result<()> {
    let prs = state.join("prs");
    if ran(state, MIGRATED_REMOVALS) || !state.join("runs").is_dir() && !prs.is_dir() {
        return Ok(());
    }
    let mut shown = HashMap::new();
    for (run, pr, newest) in runs_newest_first(state) {
        if let Some((repo, pr, Some(head))) = pr.as_ref().filter(|_| newest) {
            shown.insert(
                crate::status::records_folder(state, repo, *pr),
                head.clone(),
            );
        }
        let mark = run.join(crate::status::LOCAL_REMOVED);
        let Some((repo, pr, head)) = pr.filter(|_| {
            mark.exists() && crate::status::parse_run_id(&fsx::name_of(&run)).is_some()
        }) else {
            continue;
        };
        if let Some(head) = head.filter(|_| newest && read(state, &repo, pr).is_none()) {
            let at = written_at(&mark);
            write(state, &repo, pr, &Intent::Removed { head, at })?;
        }
        remove_mark(&mark)?;
    }
    for folder in fsx::entries(&prs) {
        let unqueued: Vec<PathBuf> = fsx::entries(&folder)
            .into_iter()
            .filter(|p| {
                fsx::name_of(p) != FILE
                    && read_object(p).is_some_and(|r| str_of(&r, "status") == Some(UNQUEUED))
            })
            .collect();
        let intent = folder.join(FILE);
        let newest = unqueued.iter().max_by_key(|p| written_at(p)).map(|p| {
            let name = fsx::name_of(p);
            let head = name.split('.').next().unwrap_or_default().to_string();
            (head, written_at(p))
        });
        let held = |(head, _): &(String, i64)| !intent.exists() && shown.get(&folder) != Some(head);
        if let Some((head, at)) = newest.filter(held) {
            let removed = Intent::Removed { head, at };
            fsx::write_file(&intent, &fsx::pretty(&removed.to_json()), false)?;
        }
        for record in unqueued {
            remove_mark(&record)?;
        }
    }
    mark_ran(state, MIGRATED_REMOVALS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(state: &Path, id: &str, repo: &str, pr: i64, mark: Option<&str>) -> PathBuf {
        let run = state.join("runs").join(id);
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("run.json"),
            json!({"repo": repo, "pr": pr}).to_string(),
        )
        .unwrap();
        if let Some(text) = mark {
            fs::write(run.join(SKIPPED_BY_USER), text).unwrap();
        }
        run
    }

    #[test]
    fn an_intent_reads_back_as_written_and_clears() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        assert_eq!(read(state, "o/r", 12), None);
        write(state, "o/r", 12, &Intent::Parked { at: 7 }).unwrap();
        assert_eq!(read(state, "o/r", 12), Some(Intent::Parked { at: 7 }));
        assert!(parked(state, "o/r", 12));
        assert!(!parked(state, "o/r", 13));
        assert!(clear(state, "o/r", 12).unwrap());
        assert!(!clear(state, "o/r", 12).unwrap());
        assert_eq!(read(state, "o/r", 12), None);
        for intent in [
            Intent::Done {
                head: "h1".into(),
                at: 8,
            },
            Intent::Removed {
                head: "h2".into(),
                at: 9,
            },
        ] {
            write(state, "o/r", 12, &intent).unwrap();
            assert_eq!(read(state, "o/r", 12), Some(intent));
            assert!(!parked(state, "o/r", 12));
        }
    }

    #[test]
    fn migrate_parks_a_pr_whose_newest_run_the_user_skipped_and_deletes_every_mark() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        // Skipped by the user: parked.
        let user = run(state, "20310801T100000Z-12", "o/r", 12, Some(""));
        // Skipped by a sync for a merged PR: nothing.
        let merged = run(state, "20310801T100000Z-13", "o/r", 13, Some("merged\n"));
        // Only the newest run counts: an earlier skip holds nothing back.
        let earlier = run(state, "20310801T100000Z-14", "o/r", 14, Some(""));
        run(state, "20310801T110000Z-14", "o/r", 14, None);
        migrate(state).unwrap();
        assert!(matches!(
            read(state, "o/r", 12),
            Some(Intent::Parked { .. })
        ));
        assert_eq!(read(state, "o/r", 13), None);
        assert_eq!(read(state, "o/r", 14), None);
        for run in [user, merged, earlier] {
            assert!(!run.join(SKIPPED_BY_USER).exists());
        }
        // It runs once: a mark that comes back after is left alone.
        let again = run(state, "20310801T120000Z-15", "o/r", 15, Some(""));
        migrate(state).unwrap();
        assert!(again.join(SKIPPED_BY_USER).exists());
        assert_eq!(read(state, "o/r", 15), None);
    }

    #[test]
    fn migrate_removes_a_pr_at_its_newest_removed_runs_head_or_its_unqueued_head() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let removed = |id: &str, pr: i64, head: &str| {
            let run = run(state, id, "o/r", pr, None);
            let ran = json!({"repo": "o/r", "pr": pr, "head_sha": head});
            fs::write(run.join("run.json"), ran.to_string()).unwrap();
            fs::write(run.join(crate::status::LOCAL_REMOVED), "").unwrap();
            run
        };
        // The newest run removed: removed at its head.
        let newest = removed("20310801T100000Z-12", 12, "h12");
        // An earlier run removed: nothing, as the newest run is not.
        let earlier = removed("20310801T100000Z-13", 13, "h13");
        run(state, "20310801T110000Z-13", "o/r", 13, None);
        // Removed and parked: parked, which v1 wrote from the skip, holds.
        let both = removed("20310801T100000Z-14", 14, "h14");
        fs::write(both.join(SKIPPED_BY_USER), "").unwrap();
        // Local work keeps its mark.
        let local = state.join("runs").join("20310801T100000Z-local");
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join(crate::status::LOCAL_REMOVED), "").unwrap();
        // Taken off the queue at h2 after h1, newer than the h1 its newest run reviewed: removed at h2;
        // its records go.
        run(state, "20310801T100000Z-15", "o/r", 15, None);
        let ran = json!({"repo": "o/r", "pr": 15, "head_sha": "h1"});
        fs::write(
            state.join("runs/20310801T100000Z-15/run.json"),
            ran.to_string(),
        )
        .unwrap();
        let records = crate::status::records_folder(state, "o/r", 15);
        fs::create_dir_all(&records).unwrap();
        let unqueued = r#"{"status": "unqueued", "failures": 0}"#;
        fs::write(records.join("h1.first_review.json"), unqueued).unwrap();
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(records.join("h1.first_review.json"))
            .unwrap()
            .set_modified(older)
            .unwrap();
        fs::write(records.join("h2.re_review.json"), unqueued).unwrap();
        fs::write(
            records.join("h0.first_review.json"),
            r#"{"status": "done"}"#,
        )
        .unwrap();
        // Rerun at the head its newest run reviewed, then taken off the queue: nothing, as the old
        // unqueue hid no review; its record goes.
        run(state, "20310801T100000Z-16", "o/r", 16, None);
        let ran = json!({"repo": "o/r", "pr": 16, "head_sha": "h16"});
        fs::write(
            state.join("runs/20310801T100000Z-16/run.json"),
            ran.to_string(),
        )
        .unwrap();
        let rerun = crate::status::records_folder(state, "o/r", 16);
        fs::create_dir_all(&rerun).unwrap();
        fs::write(rerun.join("h16.re_review.json"), unqueued).unwrap();
        migrate(state).unwrap();
        let head = |pr| match read(state, "o/r", pr) {
            Some(Intent::Removed { head, .. }) => Some(head),
            _ => None,
        };
        assert_eq!(head(12), Some("h12".into()));
        assert_eq!(read(state, "o/r", 13), None);
        assert!(parked(state, "o/r", 14));
        assert_eq!(head(15), Some("h2".into()));
        assert_eq!(read(state, "o/r", 16), None);
        assert!(fsx::entries(&rerun).is_empty());
        for run in [newest, earlier, both] {
            assert!(!run.join(crate::status::LOCAL_REMOVED).exists());
        }
        assert!(local.join(crate::status::LOCAL_REMOVED).exists());
        assert_eq!(
            fsx::entries(&records)
                .iter()
                .map(|p| fsx::name_of(p))
                .collect::<Vec<_>>(),
            ["h0.first_review.json", FILE]
        );
        // It runs once, after v1 ran on its own (an older Whooper): a mark that comes back is left.
        let again = removed("20310801T120000Z-17", 17, "h17");
        migrate(state).unwrap();
        assert!(again.join(crate::status::LOCAL_REMOVED).exists());
    }

    #[test]
    fn migrations_that_race_over_one_state_folder_all_succeed() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        for pr in 0..400 {
            let id = format!("20310801T100000Z-{pr}");
            let run = run(state, &id, "o/r", pr, Some(""));
            let ran = json!({"repo": "o/r", "pr": pr, "head_sha": "h"});
            fs::write(run.join("run.json"), ran.to_string()).unwrap();
            fs::write(run.join(crate::status::LOCAL_REMOVED), "").unwrap();
            let records = crate::status::records_folder(state, "o/r", pr + 1000);
            fs::create_dir_all(&records).unwrap();
            fs::write(
                records.join("h.first_review.json"),
                r#"{"status": "unqueued"}"#,
            )
            .unwrap();
        }
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let racers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        migrate(state)
                    })
                })
                .collect();
            for racer in racers {
                racer.join().unwrap().unwrap();
            }
        });
        assert!(parked(state, "o/r", 7));
        assert!(matches!(
            read(state, "o/r", 1007),
            Some(Intent::Removed { .. })
        ));
        assert!(state.join(MIGRATED).exists());
        assert!(state.join(MIGRATED_REMOVALS).exists());
    }

    #[test]
    fn migrate_leaves_a_state_folder_without_runs_alone() {
        let state = tempfile::tempdir().unwrap();
        migrate(state.path()).unwrap();
        assert!(!state.path().join(MIGRATED).exists());
        assert!(!state.path().join(MIGRATED_REMOVALS).exists());
    }
}
