//! The fix agents reviews start on their own ([fixes] auto), each a marker <state>/fixing/<run-id>
//! that names its ask, {"ask": n}, written once the ask started.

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
    fsx::write_file(
        &marker(state, run_id),
        &json!({"ask": ask}).to_string(),
        false,
    )?;
    Ok(())
}

/// Forgets run_id's fix agent, once its ask ended.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called once the round counts automatic fixers")
)]
pub fn clear(state: &Path, run_id: &str) {
    let _ = fs::remove_file(marker(state, run_id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_names_the_ask_until_cleared() {
        let state = tempfile::tempdir().unwrap();
        mark(state.path(), "r1", 3).unwrap();
        let path = state.path().join("fixing/r1");
        assert_eq!(fsx::read_json(&path), Some(json!({"ask": 3})));
        clear(state.path(), "r1");
        assert!(!path.exists());
    }
}
