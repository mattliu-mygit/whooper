//! What the commits since a review change of what the review points at. When a PR's head moves past
//! its newest review with a code change, whooper sync, and the page's check of one PR as a review
//! opens (whooper sync --run), fetch the new head into the repo's clone and save since.json in the run
//! folder: the lines of the reviewed head's files that the author's new commits change, counted at the
//! reviewed head. Only the author's own change counts: when the PR's base moved, as after a rebase or
//! a merge of the base branch, the reviewed change is first replayed onto the new base
//! (follow_up::replayed_from) and the diff runs from that replay, so the base branch's changes are
//! left out, and its line numbers are mapped back to the reviewed head's. Where the base edited the
//! same lines as the reviewed change, the replay keeps the reviewed side (base resolved), so the base's
//! edits of those lines count as the author's in the files resolved names: the page says so.
//!
//! whooper show reads since.json, while it is of the review's head and the PR's newest head, as the
//! review's since_impact: which of the overview's places, its layers, and the draft comments sit on
//! lines the new commits change, so the page can say whether the review still applies.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::repo_clone;
use crate::diff::{self, FileDiff};
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::rebase::git;

/// The file in a run folder that holds what the commits since the review change.
pub const FILE: &str = "since.json";

/// A review whose PR's head moved with a code change: since.json is saved for it at head.
pub struct Target {
    pub run: PathBuf,
    pub repo: String,
    /// The head the review read.
    pub since: String,
    /// The PR's head now.
    pub head: String,
    /// The PR's base branch now.
    pub base_ref: String,
}

/// since.json in run, when it is of the review of `since` at `head`.
pub fn saved_for(run: &Path, since: &str, head: &str) -> Option<Object> {
    read_object(&run.join(FILE)).filter(|saved| {
        str_of(saved, "reviewed_head") == Some(since) && str_of(saved, "head") == Some(head)
    })
}

/// Fetches each target's head and base branch into its repo's clone, one fetch for each repo under
/// the clone's flock, and saves since.json for each target git can diff. A target whose clone is
/// missing or whose fetch fails gets none, which the page shows as no word on what changed.
pub fn refresh(targets: &[Target]) -> Result<()> {
    let mut repos: BTreeMap<&str, Vec<&Target>> = BTreeMap::new();
    for t in targets {
        repos.entry(&t.repo).or_default().push(t);
    }
    for (repo, targets) in repos {
        let clone = repo_clone(repo);
        if !clone.join(".git").is_dir() {
            continue;
        }
        let _held = crate::lock::clone_write(&clone.join(".git"))?;
        let at = |i: usize, end: &str| format!("refs/whooper/since/{i}/{end}");
        let mut fetch: Vec<String> = ["fetch", "--quiet", "--no-write-fetch-head", "origin"]
            .map(String::from)
            .into();
        let mut written = vec![];
        for (i, t) in targets.iter().enumerate() {
            let mut specs = vec![
                (t.head.as_str(), at(i, "head")),
                (&t.base_ref, at(i, "base")),
            ];
            // The review's own fetch brought the reviewed head; a clone made since lacks it.
            if git(
                &clone,
                &["cat-file", "-e", &format!("{}^{{commit}}", t.since)],
            )
            .is_err()
            {
                specs.push((&t.since, at(i, "reviewed")));
            }
            for (from, to) in specs {
                fetch.push(format!("{from}:{to}"));
                written.push(to);
            }
        }
        let fetched = git(
            &clone,
            &fetch.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        match fetched {
            Ok(_) => {
                for (i, t) in targets.iter().enumerate() {
                    let reviewed_base = crate::rebase::merge_base_at(&t.run, &t.since);
                    let changed = changes(
                        &clone,
                        &t.since,
                        reviewed_base.as_deref(),
                        &t.head,
                        &at(i, "base"),
                    );
                    if let Some(saved) = changed {
                        eevee_os::fs::write_atomic(
                            &t.run.join(FILE),
                            (fsx::pretty(&saved) + "\n").as_bytes(),
                            0o600,
                        )?;
                    }
                }
            }
            Err(why) => eprintln!(
                "whooper: couldn't fetch the new heads of {repo}'s PRs to tell what their commits since the review change: {}",
                why.lines().next().unwrap_or_default()
            ),
        }
        crate::rebase::delete_refs(&clone, written);
    }
    Ok(())
}

/// What since.json holds for the review of `since`, which read its change from reviewed_base when
/// known, at `head`, whose base branch is the ref base in clone, or None when git cannot tell: for each file the author's commits change, by its path at the
/// reviewed head, the line ranges they change or remove there and the lines they add code after, with
/// whether the file is new.
fn changes(
    clone: &Path,
    since: &str,
    reviewed_base: Option<&str>,
    head: &str,
    base: &str,
) -> Option<Value> {
    let merge_base = git(clone, &["merge-base", head, base]).ok()?;
    let merge_base = merge_base.trim();
    let (from, found) =
        crate::follow_up::replayed_from(clone, since, reviewed_base, base, merge_base)?;
    let attributes = format!("attr.tree={head}");
    let plain = |from: &str, to: &str| {
        let mut args = vec!["-c", &attributes];
        args.extend(crate::review::PLAIN_DIFF);
        // Only the changed lines, so each hunk is exactly a change.
        args.extend(["--unified=0", "--abbrev=12", from, to]);
        git(clone, &args).ok()
    };
    let author = diff::diff_files(&plain(&from, head)?);
    // What the base brought between the reviewed head and the replay, to count lines back at the reviewed head.
    let base_moves = if from == since {
        vec![]
    } else {
        diff::diff_files(&plain(since, &from)?)
    };
    let mut files = Object::new();
    for f in &author {
        let at_from = f.old.clone().unwrap_or_else(|| f.path.clone());
        let moved = base_moves.iter().find(|b| b.path == at_from);
        let back = |line: i64| moved.map_or(line, |b| to_old_side(b, line));
        let lines: Vec<[i64; 2]> = f
            .hunks
            .iter()
            .filter(|h| h[1] > 0)
            .map(|h| [back(h[0]), back(h[0] + h[1] - 1)])
            .collect();
        let inserts: Vec<i64> = f
            .hunks
            .iter()
            .filter(|h| h[1] == 0)
            .map(|h| back(h[0]))
            .collect();
        let path = moved.and_then(|b| b.old.clone()).unwrap_or(at_from);
        files.insert(
            path,
            json!({"lines": lines, "inserts": inserts, "added": f.old.is_none()}),
        );
    }
    Some(json!({
        "reviewed_head": since, "head": head, "merge_base": merge_base, "base": found.word(),
        "resolved": found.resolved_json(), "at": fsx::iso(&fsx::now()), "files": files,
    }))
}

/// Where line of the new side of file, a diff with no lines around its changes, sits on its old side:
/// moved by the lines each change above it adds or removes. A line the diff adds maps to the line its
/// change starts at.
fn to_old_side(file: &FileDiff, line: i64) -> i64 {
    let mut shift = 0;
    for &[old_start, old_count, new_start, new_count] in &file.hunks {
        if new_count > 0 && (new_start..new_start + new_count).contains(&line) {
            return old_start;
        }
        let above = if new_count > 0 {
            new_start + new_count - 1 < line
        } else {
            new_start < line
        };
        if !above {
            break;
        }
        shift += new_count - old_count;
    }
    line - shift
}

/// Whether the new commits change lines start to end of path on side, by since.json's files: on the
/// reviewed head's side, a changed or removed line among them, or code added between two of them; on
/// the merge base's side, or in a file the commits add, any change to the file.
fn changed(files: &Object, path: &str, side: &str, start: i64, end: i64) -> bool {
    let Some(file) = files.get(path) else {
        return false;
    };
    if side == "LEFT" || file["added"] == true {
        return true;
    }
    let numbers = |key: &str| -> Vec<Value> { file[key].as_array().cloned().unwrap_or_default() };
    numbers("lines").iter().any(|range| {
        let (first, last) = (
            range[0].as_i64().unwrap_or(0),
            range[1].as_i64().unwrap_or(0),
        );
        first <= end && last >= start
    }) || numbers("inserts")
        .iter()
        .filter_map(Value::as_i64)
        .any(|after| start <= after && after < end)
}

/// The IDs of parts, as {ids, changed}: every part's, and those whose lines the commits change.
fn of_parts(parts: impl Iterator<Item = (String, bool)>) -> Value {
    let (mut ids, mut hit) = (vec![], vec![]);
    for (id, changed) in parts {
        if changed {
            hit.push(json!(id));
        }
        ids.push(json!(id));
    }
    json!({"ids": ids, "changed": hit})
}

/// What the new commits change of a review, for whooper show: null unless since.json is of `since`, the
/// review's head, at `head`, the PR's newest. Else which of the overview's places (by their lines, on
/// the merge base's side in a file the PR deletes), its layers (by any of their files), and the
/// review's draft comments (findings, the left-out candidates the user kept, and added comments, each
/// by its line) the commits change, with how the diff left out the base's changes (base, with resolved
/// for a replay that kept the reviewed side of conflicts) and how many files they change.
pub fn impact(
    run: &Path,
    since: Option<&str>,
    head: Option<&str>,
    patch: &[FileDiff],
    overview: &Value,
    drafts: &[Value],
) -> Value {
    let (Some(since), Some(head)) = (since, head) else {
        return Value::Null;
    };
    let Some(saved) = saved_for(run, since, head) else {
        return Value::Null;
    };
    let files = saved
        .get("files")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
    let deleted = |path: &str| patch.iter().any(|f| f.deleted && f.path == path);
    let places = overview["places"].as_array().cloned().unwrap_or_default();
    let places = of_parts(places.iter().map(|p| {
        let path = text(p, "path");
        let side = if deleted(&path) { "LEFT" } else { "RIGHT" };
        let (start, end) = (
            p["start_line"].as_i64().unwrap_or(0),
            p["end_line"].as_i64().unwrap_or(0),
        );
        (text(p, "id"), changed(&files, &path, side, start, end))
    }));
    let layers = overview["layers"].as_array().cloned().unwrap_or_default();
    let layers = of_parts(layers.iter().map(|l| {
        let touched = l["ranges"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| files.contains_key(r["path"].as_str().unwrap_or_default()));
        (text(l, "id"), touched)
    }));
    let drafts = of_parts(drafts.iter().filter(|d| d["line"].is_i64()).map(|d| {
        let line = d["line"].as_i64().unwrap_or(0);
        let side = d["side"].as_str().unwrap_or("RIGHT");
        (
            text(d, "id"),
            changed(&files, &text(d, "path"), side, line, line),
        )
    }));
    json!({
        "reviewed_head": since, "head": head, "base": saved.get("base"),
        "resolved": saved.get("resolved").filter(|r| r.is_object()), "at": saved.get("at"),
        "files": files.len(), "places": places, "layers": layers, "drafts": drafts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(hunks: &[[i64; 4]]) -> FileDiff {
        FileDiff {
            path: "a.txt".into(),
            old: Some("a.txt".into()),
            spans: vec![],
            added: Default::default(),
            removed: Default::default(),
            hunks: hunks.to_vec(),
            deleted: false,
        }
    }

    #[test]
    fn a_line_maps_back_past_the_lines_each_change_above_it_adds_or_removes() {
        // 2 lines added after line 5, and lines 10-11 removed (after new line 11).
        let f = file(&[[5, 0, 6, 2], [10, 2, 11, 0]]);
        assert_eq!(to_old_side(&f, 3), 3);
        assert_eq!(to_old_side(&f, 6), 5);
        assert_eq!(to_old_side(&f, 8), 6);
        assert_eq!(to_old_side(&f, 11), 9);
        assert_eq!(to_old_side(&f, 12), 12);
    }

    #[test]
    fn a_range_changes_when_a_change_overlaps_it_or_code_lands_inside_it() {
        let files = json!({"a.txt": {"lines": [[10, 12]], "inserts": [20], "added": false},
                           "new.txt": {"lines": [], "inserts": [0], "added": true}});
        let files = files.as_object().unwrap();
        assert!(changed(files, "a.txt", "RIGHT", 12, 15));
        assert!(!changed(files, "a.txt", "RIGHT", 13, 15));
        assert!(changed(files, "a.txt", "RIGHT", 19, 21));
        // Code added right after a one-line range leaves that line as it was.
        assert!(!changed(files, "a.txt", "RIGHT", 20, 20));
        assert!(changed(files, "a.txt", "LEFT", 1, 1));
        assert!(changed(files, "new.txt", "RIGHT", 1, 1));
        assert!(!changed(files, "b.txt", "LEFT", 1, 1));
    }
}
