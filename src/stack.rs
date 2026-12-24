//! A review's whole stack, which the walkthrough's Stack section draws: the PRs below the review's PR
//! down to the trunk and the PRs built on it, each with its number, title, state, branches, and each
//! reviewer's newest review, from which the stack panel takes the user's (status::github_review), read
//! from GitHub as whooper request reads a stack (request::tree_of), at most 40 PRs, and saved as
//! stack.json in the run folder. whooper review saves it as it fetches the PR's details, and whooper
//! sync reads it again for each newest review in a stack, and for a few open PRs' newest reviews that
//! have none, such as those from before Whooper saved stacks. Each reads GitHub with the user's gh login
//! and posts nothing.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::fsx::{self, Result, read_json};

/// The file in a run folder that holds the PR's stack.
pub const FILE: &str = "stack.json";

/// The stack saved in run, or None before Whooper saved one.
pub fn read(run: &Path) -> Option<Value> {
    read_json(&run.join(FILE)).filter(Value::is_object)
}

/// How many PRs the stack saved in run holds; 0 without one.
pub fn size(run: &Path) -> usize {
    read(run)
        .and_then(|s| s["prs"].as_array().map(Vec::len))
        .unwrap_or(0)
}

fn save(run: &Path, line: &Value) -> std::io::Result<()> {
    let mut saved = line.clone();
    saved["fetched_at"] = Value::String(fsx::iso(&fsx::now()));
    eevee_os::fs::write_atomic(
        &run.join(FILE),
        (fsx::pretty(&saved) + "\n").as_bytes(),
        0o600,
    )
}

/// One review whose stack a read saves: its run folder, and its PR.
pub struct Target {
    pub run: PathBuf,
    pub repo: String,
    pub pr: i64,
}

/// Reads the stack of each target's PR and saves it in the target's run folder, one read of GitHub per
/// stack: a read for one PR finds the whole stack, so a later target that read found takes its line
/// from it. After max_reads reads, a target no read found keeps what it saved before. A read that
/// fails keeps what each of its targets saved before, and returns why, the target's PR first, for the
/// caller to report; a stop still ends the whole call.
pub fn save_all(targets: &[Target], max_reads: usize) -> Result<Vec<String>> {
    let mut failed = vec![];
    let mut done = vec![false; targets.len()];
    let mut reads = 0;
    for i in 0..targets.len() {
        if done[i] || reads == max_reads {
            continue;
        }
        reads += 1;
        let target = &targets[i];
        let tree = match crate::request::tree_of(&target.repo, target.pr) {
            Ok(tree) => tree,
            Err(e) => {
                crate::proc::check()?;
                let why = e.message.trim_start_matches("whooper-request: ");
                failed.push(format!("{}#{}: {why}", target.repo, target.pr));
                continue;
            }
        };
        if !tree.has(&target.repo, target.pr) {
            failed.push(format!(
                "{}#{}: GitHub has no such pull request",
                target.repo, target.pr
            ));
            continue;
        }
        for (j, other) in targets.iter().enumerate().skip(i) {
            if done[j] || !tree.has(&other.repo, other.pr) {
                continue;
            }
            done[j] = true;
            if let Err(e) = save(&other.run, &tree.line(&other.repo, other.pr)) {
                failed.push(format!("{}#{}: {e}", other.repo, other.pr));
            }
        }
    }
    Ok(failed)
}
