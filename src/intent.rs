//! What the user decided about a PR, which no fact Whooper reads can tell it: parked, held out of the
//! reviews at every head until the user moves it out. It is one file per PR, intent.json in the PR's
//! folder of records under prs/; whooper status and select read it through crate::decide::hold.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fsx::{self, Result, read_object, str_of};

/// The file of a PR's intent in its folder of records.
pub const FILE: &str = "intent.json";

/// The user's intent for a PR, as intent.json holds it: {"state": "parked", "at": <Unix seconds>}.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Held out of the reviews at every head since at, until whooper park --undo or a rerun.
    Parked { at: i64 },
}

impl Intent {
    fn to_json(&self) -> Value {
        match self {
            Intent::Parked { at } => json!({"state": "parked", "at": at}),
        }
    }

    fn of_json(value: &Value) -> Option<Intent> {
        match value["state"].as_str()? {
            "parked" => Some(Intent::Parked {
                at: value["at"].as_i64()?,
            }),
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

/// The file that says migrate ran in the state folder.
const MIGRATED: &str = "migrations/intent-v1";

/// Turns the skip marks of an older Whooper into intents, once per state folder: a PR whose newest run
/// the user skipped is parked, as of the mark's time; a mark a sync wrote for a merged or closed PR
/// becomes nothing, since status reads that from the PR's state. Every mark is then deleted, so no
/// reader of the old file remains. A state folder with no runs has nothing to migrate and is left as it
/// is.
pub fn migrate(state: &Path) -> Result<()> {
    let runs = state.join("runs");
    if state.join(MIGRATED).exists() || !runs.is_dir() {
        return Ok(());
    }
    let mut seen = HashSet::new();
    for run in fsx::entries(&runs).into_iter().rev() {
        let ran = read_object(&run.join("run.json"));
        let pr = ran
            .as_ref()
            .and_then(|r| Some((str_of(r, "repo")?.to_string(), r.get("pr")?.as_i64()?)));
        let newest = pr.as_ref().is_some_and(|pr| seen.insert(pr.clone()));
        let mark = run.join(SKIPPED_BY_USER);
        let Some(text) = fsx::read_text(&mark) else {
            continue;
        };
        if let Some((repo, pr)) = pr.filter(|_| newest && text.trim().is_empty()) {
            let at = fs::metadata(&mark)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or_else(
                    || jiff::Timestamp::now().as_second(),
                    |d| d.as_secs() as i64,
                );
            write(state, &repo, pr, &Intent::Parked { at })?;
        }
        fs::remove_file(&mark)?;
    }
    let done = state.join(MIGRATED);
    fs::create_dir_all(done.parent().unwrap_or(state))?;
    fs::write(done, "")?;
    Ok(())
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
    fn migrate_leaves_a_state_folder_without_runs_alone() {
        let state = tempfile::tempdir().unwrap();
        migrate(state.path()).unwrap();
        assert!(!state.path().join(MIGRATED).exists());
    }
}
