//! No-op rebases. When a PR's head moves, as a poll, the recheck list, or a sync finds it, and the PR's
//! own change at the new head is the change its newest review read, the review carries forward to the
//! new head instead of a new review starting: rebased.json in the run folder names the new head, and
//! rebased.patch holds the PR's change there, the diff whooper-review would save as diff.patch. The
//! run keeps its findings and drafts, whose lines stay counted in diff.patch, as the page shows them,
//! and whooper-submit posts them on the new head, each on the same line of the same hunk there
//! (diff::remap_line). The record at the new head says done, with carried_from naming the run, so
//! whooper-select starts no review of that head. A head the user asked to review, with Rerun or a
//! request, goes through the same check in select and sync, and whooper-review makes it again as it
//! starts (carry_asked) for a review that reaches it another way; only Review anyway's full review, or
//! a follow-up of new replies the PR's newest review hasn't read (candidate), reviews such a head.
//!
//! The PR's change at a head is git diff from the merge base of that head and the base the review would
//! diff against, the base branch, or the parent PR's head a request of a stacked PR names, to the head;
//! two such changes are the same when diff::context_changed_hunks finds no hunk that differs. A change whose added and removed lines
//! are the same but whose unchanged lines around them differ in some hunks, as when the base edited code
//! beside the PR's lines (diff::context_changed_hunks), carries forward too while no finding or added
//! comment sits in those hunks, which rebased.json lists as beside; one that does gets a review, as does
//! a change that differs in any added or removed line.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::config::repo_clone;
use crate::diff;
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::status::{findings_schema, read_review, running_runs};
use crate::work::{newest_run, record_path};
use eevee_os::spawn::Spawn;

/// The file in a run folder that says the run's review carries forward to a newer head of its PR.
pub const REBASED: &str = "rebased.json";
/// The PR's change at that head, from the merge base there, as diff.patch holds it at the reviewed head.
pub const REBASED_PATCH: &str = "rebased.patch";

/// A head move to check: the PR's newest review, in run, and the work item at the new head.
pub struct Move {
    pub run: PathBuf,
    pub item: Object,
}

fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The head a run's review applies to: the head rebased.json carried it to, else the head it read.
pub fn applies_to(run: &Path, ran: &Object) -> Option<String> {
    read_object(&run.join(REBASED))
        .and_then(|r| str_of(&r, "head_sha").map(String::from))
        .or_else(|| str_of(ran, "head_sha").map(String::from))
}

/// The merge base run's review read head's change from: rebased.json's when it carried the review to
/// head, run.json's when head is the head it read; None for another head or a run that saved none.
pub fn merge_base_at(run: &Path, head: &str) -> Option<String> {
    [REBASED, "run.json"]
        .into_iter()
        .filter_map(|file| read_object(&run.join(file)))
        .find(|at| str_of(at, "head_sha") == Some(head))
        .and_then(|at| str_of(&at, "merge_base").map(String::from))
}

/// The move from item's PR's newest review to item's head, when a carry could keep that review: the
/// review finished with findings that fit, of item's kind, at another head than item's, which it
/// was not carried to already, has its diff.patch, and the user did not park its PR. None too when
/// the user asked for a full review (Review anyway), or for a follow-up of new replies that review
/// hasn't read, which only a review can judge: the follow-up counted them against its since_run, the
/// PR's newest review when it was queued, and a review that started after that read them.
pub fn candidate(state: &Path, item: &Object) -> Option<Move> {
    let head = str_of(item, "head_sha").filter(|h| is_sha(h))?;
    if item.get("force_full") == Some(&json!(true)) {
        return None;
    }
    let (repo, pr) = (
        str_of(item, "repo")?,
        item.get("pr").and_then(Value::as_i64)?,
    );
    let (run, ran) = newest_run(state, repo, pr)?;
    let follow = item.get("follow_up").cloned().unwrap_or_default();
    // Run IDs start with when the run started, so they sort by it.
    let unread = follow["new_replies"].as_u64().is_some_and(|n| n > 0)
        && !follow["since_run"]
            .as_str()
            .is_some_and(|since| fsx::name_of(&run).as_str() > since);
    if unread
        || ran.get("kind") != item.get("kind")
        || applies_to(&run, &ran).as_deref() == Some(head)
        || crate::intent::parked(state, repo, pr)
        || !run.join("diff.patch").is_file()
        || read_review(&run, &running_runs(state), &findings_schema().ok()?).outcome != "reviewed"
    {
        return None;
    }
    Some(Move {
        run,
        item: item.clone(),
    })
}

/// git in clone, without an external diff tool or context lines from the environment, as
/// whooper-review runs it; what it printed, or its error output.
pub(crate) fn git(clone: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(args)
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .stdin(Stdio::null())
        .output_locked()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// For each move of one repo, the merge base at its new head and the PR's change there, or None when
/// git could not diff it; or why the fetch failed.
type Changes = std::result::Result<Vec<Option<(String, String)>>, String>;

/// The merge base and the PR's change at each move's new head, all of one repo, from one fetch into
/// the repo's clone under its flock, as whooper-review fetches; None for a move git could not diff.
fn changes(repo: &str, moves: &[&Move]) -> Result<Changes> {
    let clone = repo_clone(repo);
    if !clone.join(".git").is_dir() {
        return Ok(Err(format!("no clone of {repo} at {}", clone.display())));
    }
    let _held = crate::lock::clone_write(&clone.join(".git"))?;
    let refs = |i: usize, end: &str| format!("refs/whooper/rebase/{i}/{end}");
    let mut fetch = vec![
        "fetch".to_string(),
        "--quiet".into(),
        "--no-write-fetch-head".into(),
        "origin".into(),
    ];
    for (i, m) in moves.iter().enumerate() {
        // As whooper-review does: a stacked PR's request names its parent's head, which holds at the
        // head it was asked at; any other item diffs against the base branch.
        let base = str_of(&m.item, "base_sha")
            .filter(|b| is_sha(b))
            .or(str_of(&m.item, "base_ref"))
            .unwrap_or_default();
        fetch.push(format!(
            "{}:{}",
            str_of(&m.item, "head_sha").unwrap_or_default(),
            refs(i, "head")
        ));
        fetch.push(format!("{base}:{}", refs(i, "base")));
    }
    let fetched = git(
        &clone,
        &fetch.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut found = Vec::new();
    if fetched.is_ok() {
        for (i, m) in moves.iter().enumerate() {
            let head = str_of(&m.item, "head_sha").unwrap_or_default();
            let change =
                git(&clone, &["merge-base", &refs(i, "head"), &refs(i, "base")]).and_then(|base| {
                    let base = base.trim().to_string();
                    // The head's own .gitattributes, as whooper-review's diff in the head worktree reads them.
                    let attributes = format!("attr.tree={head}");
                    let mut args = vec!["-c", &attributes];
                    args.extend(crate::review::PLAIN_DIFF);
                    args.extend(["--abbrev=12", &base, head]);
                    git(&clone, &args).map(|patch| (base, patch))
                });
            found.push(change.ok());
        }
    }
    // One git call deletes every ref the fetch wrote.
    delete_refs(
        &clone,
        (0..moves.len()).flat_map(|i| ["head", "base"].map(|end| refs(i, end))),
    );
    Ok(fetched.map(|_| found))
}

/// Deletes refs from clone with one git call, as after a fetch into them; a ref that is not there is
/// left as it is.
pub(crate) fn delete_refs(clone: &Path, refs: impl IntoIterator<Item = String>) {
    let deletes: String = refs.into_iter().map(|r| format!("delete {r}\n")).collect();
    if let Ok(mut child) = Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_locked()
    {
        if let Some(mut input) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut input, deletes.as_bytes());
        }
        let _ = child.wait();
    }
}

/// Carries move's review forward to its new head, whose merge base is base and change patch: saves
/// rebased.patch and rebased.json in the run folder, and marks the record at the new head done, carried
/// from the run, under the PR folder's lock.
fn carry(
    state: &Path,
    m: &Move,
    base: &str,
    patch: &str,
    by: &str,
    beside: &[Value],
) -> Result<()> {
    let ran = read_object(&m.run.join("run.json")).unwrap_or_default();
    let head = str_of(&m.item, "head_sha").unwrap_or_default();
    eevee_os::fs::write_atomic(&m.run.join(REBASED_PATCH), patch.as_bytes(), 0o600)?;
    let rebased = json!({"head_sha": head, "reviewed_head": ran.get("head_sha"), "merge_base": base,
                         "at": fsx::iso(&fsx::now()), "by": by, "beside": beside});
    eevee_os::fs::write_atomic(
        &m.run.join(REBASED),
        (fsx::pretty(&rebased) + "\n").as_bytes(),
        0o600,
    )?;
    let path = record_path(state, &m.item);
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder)?;
    let _lock = crate::lock::folder(folder)?;
    let record = json!({"status": "done", "failures": 0, "started_at": fsx::iso(&fsx::now_utc()),
                        "carried_from": fsx::name_of(&m.run)});
    eevee_os::fs::write_atomic(&path, (serde_json::to_string(&record)?).as_bytes(), 0o600)?;
    Ok(())
}

/// Checks each move with git, one fetch for each repo's moves, and carries forward each review whose
/// PR's change is the same at the new head; by, select, sync, or review, says which command found the
/// move.
/// Returns, for each move, Some(true) when it carried the review, Some(false) when the change differs,
/// and None when git could not tell, as when the fetch failed, which says why on the error output: the
/// item then gets a review as before.
pub fn carry_forward(state: &Path, moves: &[Move], by: &str) -> Result<Vec<Option<bool>>> {
    let mut results = vec![None; moves.len()];
    let mut repos: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, m) in moves.iter().enumerate() {
        repos
            .entry(str_of(&m.item, "repo").unwrap_or_default())
            .or_default()
            .push(i);
    }
    for (repo, at) in repos {
        let found = match changes(repo, &at.iter().map(|&i| &moves[i]).collect::<Vec<_>>())? {
            Ok(found) => found,
            Err(why) => {
                eprintln!(
                    "whooper-{by}: could not compare the new heads of {repo}'s PRs with their reviews, so they get new reviews: {}",
                    why.lines().next().unwrap_or_default()
                );
                continue;
            }
        };
        for (&i, change) in at.iter().zip(found) {
            let Some((base, patch)) = change else {
                continue;
            };
            let reviewed = fsx::read_text(&moves[i].run.join("diff.patch")).unwrap_or_default();
            let beside = carries(&moves[i].run, &reviewed, &patch);
            if let Some(beside) = &beside {
                carry(state, &moves[i], &base, &patch, by, beside)?;
            }
            results[i] = Some(beside.is_some());
        }
    }
    Ok(results)
}

/// For whooper-review, holding the PR's lock before it makes a run folder: carries item's PR's newest
/// review forward to item's head when the head only rebased, as select carries one (candidate,
/// carry_forward, by review), also for a head the user asked to review with Rerun or a request.
/// Returns the run whose review now applies at the head, or None when item gets a review.
pub fn carry_asked(state: &Path, item: &Object) -> Result<Option<PathBuf>> {
    if candidate(state, item).is_none() {
        return Ok(None);
    }
    // Under the sync lock, as select carries, so a sync carrying the same review elsewhere waits.
    let _sync = crate::sync::lock(state)?;
    let Some(m) = candidate(state, item) else {
        return Ok(None);
    };
    let moves = [m];
    let carried = carry_forward(state, &moves, BY_REVIEW)?;
    let [m] = moves;
    Ok((carried == [Some(true)]).then_some(m.run))
}

/// rebased.json's by when whooper-review carried the review (carry_asked).
pub const BY_REVIEW: &str = "review";

/// Whether run is one whooper-review carried forward rather than a review it ran: its rebased.json
/// says by review. A review's own run has no rebased.json when it ends, since only a later move adds
/// one.
pub fn carried_by_review(run: &Path) -> bool {
    read_object(&run.join(REBASED)).is_some_and(|r| str_of(&r, "by") == Some(BY_REVIEW))
}

/// The words select and whooper-review say for a head whose rebase kept run's review.
pub fn still_applies(run: &Path) -> String {
    format!(
        "rebased with no change to the PR's own lines; review {} still applies",
        fsx::name_of(run)
    )
}

/// Whether run's review, of the change reviewed, carries to the change patch at a new head: Some with
/// each hunk whose unchanged lines the base changed, {path, line}, its first line at the new head, when
/// the added and removed lines are the same and no finding, left-out candidate the user didn't discard,
/// or added comment sits in such a hunk; None
/// when the review needs a new look.
fn carries(run: &Path, reviewed: &str, patch: &str) -> Option<Vec<Value>> {
    let changed = diff::context_changed_hunks(reviewed, patch)?;
    let (old, new) = (diff::diff_files(reviewed), diff::diff_files(patch));
    let findings = fsx::read_json(&run.join("findings.json"));
    let drafts = fsx::read_json(&run.join("drafts.json"));
    // Left-out candidates count too, since the user can still include and post them.
    for c in crate::status::line_drafts(findings.as_ref(), drafts.as_ref()) {
        let (path, side) = (
            c["path"].as_str().unwrap_or_default(),
            c["side"].as_str().unwrap_or("RIGHT"),
        );
        if let Some((at, hunk)) = diff::hunk_of(&old, path, side, c["line"].as_i64().unwrap_or(0))
            && changed.contains(&(old[at].path.clone(), hunk))
        {
            return None;
        }
    }
    Some(
        changed
            .iter()
            .map(|(path, hunk)| {
                let line = new
                    .iter()
                    .find(|f| &f.path == path)
                    .and_then(|f| f.hunks.get(*hunk))
                    .map_or(0, |h| h[2]);
                json!({"path": path, "line": line})
            })
            .collect(),
    )
}

/// Where each finding and added comment of a carried-forward run sits at the head it carries to, by
/// ID: {path, side, line}, or null for one on a line outside the diff, which only a new look can place.
/// None for a run that does not carry forward.
pub fn lines_at_head(run: &Path, comments: &[Value]) -> Option<Object> {
    let new = diff::diff_files(&fsx::read_text(&run.join(REBASED_PATCH))?);
    read_object(&run.join(REBASED))?;
    let old = diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
    Some(
        comments
            .iter()
            .map(|c| {
                let (path, side) = (
                    c["path"].as_str().unwrap_or_default(),
                    c["side"].as_str().unwrap_or("RIGHT"),
                );
                let at = diff::remap_line(&old, &new, path, side, c["line"].as_i64().unwrap_or(0))
                    .map_or(
                        Value::Null,
                        |line| json!({"path": path, "side": side, "line": line}),
                    );
                (c["id"].as_str().unwrap_or_default().to_string(), at)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runs_merge_base_is_the_one_it_read_at_the_head_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path();
        let ran = json!({"head_sha": "h1", "merge_base": "b1"});
        fs::write(run.join("run.json"), ran.to_string()).unwrap();
        assert_eq!(merge_base_at(run, "h1").as_deref(), Some("b1"));
        assert_eq!(merge_base_at(run, "h2"), None);
        // Carried forward to h2, the review read h2's change from rebased.json's merge base.
        let rebased = json!({"head_sha": "h2", "reviewed_head": "h1", "merge_base": "b2"});
        fs::write(run.join(REBASED), rebased.to_string()).unwrap();
        assert_eq!(merge_base_at(run, "h2").as_deref(), Some("b2"));
        assert_eq!(merge_base_at(run, "h1").as_deref(), Some("b1"));
    }
}
