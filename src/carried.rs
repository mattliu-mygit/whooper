//! Findings and drafts carried into a later review. When whooper-review reviews a PR again, as a
//! rerun, a recheck after new commits, or a follow-up, the PR's newest earlier review that the user
//! did not submit comes along: every finding it drafted, the comments the user added or edited there,
//! and the left-out candidates they included or edited, so a review that reads only what changed since
//! (src/rereview.rs) does not lose them, and the user doesn't write theirs again. Drafts the user
//! submitted are on GitHub, where follow-ups check them, so the search stops at a submitted review.
//!
//! Before the run starts, prepare finds that review, lists its drafts for the prompt
//! (prompts/review-carried.md), and, while the review holds the clone, reads with git how each file
//! moved since. The agent judges each in findings.json's `carried`, one entry per draft: still_applies
//! or check_nearby with the draft's line in the new diff, fixed with why, or doesnt_hold with the
//! evidence that it was wrong. Whooper copies each draft's text and the user's include or leave-out
//! from the earlier review itself, as the user has them when the run ends, so the agent can't change a
//! word. A draft whose entry is missing or does not hold (entries) moves by line instead (Moves): to
//! the same line when git says the line is unchanged, marked unchecked, or else onto no line, left
//! out, marked "line gone — check placement". finish saves the result as carried.json, whose comments
//! submit::first_drafts adds to the new review's drafts as comments of the user's, each with `carried`
//! saying where it came from.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::diff::{self, FileDiff};
use crate::fsx::{self, Object, read_object, str_of};
use crate::status::parse_run_id;

/// The drafts a review carried in, in its run folder.
pub const FILE: &str = "carried.json";
/// The refs, under refs/whooper/<run-id>/, a review fetches the earlier review's head and merge base
/// into when the clone lacks them; the review's cleanup deletes them.
pub const REFS: [&str; 2] = ["carried-head", "carried-base"];

/// The note on a draft Whooper moved by line, which the agent said nothing of (unchecked).
const BY_LINE: &str = "Whooper carried this by line; the review didn't check it";

/// The drafts of run, the earlier review, that a later review carries in, as prepare and finish read
/// them, with the user's choices (submit::read_drafts): every finding of the review, the left-out
/// candidates the user included or edited, and the comments the user added and those carried in
/// there, but one Whooper left out that the user never included or left out, as one the review called
/// fixed. Each is {id, path, side, line, text, included, origin, kind, title, written_at}: line is null
/// for a candidate on no line or a draft carried onto none; origin is the added comment's, user, ask,
/// or place, or finding for a finding or candidate of the review, whose kind, if any, labels it when it
/// posts; written_at is the head the draft was first written at, run's own head but for a comment run
/// carried in, which keeps the head its carried says. Empty for a run whose findings.json does not fit
/// the schema.
pub fn earlier_drafts(run: &Path) -> Vec<Value> {
    let (Ok(result), Ok(drafts)) = (
        crate::submit::read_valid_findings(run, "review"),
        crate::submit::read_drafts(run),
    ) else {
        return vec![];
    };
    let head = read_object(&run.join("run.json"))
        .and_then(|r| str_of(&r, "head_sha").map(String::from))
        .map_or(Value::Null, Value::from);
    let draft = |f: &Value, text: &str, included: bool, origin: &str, kind: &Value| {
        // A comment carried in before carried.json saved written_at gets run's head, the head the
        // previous review judged it at, as every carried draft did then: the head it was first written
        // at is lost. finish saves that head as its written_at, so later reviews keep it. A carried
        // comment the user rewrote in run was written at run's head.
        let rewritten = f.get("carried").is_some() && f["text"].as_str() != Some(text);
        let written = match &f["carried"]["written_at"] {
            written @ Value::String(_) if !rewritten => written.clone(),
            _ => head.clone(),
        };
        let mut d = json!({"id": f["id"], "path": f["path"], "side": f["side"].as_str().unwrap_or("RIGHT"),
            "line": f["line"], "text": text, "included": included, "origin": origin, "written_at": written});
        if !kind.is_null() {
            d["kind"] = kind.clone();
        }
        if !f["title"].is_null() {
            d["title"] = f["title"].clone();
        }
        d
    };
    let mut found = vec![];
    for f in result["findings"].as_array().into_iter().flatten() {
        let choice = &drafts["findings"][f["id"].as_str().unwrap_or_default()];
        let text = choice["text"]
            .as_str()
            .or(f["draft"].as_str())
            .unwrap_or_default();
        found.push(draft(
            f,
            text,
            choice["included"] == true,
            "finding",
            &f["kind"],
        ));
    }
    for d in crate::submit::dropped_comments(&result).0 {
        let choice = &drafts["findings"][d["id"].as_str().unwrap_or_default()];
        let included = choice["included"] == true;
        let edited = choice["text"].as_str();
        if crate::submit::discarded(&drafts, &d) || (edited.is_none() && !included) {
            continue;
        }
        let text = edited.or(d["body"].as_str()).unwrap_or_default();
        found.push(draft(&d, text, included, "finding", &Value::Null));
    }
    for c in drafts["comments"].as_array().into_iter().flatten() {
        let choice = &drafts["findings"][c["id"].as_str().unwrap_or_default()];
        if c.get("carried").is_some() && choice.is_null() {
            continue;
        }
        let text = choice["text"]
            .as_str()
            .or(c["text"].as_str())
            .unwrap_or_default();
        let origin = c["origin"].as_str().unwrap_or("user");
        found.push(draft(
            c,
            text,
            choice["included"] == true,
            origin,
            &c["kind"],
        ));
    }
    found
}

/// The PR's newest review other than own that reviewed it, with its drafts (earlier_drafts), None when
/// it has none.
fn source(state: &Path, repo: &str, pr: i64, own: &str) -> Option<(PathBuf, Vec<Value>)> {
    let run = earlier_run(state, repo, pr, own, false)?;
    let drafts = earlier_drafts(&run);
    (!drafts.is_empty()).then_some((run, drafts))
}

/// The PR's newest review other than own that reviewed it, or with before, the newest that started
/// before own: the run folders of repo's PR pr, newest first, past those the user removed and those
/// without a findings.json of a review, as a failed run or one whose agent declined the PR. That review
/// carried in the user's choices of the one before it, so the search stops there. None once a review
/// the user submitted, or is submitting, comes first: its drafts are on GitHub, and older ones are from
/// before it.
fn earlier_run(state: &Path, repo: &str, pr: i64, own: &str, before: bool) -> Option<PathBuf> {
    for run in fsx::entries(&state.join("runs")).into_iter().rev() {
        let name = fsx::name_of(&run);
        // A run of the PR names its start, so a later one sorts after own.
        let later = if before { *name >= *own } else { name == own };
        if later || !parse_run_id(&name).is_some_and(|(_, n)| n == pr) {
            continue;
        }
        if !read_object(&run.join("run.json")).is_some_and(|r| str_of(&r, "repo") == Some(repo)) {
            continue;
        }
        if run.join("submit.json").exists() {
            return None;
        }
        let reviewed = crate::submit::read_valid_findings(&run, "review")
            .is_ok_and(|r| r["status"] == "reviewed");
        if crate::decide::hold_of_run(state, &run) == crate::decide::Hold::Removed || !reviewed {
            continue;
        }
        return Some(run);
    }
    None
}

/// The review of run's PR before run (earlier_run), by its run.json, whose drafts
/// submit::starting_choices copies a retraction's choice from. It reads them when run's drafts are
/// first read, which may be after a later review started, so it looks only before run, never at a
/// later review whose drafts would read run's again.
pub fn earlier_of(run: &Path) -> Option<PathBuf> {
    let ran = read_object(&run.join("run.json"))?;
    let state = run.parent()?.parent()?;
    let (repo, pr) = (str_of(&ran, "repo")?, ran.get("pr")?.as_i64()?);
    earlier_run(state, repo, pr, &fsx::name_of(run), true)
}

/// How the lines of some files moved from one commit to another, from git diff -U0.
enum Moves {
    /// The same commit: no line moved.
    Same,
    /// The files asked about, and for each that changed, its hunks, [old start, old count, new start,
    /// new count], or None for one git shows no hunks of, such as a binary file.
    Changed {
        asked: HashSet<String>,
        hunks: BTreeMap<String, Option<Vec<[i64; 4]>>>,
    },
    /// git could not tell, as for a commit it could not read.
    Unknown,
}

impl Moves {
    /// The lines of paths from `from` to `to` in clone.
    fn read(clone: &Path, from: &str, to: &str, paths: HashSet<String>) -> Moves {
        if from == to {
            return Moves::Same;
        }
        let git = |args: &[&str]| crate::follow_up::git(clone, args);
        let mut names = vec![
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            from,
            to,
            "--",
        ];
        names.extend(paths.iter().map(String::as_str));
        let Some(changed) = git(&names) else {
            return Moves::Unknown;
        };
        let mut hunks = BTreeMap::new();
        for path in changed.split('\0').filter(|p| !p.is_empty()) {
            let args = [
                "--literal-pathspecs",
                "diff",
                "-U0",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-renames",
                from,
                to,
                "--",
                path,
            ];
            let Some(patch) = git(&args) else {
                return Moves::Unknown;
            };
            let found: Vec<[i64; 4]> = diff::diff_files(&patch)
                .into_iter()
                .flat_map(|f| f.hunks)
                .collect();
            hunks.insert(path.to_string(), (!found.is_empty()).then_some(found));
        }
        Moves::Changed {
            asked: paths,
            hunks,
        }
    }

    /// Where line of path sits at the later commit, or None when the line changed, the file went, or
    /// git could not tell. A line no hunk touches shifts by the lines the hunks above it add or remove.
    fn line(&self, path: &str, line: i64) -> Option<i64> {
        let (asked, hunks) = match self {
            Moves::Same => return Some(line),
            Moves::Unknown => return None,
            Moves::Changed { asked, hunks } => (asked, hunks),
        };
        if !asked.contains(path) {
            return None;
        }
        let Some(hunks) = hunks.get(path) else {
            return Some(line);
        };
        let mut shift = 0;
        for &[old_start, old_count, _, new_count] in hunks.as_ref()? {
            // A hunk that removes nothing adds its lines after old_start.
            let below = if old_count == 0 {
                old_start < line
            } else {
                old_start + old_count <= line
            };
            if below {
                shift += new_count - old_count;
            } else if old_count > 0 && old_start <= line {
                return None;
            } else {
                break;
            }
        }
        Some(line + shift)
    }
}

/// What a review carries in, found before its run: the earlier review, its head and merge base, its
/// drafts as the prompt lists them, and how the lines of their files moved since.
pub struct Carry {
    pub source: PathBuf,
    pub old_head: String,
    pub old_base: String,
    /// The drafts as the prompt lists them, which the agent's entries may name.
    pub drafts: Vec<Value>,
    head: Moves,
    base: Moves,
}

/// Makes sure clone has commit sha, fetching it into refs/whooper/<run-id>/<name> when it lacks it, as
/// a follow-up fetches the head it diffs from; whether it has it.
fn fetched(clone: &Path, run_id: &str, sha: &str, name: &str) -> bool {
    let git = |args: &[&str]| crate::follow_up::git(clone, args);
    let commit = format!("{sha}^{{commit}}");
    if git(&["cat-file", "-e", &commit]).is_some() {
        return true;
    }
    let refspec = format!("{sha}:refs/whooper/{run_id}/{name}");
    let fetch = [
        "fetch",
        "--quiet",
        "--no-write-fetch-head",
        "origin",
        &refspec,
    ];
    git(&fetch).is_some() && git(&["cat-file", "-e", &commit]).is_some()
}

/// For whooper-review, while it holds the clone after its checkouts: what the review in run of item,
/// at head with merge base merge_base, carries in, or None when the PR's newest earlier review the
/// user did not submit holds no drafts (source). It reads with git how the lines of every file
/// the earlier review's diff names moved since, the head's for a line on the head's side and the merge
/// base's for a deleted line, so finish can move a draft the user changes or adds while the run works.
pub fn prepare(
    state: &Path,
    clone: &Path,
    run: &Path,
    item: &Object,
    head: &str,
    merge_base: &str,
) -> Option<Carry> {
    let (repo, pr) = (str_of(item, "repo")?, item.get("pr")?.as_i64()?);
    let run_id = fsx::name_of(run);
    let (source, drafts) = source(state, repo, pr, &run_id)?;
    let ran = read_object(&source.join("run.json"))?;
    let (old_head, old_base) = (
        str_of(&ran, "head_sha")?.to_string(),
        str_of(&ran, "merge_base")?.to_string(),
    );
    let old = diff::diff_files(&fsx::read_text(&source.join("diff.patch")).unwrap_or_default());
    let mut right: HashSet<String> = old.iter().map(|f| f.path.clone()).collect();
    let mut left: HashSet<String> = old.iter().filter_map(|f| f.old.clone()).collect();
    for d in &drafts {
        let path = d["path"].as_str().unwrap_or_default().to_string();
        if d["side"] == "LEFT" {
            left.insert(path);
        } else {
            right.insert(path);
        }
    }
    let moves = |from: &str, to: &str, name: &str, paths| {
        if from != to && !fetched(clone, &run_id, from, name) {
            return Moves::Unknown;
        }
        Moves::read(clone, from, to, paths)
    };
    Some(Carry {
        head: moves(&old_head, head, REFS[0], right),
        base: moves(&old_base, merge_base, REFS[1], left),
        source,
        old_head,
        old_base,
        drafts,
    })
}

/// One entry of findings.json's carried that Whooper could not use, as the page lists it with the
/// left-out candidates it skipped: what Whooper did, the kind of item, where the run wrote it, the
/// draft it names, and why.
fn problem(at: String, from: Option<&str>, reason: String) -> Value {
    json!({"action": "couldn't use the review's placement of", "item": "carried draft", "at": at, "title": from, "reason": reason})
}

/// The entries of findings.json's carried (result) that Whooper keeps, by the draft they name, and a
/// problem for each other: one that does not fit the schema's item for the list, names no draft of
/// listed, which the prompt listed, or one an earlier entry names, says still_applies or check_nearby
/// on no line inside a hunk of files, the new diff, or says fixed or doesnt_hold without why.
fn entries(
    result: &Value,
    listed: &HashSet<&str>,
    files: &[FileDiff],
) -> (BTreeMap<String, Value>, Vec<Value>) {
    let (mut kept, mut problems) = (BTreeMap::new(), vec![]);
    let list = match result.get("carried") {
        None => return (kept, problems),
        Some(Value::Array(list)) => list,
        Some(_) => {
            problems.push(problem(
                "carried".into(),
                None,
                "carried is not a list".into(),
            ));
            return (kept, problems);
        }
    };
    let item = match crate::status::findings_schema() {
        Ok(schema) => schema["properties"]["carried"]["items"].clone(),
        Err(e) => {
            let reason = format!("schemas/findings.json cannot be read: {}", e.message);
            problems.push(problem("carried".into(), None, reason));
            return (kept, problems);
        }
    };
    for (i, e) in list.iter().enumerate() {
        let at = format!("carried[{i}]");
        let from = e["from"].as_str().unwrap_or_default();
        let checked = crate::schema::check(e, &item, &at).and_then(|()| {
            if !listed.contains(from) {
                return Err(format!(
                    "it names {from}, which is no draft the prompt listed"
                ));
            }
            if kept.contains_key(from) {
                return Err(format!("it names {from} a second time"));
            }
            let (path, side) = (
                e["path"].as_str().unwrap_or_default(),
                e["side"].as_str().unwrap_or_default(),
            );
            match (e["status"].as_str(), e["line"].as_i64()) {
                (Some(gone @ ("fixed" | "doesnt_hold")), _) => {
                    match e["reason"].as_str().is_none_or(|r| r.trim().is_empty()) {
                        true => Err(format!("it says {gone} without a reason")),
                        false => Ok(()),
                    }
                }
                (_, Some(line)) if diff::in_diff(files, path, side, line) => Ok(()),
                (_, Some(line)) => Err(format!(
                    "its line {path}:{line} ({side}) is not inside a hunk of the diff"
                )),
                (_, None) => Err("it gives no line".into()),
            }
        });
        match checked {
            Ok(()) => {
                kept.insert(from.to_string(), e.clone());
            }
            Err(reason) => problems.push(problem(at, (!from.is_empty()).then_some(from), reason)),
        }
    }
    (kept, problems)
}

/// Where an entry of findings.json's carried puts its draft, as (path, side, line), or None for one on
/// no line.
fn said_at(e: &Value) -> Option<(&str, &str, i64)> {
    let (path, side) = (e["path"].as_str()?, e["side"].as_str()?);
    Some((path, side, e["line"].as_i64()?))
}

/// For whooper-review, once the run's findings.json (result) fits the schema: saves FILE in run, each
/// draft the user has changed in carry's earlier review as it is now, as a comment of the new review's
/// drafts, carried-1, carried-2, ..., with the user's text and origin, at the line the agent's entry
/// gives (entries) or else the one Moves finds, with `included` the user's choice, or null for one
/// Whooper starts left out: one the agent says is fixed or doesn't hold, or whose line is gone.
/// `carried` says where it came from, the earlier run and draft ID, its status, still_applies,
/// check_nearby, fixed, or doesnt_hold as the review said, or unchecked or line_gone when it said
/// nothing, how it was placed, by the review or by line, the note or reason the page shows, and
/// written_at, the head the draft was first written at (earlier_drafts), which the next review's prompt
/// names so its agent can tell a draft a later commit fixed from one that was wrong when written.
/// Returns how many it carried.
pub fn finish(carry: &Carry, run: &Path, result: &Value) -> std::io::Result<usize> {
    let drafts = earlier_drafts(&carry.source);
    let listed: HashSet<&str> = carry
        .drafts
        .iter()
        .filter_map(|d| d["id"].as_str())
        .collect();
    let files = diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
    let (entries, problems) = entries(result, &listed, &files);
    let from_run = fsx::name_of(&carry.source);
    let short = &carry.old_head[..carry.old_head.len().min(12)];
    let mut comments = vec![];
    for (n, d) in drafts.iter().enumerate() {
        let id = d["id"].as_str().unwrap_or_default();
        let (path, side) = (
            d["path"].as_str().unwrap_or_default(),
            d["side"].as_str().unwrap_or("RIGHT"),
        );
        // Where the draft goes, as (path, side, line) on a line of the new diff: as an entry says, or
        // by line, when git says its line did not change.
        let in_new = |(p, s, l): &(&str, &str, i64)| diff::in_diff(&files, p, s, *l);
        let as_said = |e| said_at(e).filter(in_new);
        let moves = if side == "LEFT" {
            &carry.base
        } else {
            &carry.head
        };
        let by_line = d["line"]
            .as_i64()
            .and_then(|line| moves.line(path, line))
            .map(|l| (path, side, l))
            .filter(in_new);
        let (at, status, placed, note, reason) = match entries.get(id) {
            Some(e) => match e["status"].as_str() {
                Some("fixed") => {
                    let why = e["reason"].as_str().map(String::from);
                    (as_said(e).or(by_line), "fixed", "review", None, why)
                }
                Some("doesnt_hold") => {
                    let why = e["reason"].as_str().unwrap_or_default();
                    let why = match why.starts_with("Doesn't hold") {
                        true => why.to_string(),
                        false => format!("Doesn't hold: {why}"),
                    };
                    (
                        as_said(e).or(by_line),
                        "doesnt_hold",
                        "review",
                        None,
                        Some(why),
                    )
                }
                Some("check_nearby") => {
                    let note = e["note"].as_str().unwrap_or("the code around it changed");
                    let note = if note.starts_with("Check this still applies") {
                        note.to_string()
                    } else {
                        format!("Check this still applies: {note}")
                    };
                    (as_said(e), "check_nearby", "review", Some(note), None)
                }
                _ => (as_said(e), "still_applies", "review", None, None),
            },
            None if by_line.is_some() => (
                by_line,
                "unchecked",
                "line",
                Some(BY_LINE.to_string()),
                None,
            ),
            None => {
                let was = match d["line"].as_i64() {
                    Some(line) => format!("it was on {path}:{line} at {short}"),
                    None => format!("it was on {path}, on no line, at {short}"),
                };
                let why = format!("line gone — check placement: {was}");
                (None, "line_gone", "line", None, Some(why))
            }
        };
        let mut how = json!({"run_id": from_run, "id": id, "status": status, "how": placed});
        if let Some(written) = d["written_at"].as_str() {
            how["written_at"] = json!(written);
        }
        if let Some(note) = note {
            how["note"] = json!(note);
        }
        // A draft Whooper starts left out says why, and the drafts don't name it.
        let included = match reason {
            Some(why) => {
                how["reason"] = json!(why);
                Value::Null
            }
            None => d["included"].clone(),
        };
        let (at_path, at_side, line) = match at {
            Some((p, s, l)) => (p, s, json!(l)),
            None => (path, side, Value::Null),
        };
        let mut c = json!({"id": format!("carried-{}", n + 1), "path": at_path, "side": at_side, "line": line,
            "text": d["text"], "origin": d["origin"]});
        for key in ["kind", "title"] {
            if let Some(v) = d.get(key) {
                c[key] = v.clone();
            }
        }
        c["included"] = included;
        c["carried"] = how;
        comments.push(c);
    }
    if comments.is_empty() && problems.is_empty() {
        return Ok(0);
    }
    let saved = json!({"run_id": from_run, "head_sha": carry.old_head, "comments": comments, "problems": problems});
    eevee_os::fs::write_atomic(
        &run.join(FILE),
        (fsx::pretty(&saved) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(comments.len())
}

/// The comments run carried in (finish), or none.
pub fn comments(run: &Path) -> Vec<Value> {
    read_object(&run.join(FILE))
        .and_then(|c| c.get("comments").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

/// How many drafts carried in from earlier reviews still apply in run, as whooper status counts them
/// beside its new findings: each comment of the run's drafts as whooper draft prints them
/// (submit::read_drafts) that carried.json carried in and that they include. One Whooper started left
/// out, as fixed, doesn't hold, or line gone, counts once the user includes it, and one the user left
/// out or removed doesn't. 0 for a run that carried none or whose drafts can't be read.
pub fn still_apply(run: &Path) -> usize {
    if !run.join(FILE).exists() {
        return 0;
    }
    let Ok(drafts) = crate::submit::read_drafts(run) else {
        return 0;
    };
    drafts["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["carried"].is_object())
        .filter(|c| drafts["findings"][c["id"].as_str().unwrap_or_default()]["included"] == true)
        .count()
}

/// The entries of findings.json's carried that finish could not use, as whooper show lists them.
pub fn problems(run: &Path) -> Vec<Value> {
    read_object(&run.join(FILE))
        .and_then(|c| c.get("problems").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(hunks: Vec<[i64; 4]>) -> Moves {
        Moves::Changed {
            asked: HashSet::from(["a.go".to_string(), "b.go".to_string()]),
            hunks: BTreeMap::from([("a.go".to_string(), Some(hunks))]),
        }
    }

    #[test]
    fn a_line_no_hunk_touches_shifts_by_the_lines_added_and_removed_above_it() {
        // Lines 5 and 6 removed, 3 lines added after line 10, and line 20 rewritten as two lines.
        let moves = changed(vec![[5, 2, 4, 0], [10, 0, 9, 3], [20, 1, 21, 2]]);
        assert_eq!(moves.line("a.go", 4), Some(4));
        assert_eq!(moves.line("a.go", 5), None);
        assert_eq!(moves.line("a.go", 6), None);
        assert_eq!(moves.line("a.go", 7), Some(5));
        assert_eq!(moves.line("a.go", 10), Some(8));
        assert_eq!(moves.line("a.go", 11), Some(12));
        assert_eq!(moves.line("a.go", 20), None);
        assert_eq!(moves.line("a.go", 21), Some(23));
        // A file asked about that did not change keeps its lines; one not asked about can't be told.
        assert_eq!(moves.line("b.go", 7), Some(7));
        assert_eq!(moves.line("c.go", 7), None);
        assert_eq!(Moves::Same.line("c.go", 7), Some(7));
        assert_eq!(Moves::Unknown.line("a.go", 1), None);
    }

    #[test]
    fn a_file_git_shows_no_hunks_of_keeps_no_line() {
        let moves = Moves::Changed {
            asked: HashSet::from(["logo.png".to_string()]),
            hunks: BTreeMap::from([("logo.png".to_string(), None)]),
        };
        assert_eq!(moves.line("logo.png", 1), None);
    }
}
