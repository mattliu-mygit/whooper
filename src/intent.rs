//! What the user decided about a PR, which no fact Whooper reads can tell it: parked, held out of the
//! reviews at every head until the user moves it out; done, or removed from the lists, at one head. It
//! is one file per PR, intent.json in the PR's folder of records under prs/; whooper status and select
//! read it through crate::decide::hold.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fsx::{self, Result};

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

    pub(crate) fn of_json(value: &Value) -> Option<Intent> {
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
    eevee_os::fs::write_atomic(&path, fsx::pretty(&intent.to_json()).as_bytes(), 0o600)?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
