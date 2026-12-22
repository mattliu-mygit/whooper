//! A review's diff.patch as Whooper's page reads it, the overview a review run writes about it, and
//! the commit history in the repo's clone.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::config::repo_clone;
use crate::fsx::local_time;
use eevee_sandbox::spawn::Spawn;

/// One file a patch git diff wrote changes.
pub struct FileDiff {
    /// The file's path in the head, or for a deleted file at the merge base.
    pub path: String,
    /// Its path at the merge base; None for an added file.
    pub old: Option<String>,
    /// The first and last line of each hunk, counted in the head, or for a deleted file at the base.
    pub spans: Vec<(i64, i64)>,
    /// The numbers of the lines the patch adds, counted in the head.
    pub added: BTreeSet<i64>,
    /// The numbers of the lines the patch removes, counted at the merge base.
    pub removed: BTreeSet<i64>,
    /// Each hunk's first line and line count at the merge base and in the head.
    pub hunks: Vec<[i64; 4]>,
    /// Whether the patch deletes the file, whose lines then count at the merge base.
    pub deleted: bool,
}

/// A path as a patch names it, without prefix and without the quotes and C escapes git gives a path
/// with unusual characters, as in "a/caf\303\251.md"; None for /dev/null.
fn diff_path(text: &str, prefix: &str) -> Option<String> {
    let text = if text.starts_with('"') && text.len() >= 2 {
        unescape(&text[1..text.len() - 1])
    } else {
        text.to_string()
    };
    if text == "/dev/null" {
        None
    } else {
        Some(text.strip_prefix(prefix).unwrap_or(&text).to_string())
    }
}

fn unescape(text: &str) -> String {
    let (mut bytes, mut chars) = (Vec::new(), text.bytes().peekable());
    while let Some(b) = chars.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match chars.next() {
            Some(d @ b'0'..=b'7') => {
                let mut n = (d - b'0') as u32;
                for _ in 0..2 {
                    if let Some(&c @ b'0'..=b'7') = chars.peek() {
                        n = n * 8 + (c - b'0') as u32;
                        chars.next();
                    }
                }
                bytes.push(n as u8);
            }
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(b'a') => bytes.push(7),
            Some(b'b') => bytes.push(8),
            Some(b'f') => bytes.push(12),
            Some(b'v') => bytes.push(11),
            Some(b'r') => bytes.push(b'\r'),
            Some(other) => bytes.push(other),
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Each file's part of patch, from its "diff --git" line to the next file's.
fn file_parts(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = Vec::new();
    if patch.starts_with("diff --git ") {
        starts.push(0);
    }
    starts.extend(patch.match_indices("\ndiff --git ").map(|(i, _)| i + 1));
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| &patch[start..starts.get(n + 1).copied().unwrap_or(patch.len())])
        .collect()
}

/// The parts of patch for the files whose path in the head or at the merge base is in paths.
pub fn files_named(patch: &str, paths: &HashSet<String>) -> String {
    file_parts(patch)
        .into_iter()
        .filter(|part| {
            diff_files(part).iter().any(|f| {
                paths.contains(&f.path) || f.old.as_ref().is_some_and(|old| paths.contains(old))
            })
        })
        .collect()
}

/// The files patch changes, as Whooper's page reads them. A file whose diff shows no lines, such as
/// a binary file, a pure rename, or a mode change, has none. The ---, +++, rename, and copy lines name
/// a file's paths; the first line names them only for a file without those, since a path with a space
/// and " b/" in it reads two ways there. Only a newline ends a line.
pub fn diff_files(patch: &str) -> Vec<FileDiff> {
    static HUNK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").unwrap());
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^diff --git ("a/(?:[^"\\]|\\.)*"|a/.+?) ("b/(?:[^"\\]|\\.)*"|b/.+?)$"#)
            .unwrap()
    });
    let (hunk, header) = (&*HUNK, &*HEADER);
    let mut files = Vec::new();
    for part in file_parts(patch) {
        let mut lines = part.split('\n');
        let first = lines.next().unwrap_or_default();
        let (mut old, mut new) = match header.captures(first) {
            Some(m) => (diff_path(&m[1], "a/"), diff_path(&m[2], "b/")),
            None => (None, None),
        };
        let (mut created, mut deleted) = (false, false);
        let (mut hunks, mut added, mut removed) =
            (Vec::<[i64; 4]>::new(), BTreeSet::new(), BTreeSet::new());
        let (mut old_line, mut new_line) = (0, 0);
        for line in lines {
            if let Some(m) = hunk.captures(line) {
                let get = |i: usize| m.get(i).map_or(1, |g| g.as_str().parse().unwrap_or(1));
                hunks.push([get(1), get(2), get(3), get(4)]);
                old_line = hunks.last().unwrap()[0];
                new_line = hunks.last().unwrap()[2];
            } else if !hunks.is_empty() {
                if line.starts_with('+') {
                    added.insert(new_line);
                    new_line += 1;
                } else if line.starts_with('-') {
                    removed.insert(old_line);
                    old_line += 1;
                } else if !line.starts_with('\\') {
                    old_line += 1;
                    new_line += 1;
                }
            } else if let Some(rest) = line.strip_prefix("--- ") {
                old = diff_path(rest.split('\t').next().unwrap_or_default(), "a/");
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                new = diff_path(rest.split('\t').next().unwrap_or_default(), "b/");
            } else if line.starts_with("rename from ") || line.starts_with("copy from ") {
                old = diff_path(line.split_once(" from ").unwrap().1, "");
            } else if line.starts_with("rename to ") || line.starts_with("copy to ") {
                new = diff_path(line.split_once(" to ").unwrap().1, "");
            } else if line.starts_with("new file mode") {
                created = true;
            } else if line.starts_with("deleted file mode") {
                deleted = true;
            }
        }
        let spans = hunks
            .iter()
            .filter_map(|&[os, oc, ns, nc]| {
                let (start, count) = if deleted { (os, oc) } else { (ns, nc) };
                (count > 0).then_some((start, start + count - 1))
            })
            .collect();
        files.push(FileDiff {
            path: (if deleted { old.clone() } else { new }).unwrap_or_default(),
            old: if created { None } else { old },
            spans,
            added,
            removed,
            hunks,
            deleted,
        });
    }
    files
}

/// How big patch is, as the review page's header counts it: the lines it adds, the lines it removes,
/// and the files it changes, a binary file, a pure rename, or a mode change among them.
pub fn patch_size(patch: &str) -> (usize, usize, usize) {
    let files = diff_files(patch);
    (
        files.iter().map(|f| f.added.len()).sum(),
        files.iter().map(|f| f.removed.len()).sum(),
        files.len(),
    )
}

/// Whether line, on side RIGHT (the head) or LEFT (the merge base) of path, is inside a hunk of patch,
/// where GitHub takes an inline comment.
pub fn in_diff(files: &[FileDiff], path: &str, side: &str, line: i64) -> bool {
    files.iter().any(|f| {
        let named = if side == "LEFT" {
            f.old.as_deref() == Some(path)
        } else {
            f.path == path
        };
        named
            && f.hunks.iter().any(|&[os, oc, ns, nc]| {
                let (start, count) = if side == "LEFT" { (os, oc) } else { (ns, nc) };
                count > 0 && start <= line && line < start + count
            })
    })
}

/// Whether finding f of findings.json, or a comment the user added, sits on a line of the diff, from
/// its path, side (RIGHT when it has none), and line: whether GitHub takes it as an inline comment.
pub fn finding_in_diff(files: &[FileDiff], f: &Value) -> bool {
    in_diff(
        files,
        f["path"].as_str().unwrap_or_default(),
        f["side"].as_str().unwrap_or("RIGHT"),
        f["line"].as_i64().unwrap_or(0),
    )
}

/// Whether new, a PR's change at another head, is old's own change but for the unchanged lines around
/// its changes, as when a rebase brings the base's edits beside the PR's lines: the same files, each
/// with the same hunks of the same length (a hunk's @@ line and a file's index line, which a rebase
/// moves, aside), the same added and removed lines, and its unchanged lines where both have one. The (path, hunk index) of each hunk whose unchanged lines
/// differ, empty when nothing does, or None when the change itself differs, so remap_line still finds
/// each line of old in new.
pub fn context_changed_hunks(old: &str, new: &str) -> Option<Vec<(String, usize)>> {
    /// A file part's lines before its first hunk, but its index line, and each hunk's lines after its
    /// @@ line.
    fn split(part: &str) -> (Vec<&str>, Vec<Vec<&str>>) {
        let (mut header, mut hunks): (Vec<&str>, Vec<Vec<&str>>) = (vec![], vec![]);
        let has_hunks = part.split('\n').any(|l| l.starts_with("@@ "));
        for line in part.split('\n') {
            if line.starts_with("@@ ") {
                hunks.push(vec![]);
            } else if let Some(hunk) = hunks.last_mut() {
                hunk.push(line);
            } else if !(has_hunks && line.starts_with("index ")) {
                header.push(line);
            }
        }
        (header, hunks)
    }
    let (old_parts, new_parts) = (file_parts(old), file_parts(new));
    if old_parts.len() != new_parts.len() {
        return None;
    }
    let mut changed = vec![];
    for (a, b) in old_parts.iter().zip(&new_parts) {
        let ((head_a, hunks_a), (head_b, hunks_b)) = (split(a), split(b));
        if head_a != head_b || hunks_a.len() != hunks_b.len() {
            return None;
        }
        let path = diff_files(a)
            .first()
            .map(|f| f.path.clone())
            .unwrap_or_default();
        for (n, (x, y)) in hunks_a.iter().zip(&hunks_b).enumerate() {
            if x.len() != y.len() {
                return None;
            }
            let mut beside = false;
            for (l, m) in x.iter().zip(y) {
                match (l.starts_with(' '), m.starts_with(' ')) {
                    _ if l == m => {}
                    (true, true) => beside = true,
                    _ => return None,
                }
            }
            if beside {
                changed.push((path.clone(), n));
            }
        }
    }
    Some(changed)
}

/// Where line, on side RIGHT (the head) or LEFT (the merge base) of path, sits in files, a change's
/// files: the index of its file and of the hunk it is in; None for a line outside every hunk.
pub fn hunk_of(files: &[FileDiff], path: &str, side: &str, line: i64) -> Option<(usize, usize)> {
    let left = side == "LEFT";
    let at = files.iter().position(|f| {
        if left {
            f.old.as_deref() == Some(path)
        } else {
            f.path == path
        }
    })?;
    let hunk = files[at].hunks.iter().position(|h| {
        let (s, n) = if left { (h[0], h[1]) } else { (h[2], h[3]) };
        n > 0 && s <= line && line < s + n
    })?;
    Some((at, hunk))
}

/// Where line, on side RIGHT (the head) or LEFT (the merge base) of path in the change old shows, sits
/// in new, the same own change at another head: the same line of the same hunk of the same file. None
/// for a line outside every hunk, which only the files themselves could place.
pub fn remap_line(
    old: &[FileDiff],
    new: &[FileDiff],
    path: &str,
    side: &str,
    line: i64,
) -> Option<i64> {
    let (at, hunk) = hunk_of(old, path, side, line)?;
    let start = |h: &[i64; 4]| if side == "LEFT" { h[0] } else { h[2] };
    let old_start = start(&old[at].hunks[hunk]);
    let new_start = start(new.get(at)?.hunks.get(hunk)?);
    Some(line - old_start + new_start)
}

/// What read_overview finds of the overview a review run wrote.
#[derive(Debug, PartialEq)]
pub enum Overview {
    /// The run wrote none.
    Missing,
    /// Whooper keeps it: the overview without the parts check_overview left out and with the lines it
    /// trimmed, and each change it made (problem), in the order it found them.
    Kept {
        overview: Value,
        problems: Vec<Value>,
    },
    /// Whooper drops all of it: why, and what the run wrote: its JSON, its text when it is not JSON, or
    /// null when it cannot be read.
    Dropped { reason: String, written: Value },
}

/// One change check_overview made to an overview, for whooper show, the page, and whooper
/// check-overview: what it did ("left out", "trimmed", "split", or "found no layer for"), to which
/// kind of part, where the run wrote it, as places[3], the part's title, its layer's for a layer
/// range, or a file's path, and why, in words that follow "Whooper <action> 1 <item>: ".
fn problem(action: &str, item: &str, at: &str, title: Option<&str>, reason: String) -> Value {
    json!({"action": action, "item": item, "at": at, "title": title, "reason": reason})
}

/// A part's lines as a reader names them: "its lines 82–98", or "its line 82".
fn its_lines(span: &(i64, i64)) -> String {
    if span.0 == span.1 {
        format!("its line {}", span.0)
    } else {
        format!("its lines {}", lines(span))
    }
}

/// Lines as a reader counts them: "82–98", or "82" for one line.
fn lines(&(start, end): &(i64, i64)) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}–{end}")
    }
}

/// Spans of lines in words: "60–88", "60–88 and 92–98", or "1–3, 7, and 9–12".
fn lines_list(spans: &[(i64, i64)]) -> String {
    let words: Vec<String> = spans.iter().map(lines).collect();
    match words.as_slice() {
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
        [] => String::new(),
    }
}

/// Each file's changes in a patch, as each hunk's first and last line, by the file's path.
type Spans<'a> = HashMap<&'a str, &'a Vec<(i64, i64)>>;

/// The changes, each hunk's first and last line, that lines start to end of path reach, of those
/// patch shows in each file (spans); Err with why when they reach none.
fn reached(spans: &Spans, path: &str, start: i64, end: i64) -> Result<Vec<(i64, i64)>, String> {
    let Some(spans) = spans.get(path) else {
        return Err(format!("it names {path}, which the diff does not change"));
    };
    if start > end {
        return Err(format!(
            "its lines of {path} run backward, from {start} to {end}"
        ));
    }
    let reached: Vec<(i64, i64)> = spans
        .iter()
        .copied()
        .filter(|&(first, last)| first <= end && start <= last)
        .collect();
    if reached.is_empty() {
        return Err(format!(
            "{} of {path} {} outside every change the diff shows in that file",
            its_lines(&(start, end)),
            if start == end { "is" } else { "are" }
        ));
    }
    Ok(reached)
}

/// The part of lines start to end inside change.
fn clamp((first, last): (i64, i64), start: i64, end: i64) -> (i64, i64) {
    (first.max(start), last.min(end))
}

/// Why lines start to end, of path when it is named, show only as shown: they cross the gap between
/// the changes they reach, or run past the one change they reach.
fn trim_reason(
    (start, end): (i64, i64),
    path: Option<&str>,
    reached: &[(i64, i64)],
    shown: &[(i64, i64)],
) -> String {
    let how = if reached.len() > 1 {
        format!(
            "span {} changes in the diff ({})",
            reached.len(),
            lines_list(reached)
        )
    } else {
        format!("reach past the diff's change at {}", lines_list(reached))
    };
    format!(
        "{}{} {how}, so the walkthrough shows {}",
        its_lines(&(start, end)),
        path.map(|p| format!(" of {p}")).unwrap_or_default(),
        lines_list(shown)
    )
}

/// The lines a place or a layer range names.
fn span_of(part: &Value) -> (i64, i64) {
    (
        part["start_line"].as_i64().unwrap_or(0),
        part["end_line"].as_i64().unwrap_or(0),
    )
}

/// Checks one place against its schema and the diff: Err with why Whooper leaves it out, or Ok with
/// why it trimmed the place's lines to the first change they reach, when it did. A place shows one
/// run of lines, so lines that span two changes keep those of the first.
fn check_place(
    place: &mut Value,
    schema: &Value,
    at: &str,
    spans: &Spans,
) -> Result<Option<String>, String> {
    crate::schema::check(place, schema, at)?;
    // A place says what it does, what could go wrong, and what to check; a run from before those
    // three wrote one reason instead. Checked here, as a schema anyOf's error names no field.
    let has = |key: &str| place.get(key).is_some();
    if !has("reason") && !["does", "risk", "check"].into_iter().all(has) {
        return Err("it needs does, risk, and check, or a reason".into());
    }
    let (start, end) = span_of(place);
    let reached = reached(
        spans,
        place["path"].as_str().unwrap_or_default(),
        start,
        end,
    )?;
    let shown = clamp(reached[0], start, end);
    if shown == (start, end) {
        return Ok(None);
    }
    place["start_line"] = json!(shown.0);
    place["end_line"] = json!(shown.1);
    Ok(Some(trim_reason((start, end), None, &reached, &[shown])))
}

/// Checks a place's suggested comment against its schema and the place's lines, start to end, as
/// Whooper keeps them: Err with why Whooper leaves the suggestion out, which keeps the place.
fn check_suggestion(
    suggestion: &Value,
    schema: &Value,
    at: &str,
    (start, end): (i64, i64),
) -> Result<(), String> {
    crate::schema::check(suggestion, schema, at)?;
    if suggestion["body"]
        .as_str()
        .is_some_and(|body| body.trim().is_empty())
    {
        return Err(format!("{at}.body is blank"));
    }
    if let Some(line) = suggestion["line"].as_i64()
        && !(start..=end).contains(&line)
    {
        let place = if start == end {
            format!("line {start}")
        } else {
            format!("lines {}", lines(&(start, end)))
        };
        return Err(format!("its line {line} is outside the place's {place}"));
    }
    Ok(())
}

/// The places of an overview Whooper keeps, at most `most` of them, each trimmed to the first change
/// its lines reach (check_place), with each it left out or trimmed added to problems. A kept place's
/// suggested comment is checked after the trim, against the lines it keeps (check_suggestion), so a
/// bad one costs only itself.
fn check_places(
    places: Vec<Value>,
    schema: &Value,
    most: usize,
    spans: &Spans,
    problems: &mut Vec<Value>,
) -> Vec<Value> {
    let mut kept = Vec::new();
    for (i, mut place) in places.into_iter().enumerate() {
        let at = format!("places[{i}]");
        let title = place["title"].as_str().map(String::from);
        let suggestion = place
            .as_object_mut()
            .and_then(|fields| fields.remove("suggested_comment"));
        let checked = if kept.len() == most {
            Err(format!(
                "{most} places come before it, the most the walkthrough shows"
            ))
        } else {
            check_place(&mut place, schema, &at, spans)
        };
        match checked {
            Ok(trimmed) => {
                if let Some(reason) = trimmed {
                    problems.push(problem("trimmed", "place", &at, title.as_deref(), reason));
                }
                if let Some(suggestion) = suggestion {
                    let at = format!("{at}.suggested_comment");
                    let schema = &schema["properties"]["suggested_comment"];
                    match check_suggestion(&suggestion, schema, &at, span_of(&place)) {
                        Ok(()) => place["suggested_comment"] = suggestion,
                        Err(reason) => problems.push(problem(
                            "left out",
                            "suggested comment",
                            &at,
                            title.as_deref(),
                            reason,
                        )),
                    }
                }
                kept.push(place);
            }
            Err(reason) => {
                problems.push(problem("left out", "place", &at, title.as_deref(), reason))
            }
        }
    }
    kept
}

/// The layers of an overview Whooper keeps, with each it left out, each range it left out, trimmed,
/// or split into one range per change, and each file of files that no kept layer holds added to
/// problems. A layer is checked without its ranges first, so a bad range leaves out only itself, and a
/// layer left with no range goes too. A file may be in several layers, as when one step of the change
/// is a file's new type and a later step its callers, even with the same lines in each.
fn check_layers(
    layers: Vec<Value>,
    schema: &Value,
    files: &[FileDiff],
    spans: &Spans,
    problems: &mut Vec<Value>,
) -> Vec<Value> {
    let range_schema = &schema["properties"]["ranges"]["items"];
    // The files some kept layer holds.
    let mut held: HashSet<String> = HashSet::new();
    let mut kept = Vec::new();
    for (i, mut layer) in layers.into_iter().enumerate() {
        let at = format!("layers[{i}]");
        let title = layer["title"].as_str().map(String::from);
        let ranges = match layer.get_mut("ranges") {
            Some(ranges) if ranges.is_array() => std::mem::replace(ranges, json!([])),
            _ => Value::Null,
        };
        if let Err(reason) = crate::schema::check(&layer, schema, &at) {
            problems.push(problem("left out", "layer", &at, title.as_deref(), reason));
            continue;
        }
        let ranges = ranges.as_array().map(Vec::as_slice).unwrap_or_default();
        let mut fitting = Vec::new();
        for (j, range) in ranges.iter().enumerate() {
            let at = format!("{at}.ranges[{j}]");
            let path = range["path"].as_str().unwrap_or_default();
            let (start, end) = span_of(range);
            let checked = crate::schema::check(range, range_schema, &at)
                .and_then(|()| reached(spans, path, start, end));
            let reached = match checked {
                Ok(reached) => reached,
                Err(reason) => {
                    let title = title.as_deref();
                    problems.push(problem("left out", "layer range", &at, title, reason));
                    continue;
                }
            };
            let shown: Vec<(i64, i64)> = reached.iter().map(|&c| clamp(c, start, end)).collect();
            if shown != [(start, end)] {
                problems.push(problem(
                    if shown.len() > 1 { "split" } else { "trimmed" },
                    "layer range",
                    &at,
                    title.as_deref(),
                    trim_reason((start, end), Some(path), &reached, &shown),
                ));
            }
            held.insert(path.to_string());
            fitting.extend(
                shown
                    .iter()
                    .map(|&(s, e)| json!({"path": path, "start_line": s, "end_line": e})),
            );
        }
        if !ranges.is_empty() && fitting.is_empty() {
            let reason = "none of its ranges is left once those above are left out".to_string();
            problems.push(problem("left out", "layer", &at, title.as_deref(), reason));
            continue;
        }
        layer["ranges"] = Value::Array(fitting);
        kept.push(layer);
    }
    for f in files.iter().filter(|f| !f.spans.is_empty()) {
        if !held.contains(&f.path) {
            problems.push(problem(
                "found no layer for",
                "file",
                "layers",
                Some(&f.path),
                format!("{} is in no layer, so only the Diff shows it", f.path),
            ));
        }
    }
    kept
}

/// The most areas a stack map has columns for; labels that name more show as one chain.
const STACK_AREAS: usize = 3;

/// Checks the overview's optional parts that runs before them lack, leaving out each that breaks a
/// rule with a problem, as check_overview does a place: before and now, which About this PR shows
/// together for a run from before the explainer had them, and code_line, which goes with them; undo
/// and can_break; and each stack label, of which
/// a second for the same PR goes, and whose areas all go when they name more than STACK_AREAS.
fn check_extras(overview: &mut Value, schema: &Value, problems: &mut Vec<Value>) {
    let Some(fields) = overview.as_object_mut() else {
        return;
    };
    for (key, item) in [
        ("before", "before paragraph"),
        ("now", "now paragraph"),
        ("code_line", "In the code line"),
        ("undo", "undo line"),
        ("can_break", "can-break line"),
    ] {
        if let Some(value) = fields.get(key)
            && let Err(reason) = crate::schema::check(value, &schema["properties"][key], key)
        {
            problems.push(problem("left out", item, key, None, reason));
            fields.remove(key);
        }
    }
    for (key, other, item) in [
        ("before", "now", "before paragraph"),
        ("now", "before", "now paragraph"),
    ] {
        if fields.contains_key(key) && !fields.contains_key(other) {
            let reason = format!("it needs {other} too, as the page shows the two together");
            problems.push(problem("left out", item, key, None, reason));
            fields.remove(key);
        }
    }
    if fields.contains_key("code_line") && !fields.contains_key("before") {
        let reason = "it goes under before and now, which the overview lacks".to_string();
        problems.push(problem(
            "left out",
            "In the code line",
            "code_line",
            None,
            reason,
        ));
        fields.remove("code_line");
    }
    let Some(labels) = fields.get_mut("stack_labels") else {
        return;
    };
    let Some(list) = labels.as_array_mut() else {
        let reason = "stack_labels is not of type array".to_string();
        problems.push(problem(
            "left out",
            "stack labels",
            "stack_labels",
            None,
            reason,
        ));
        fields.remove("stack_labels");
        return;
    };
    let item_schema = &schema["properties"]["stack_labels"]["items"];
    let mut seen = HashSet::new();
    let mut i = 0;
    list.retain(|label| {
        let at = format!("stack_labels[{i}]");
        i += 1;
        let title = label["label"].as_str();
        let fits = crate::schema::check(label, item_schema, &at).and_then(|()| {
            if seen.insert(label["pr"].as_i64()) {
                Ok(())
            } else {
                Err(format!("an earlier label names #{} too", label["pr"]))
            }
        });
        if let Err(reason) = &fits {
            problems.push(problem(
                "left out",
                "stack label",
                &at,
                title,
                reason.clone(),
            ));
        }
        fits.is_ok()
    });
    let areas: HashSet<&str> = list.iter().filter_map(|l| l["area"].as_str()).collect();
    if areas.len() > STACK_AREAS {
        let reason = format!(
            "the labels name {} areas, more than the {STACK_AREAS} the stack map has columns for, so it shows one chain",
            areas.len()
        );
        problems.push(problem(
            "left out",
            "stack areas",
            "stack_labels",
            None,
            reason,
        ));
        for label in list.iter_mut().filter_map(Value::as_object_mut) {
            label.remove("area");
        }
    }
}

/// Checks the overview's explainer, the walkthrough's About this PR, as check_extras does its parts:
/// Whooper leaves out each part that breaks a rule, with a problem, and keeps the rest
/// (checked_explainer).
fn check_explainer(overview: &mut Value, schema: &Value, problems: &mut Vec<Value>) {
    let Some(fields) = overview.as_object_mut() else {
        return;
    };
    let Some(written) = fields.remove("explainer") else {
        return;
    };
    if let Some(kept) = checked_explainer(written, &schema["properties"]["explainer"], problems) {
        fields.insert("explainer".into(), kept);
    }
}

/// The explainer's text parts, each checked on its own, with the words a problem names it by.
const EXPLAINER_TEXTS: [(&str, &str); 7] = [
    ("point", "point line"),
    ("why", "why paragraph"),
    ("what", "what paragraph"),
    ("before", "before paragraph"),
    ("now", "now paragraph"),
    ("how", "how paragraph"),
    ("how_it_fits", "how-it-fits line"),
];

/// The explainer's lists, each item checked on its own: the list's key, the words a problem names an
/// item by and many of them by, and the item's field that a problem quotes as its title.
const EXPLAINER_LISTS: [(&str, &str, &str, &str); 3] = [
    ("code", "code link", "code links", "name"),
    ("decisions", "decision", "decisions", "choice"),
    ("glossary", "glossary term", "terms", "term"),
];

/// An explainer with each part that breaks a rule of schema, the explainer's schema, left out and
/// added to problems; None when nothing of it is left to show. A part it does not know goes, as does
/// each text part that does not fit, before without now and now without before, and each item of a
/// list that does not fit or comes past the list's maxItems; a glossary term also goes when an earlier
/// term names it in any case. All of it goes when it is no object, or has neither a point nor a what,
/// as the section opens with one of them.
fn checked_explainer(
    mut written: Value,
    schema: &Value,
    problems: &mut Vec<Value>,
) -> Option<Value> {
    let Some(fields) = written.as_object_mut() else {
        let reason = "explainer is not of type object".to_string();
        problems.push(problem("left out", "explainer", "explainer", None, reason));
        return None;
    };
    let known = &schema["properties"];
    let unknown: Vec<String> = fields
        .keys()
        .filter(|k| known.get(k.as_str()).is_none())
        .cloned()
        .collect();
    for key in unknown {
        let at = format!("explainer.{key}");
        let reason = format!("explainer has unexpected {key}");
        problems.push(problem("left out", "explainer part", &at, None, reason));
        fields.remove(&key);
    }
    for (key, item) in EXPLAINER_TEXTS {
        let at = format!("explainer.{key}");
        if let Some(value) = fields.get(key)
            && let Err(reason) = crate::schema::check(value, &known[key], &at)
        {
            problems.push(problem("left out", item, &at, None, reason));
            fields.remove(key);
        }
    }
    for (key, other, item) in [
        ("before", "now", "before paragraph"),
        ("now", "before", "now paragraph"),
    ] {
        if fields.contains_key(key) && !fields.contains_key(other) {
            let at = format!("explainer.{key}");
            let reason = format!("it needs {other} too, as the section shows the two together");
            problems.push(problem("left out", item, &at, None, reason));
            fields.remove(key);
        }
    }
    for (key, item, items, title_key) in EXPLAINER_LISTS {
        let Some(value) = fields.get_mut(key) else {
            continue;
        };
        let at = format!("explainer.{key}");
        let Some(list) = value.as_array_mut() else {
            let reason = format!("{at} is not of type array");
            problems.push(problem("left out", key, &at, None, reason));
            fields.remove(key);
            continue;
        };
        let item_schema = &known[key]["items"];
        let most = known[key]["maxItems"]
            .as_u64()
            .map_or(usize::MAX, |n| n as usize);
        let mut seen = HashSet::new();
        let mut kept = Vec::new();
        for (i, entry) in std::mem::take(list).into_iter().enumerate() {
            let at = format!("{at}[{i}]");
            let title = entry[title_key].as_str().map(str::to_string);
            let fits = crate::schema::check(&entry, item_schema, &at).and_then(|()| {
                let name = title.as_deref().unwrap_or_default().trim().to_lowercase();
                if key == "glossary" && !seen.insert(name) {
                    Err("an earlier term names it too".to_string())
                } else if kept.len() == most {
                    Err(format!("the section shows at most {most} {items}"))
                } else {
                    Ok(())
                }
            });
            match fits {
                Ok(()) => kept.push(entry),
                Err(reason) => {
                    problems.push(problem("left out", item, &at, title.as_deref(), reason))
                }
            }
        }
        *list = kept;
    }
    if !fields.contains_key("point") && !fields.contains_key("what") {
        let reason = "explainer lacks point and what".to_string();
        problems.push(problem("left out", "explainer", "explainer", None, reason));
        return None;
    }
    if let Err(reason) = crate::schema::check(&written, schema, "explainer") {
        problems.push(problem("left out", "explainer", "explainer", None, reason));
        return None;
    }
    Some(written)
}

/// Checks an explainer that whooper explain wrote, as check_overview checks a review's: the
/// explainer to save, None when nothing of it is left, and each part Whooper left out, with why.
pub fn check_written_explainer(written: Value) -> Result<(Option<Value>, Vec<Value>), String> {
    let schema = overview_schema()?;
    let mut problems = Vec::new();
    let kept = checked_explainer(written, &schema["properties"]["explainer"], &mut problems);
    Ok((kept, problems))
}

/// Checks a follow-up's follow_up, as check_overview does a place: all of it goes when the review is no
/// follow-up, as follow_up, the IDs of the comments it checks, is None, or when its summary does not
/// fit; and each of its comments that does not fit, names no ID of follow_up, names one an earlier
/// comment named, says a fix or answer doesn't hold (fixed_incorrectly, answer_wrong) without the
/// problem that says why, says a comment asks nothing (no_ask), which only a review message
/// (crate::follow_up::is_message) may, or says a review message doesn't hold (doesnt_hold), which only
/// a comment, with a thread to retract it in, may.
fn check_follow_up(
    overview: &mut Value,
    schema: &Value,
    follow_up: Option<&HashSet<String>>,
    problems: &mut Vec<Value>,
) {
    let Some(fields) = overview.as_object_mut() else {
        return;
    };
    let Some(written) = fields.get_mut("follow_up") else {
        return;
    };
    let part_schema = &schema["properties"]["follow_up"];
    let mut rest = written.clone();
    if let Some(list) = rest.get_mut("comments").filter(|c| c.is_array()) {
        *list = json!([]);
    }
    let fits = match follow_up {
        None => Err("the review is no follow-up, so it has no comments to account for".to_string()),
        Some(_) => crate::schema::check(&rest, part_schema, "follow_up"),
    };
    let (Some(ids), Ok(())) = (follow_up, &fits) else {
        let reason = fits.err().unwrap_or_default();
        problems.push(problem("left out", "follow-up", "follow_up", None, reason));
        fields.remove("follow_up");
        return;
    };
    let item_schema = &part_schema["properties"]["comments"]["items"];
    let mut seen = HashSet::new();
    let mut i = 0;
    if let Some(list) = written["comments"].as_array_mut() {
        list.retain(|comment| {
            let at = format!("follow_up.comments[{i}]");
            i += 1;
            let id = comment["id"].as_str().unwrap_or_default();
            let fits = crate::schema::check(comment, item_schema, &at).and_then(|()| {
                if !ids.contains(id) {
                    Err(format!("the facts list no comment {id}"))
                } else if !seen.insert(id.to_string()) {
                    Err(format!("an earlier entry names {id} too"))
                } else if comment["status"] == "no_ask" && !crate::follow_up::is_message(id) {
                    Err(format!(
                        "{id} is no_ask, which only a review message, such as r1-m, may be"
                    ))
                } else if comment["status"] == "doesnt_hold" && crate::follow_up::is_message(id) {
                    Err(format!(
                        "{id} is doesnt_hold, which only a comment, such as r1-c2, may be"
                    ))
                } else if matches!(
                    comment["status"].as_str(),
                    Some("fixed_incorrectly" | "answer_wrong")
                ) && comment.get("problem").is_none()
                {
                    Err(format!(
                        "{id} is {} but says no problem",
                        comment["status"].as_str().unwrap_or_default()
                    ))
                } else {
                    Ok(())
                }
            });
            if let Err(reason) = &fits {
                let title = comment["summary"].as_str();
                problems.push(problem(
                    "left out",
                    "follow-up comment",
                    &at,
                    title,
                    reason.clone(),
                ));
            }
            fits.is_ok()
        });
    }
}

/// Checks the overview a review run wrote against patch, part by part, as prompts/review.md's overview
/// section and schemas/overview.json set its rules. Whooper leaves out a part that breaks a rule and
/// keeps the rest, so one bad place costs only that place: a before-and-after row, checked or
/// not-checked line, or flow that does not fit its schema; a place that does not, that lacks does,
/// risk, and check or an older run's reason, that comes after the fifth, or whose lines are outside
/// the diff's changes; a place's suggested comment that does not fit, is blank, or names a line
/// outside the place's; a layer that does not fit without its ranges; a layer range that does not fit,
/// names a file an earlier layer holds, or is outside the diff's changes; a layer left with no range;
/// an optional part that runs before it lack, such as before and now or a stack label (check_extras);
/// and a follow-up's account of a comment that does not fit or names none of follow_up, the IDs of the
/// comments a follow-up review checks, or all of it for a review that is no follow-up (check_follow_up).
/// Lines that reach past their change are trimmed to it: a place keeps those in the first change they
/// reach, and a layer range splits into one range per change. A file the patch shows lines of that no
/// layer holds is listed too. Err, which drops the whole overview, only when what remains does not fit
/// the schema: it is not an object, or a top-level field is missing, unexpected, or of the wrong type.
pub fn check_overview(
    mut overview: Value,
    patch: &str,
    follow_up: Option<&HashSet<String>>,
) -> Result<(Value, Vec<Value>), String> {
    let schema = overview_schema()?;
    let items = |key: &str| &schema["properties"][key]["items"];
    let files = diff_files(patch);
    let spans: Spans = files.iter().map(|f| (f.path.as_str(), &f.spans)).collect();
    let mut problems = Vec::new();

    for (key, item, title) in [
        ("before_after", "before-and-after row", "label"),
        ("checked", "checked line", ""),
        ("not_checked", "not-checked line", ""),
    ] {
        if let Some(list) = overview.get_mut(key).and_then(Value::as_array_mut) {
            let mut i = 0;
            list.retain(|part| {
                let at = format!("{key}[{i}]");
                i += 1;
                let fits = crate::schema::check(part, items(key), &at);
                if let Err(reason) = &fits {
                    let title = part.get(title).and_then(Value::as_str);
                    problems.push(problem("left out", item, &at, title, reason.clone()));
                }
                fits.is_ok()
            });
        }
    }

    if let Some(flow) = overview.get_mut("flow").filter(|flow| !flow.is_null())
        && let Err(reason) = crate::schema::check(flow, &schema["properties"]["flow"], "flow")
    {
        let title = flow["title"].as_str().map(String::from);
        problems.push(problem(
            "left out",
            "call diagram",
            "flow",
            title.as_deref(),
            reason,
        ));
        *flow = Value::Null;
    }

    check_extras(&mut overview, &schema, &mut problems);
    check_explainer(&mut overview, &schema, &mut problems);
    check_follow_up(&mut overview, &schema, follow_up, &mut problems);

    if let Some(places) = overview.get_mut("places").and_then(Value::as_array_mut) {
        let most = schema["properties"]["places"]["maxItems"]
            .as_u64()
            .unwrap_or(5) as usize;
        *places = check_places(
            std::mem::take(places),
            items("places"),
            most,
            &spans,
            &mut problems,
        );
    }
    if let Some(layers) = overview.get_mut("layers").and_then(Value::as_array_mut) {
        *layers = check_layers(
            std::mem::take(layers),
            items("layers"),
            &files,
            &spans,
            &mut problems,
        );
    }

    crate::schema::check(&overview, &schema, "overview")?;
    Ok((overview, problems))
}

/// schemas/overview.json.
fn overview_schema() -> Result<Value, String> {
    fs::read_to_string(crate::config::root().join("schemas").join("overview.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| "schemas/overview.json cannot be read".to_string())
}

/// Checks one place that whooper rewrite-places wrote, at `at`, such as places[2], as check_overview
/// checks a review's place against patch: Err with why Whooper keeps the old place instead, or Ok with
/// the place to save, as written, so its lines are trimmed only where Whooper shows it, as for a
/// review's own place; and why its suggested comment was left out, when that alone breaks a rule.
pub fn check_rewritten_place(
    place: &Value,
    at: &str,
    patch: &str,
) -> Result<(Value, Option<String>), String> {
    let schema = overview_schema()?;
    let schema = &schema["properties"]["places"]["items"];
    let files = diff_files(patch);
    let spans: Spans = files.iter().map(|f| (f.path.as_str(), &f.spans)).collect();
    let mut place = place.clone();
    let suggestion = place
        .as_object_mut()
        .and_then(|fields| fields.remove("suggested_comment"));
    let mut shown = place.clone();
    check_place(&mut shown, schema, at, &spans)?;
    let Some(suggestion) = suggestion else {
        return Ok((place, None));
    };
    let at = format!("{at}.suggested_comment");
    match check_suggestion(
        &suggestion,
        &schema["properties"]["suggested_comment"],
        &at,
        span_of(&shown),
    ) {
        Ok(()) => {
            place["suggested_comment"] = suggestion;
            Ok((place, None))
        }
        Err(reason) => Ok((place, Some(reason))),
    }
}

/// The JSON in the file at path: None without the file, else Err with why Whooper cannot use it and
/// what it held: its text when it is not JSON, or null when it cannot be read.
fn read_written(path: &Path) -> Option<Result<Value, (String, Value)>> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err((format!("{name} cannot be read: {e}"), Value::Null))),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Some(Err((
            format!("{name} cannot be read: it is not UTF-8"),
            Value::Null,
        )));
    };
    Some(serde_json::from_str(&text).map_err(|e| (format!("{name} is not JSON: {e}"), json!(text))))
}

/// The overview the review run in run wrote in overview.json, as Whooper shows it (check_overview).
/// Without that file, the overview whooper-review moved aside to overview.invalid.json, as it did with
/// a whole overview for one bad part before Whooper kept the rest, checked again by today's rules.
pub fn read_overview(run: &Path, patch: &str) -> Overview {
    let written = match read_written(&run.join("overview.json")) {
        Some(Ok(written)) => written,
        Some(Err((reason, written))) => return Overview::Dropped { reason, written },
        None => match read_written(&run.join("overview.invalid.json")) {
            Some(Ok(aside)) if aside["overview"].is_object() => aside["overview"].clone(),
            Some(Ok(aside)) => {
                return Overview::Dropped {
                    reason: aside["reason"].as_str().unwrap_or_default().to_string(),
                    written: aside["overview"].clone(),
                };
            }
            _ => return Overview::Missing,
        },
    };
    match check_overview(written.clone(), patch, crate::follow_up::ids(run).as_ref()) {
        Ok((overview, problems)) => Overview::Kept { overview, problems },
        Err(reason) => Overview::Dropped { reason, written },
    }
}

/// One change check_overview made, as whooper check-overview prints it.
fn problem_words(problem: &Value) -> String {
    let text = |key: &str| problem[key].as_str().unwrap_or_default();
    let named = match problem["title"].as_str() {
        Some(title) => format!("{} “{title}”", text("item")),
        None => text("item").to_string(),
    };
    // "left out" puts its "it" before the "out": "Whooper left it out."
    let did = match text("action") {
        "left out" => "left it out".to_string(),
        action => format!("{action} it"),
    };
    format!(
        "{} ({named}): {}. Whooper {did}.",
        text("at"),
        text("reason")
    )
}

/// whooper check-overview <path>: checks the overview.json at path, or in the run directory path
/// names, against the diff.patch beside it, as Whooper does once the review ends, and prints each
/// part it would leave out or change, in words; fails when it finds any. Reads only.
pub fn check_command(path: &Path) -> crate::fsx::Result<()> {
    let file = if path.is_dir() {
        path.join("overview.json")
    } else {
        path.to_path_buf()
    };
    let Some(written) = read_written(&file) else {
        crate::fail!("whooper-check-overview: no {}", file.display())
    };
    let folder = file.parent().unwrap_or(Path::new("."));
    let Some(patch) = crate::fsx::read_text(&folder.join("diff.patch")) else {
        crate::fail!(
            "whooper-check-overview: no diff.patch in {}, which the overview is checked against",
            folder.display()
        )
    };
    let checked = written.map_err(|(reason, _)| reason).and_then(|written| {
        check_overview(written, &patch, crate::follow_up::ids(folder).as_ref())
    });
    match checked {
        Ok((_, problems)) if problems.is_empty() => {
            println!("The overview keeps every rule.");
            Ok(())
        }
        Ok((_, problems)) => {
            println!(
                "Whooper would change {} of the overview. Fix each in the file, then run this again:",
                crate::fsx::plural(problems.len(), "part", "parts")
            );
            for p in &problems {
                println!("- {}", problem_words(p));
            }
            Err(crate::fsx::Exit::new(1, ""))
        }
        Err(reason) => {
            println!(
                "Whooper would drop the whole overview: {reason}. Fix it, then run this again."
            );
            Err(crate::fsx::Exit::new(1, ""))
        }
    }
}

/// What git <args> prints in repo's clone, or None when git fails. --no-lazy-fetch keeps git from
/// fetching an object the partial clone lacks, so this only reads the clone. It takes no lock: git
/// reads objects and refs safely while a review fetches into the clone or a gc repacks it.
pub fn read_clone_bytes(repo: &str, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(repo_clone(repo).join(".git"))
        .arg("--no-lazy-fetch")
        .args(args)
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .output_locked()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// read_clone_bytes as text.
fn read_clone(repo: &str, args: &[&str]) -> Option<String> {
    read_clone_bytes(repo, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The commits git log <args> lists in repo's clone, newest first, each with its sha, title, author's
/// name, time, and the files it changed, or None when git fails. A rename lists as a delete and an add,
/// since finding renames takes file contents that a partial clone lacks.
pub fn clone_log(repo: &str, args: &[&str]) -> Option<Vec<Value>> {
    let mut all = vec![
        "log",
        "-z",
        "--no-renames",
        "--name-only",
        "--format=//%H%x00%s%x00%an%x00%at",
    ];
    all.extend_from_slice(args);
    let log = read_clone(repo, &all)?;
    let mut commits: Vec<Value> = Vec::new();
    let mut fields = log.split('\0');
    while let Some(field) = fields.next() {
        if let Some(sha) = field.strip_prefix("//") {
            let title = fields.next().unwrap_or_default();
            let author = fields.next().unwrap_or_default();
            let at = fields.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            commits.push(json!({"sha": sha, "title": title, "author": author, "at": local_time(at), "files": []}));
        } else if !field.is_empty()
            && let Some(last) = commits.last_mut()
        {
            last["files"]
                .as_array_mut()
                .unwrap()
                .push(json!(field.strip_prefix('\n').unwrap_or(field)));
        }
    }
    Some(commits)
}

/// The files outside paths, the PR's files, that changed together with one of them in commits: each
/// with the PR's file it changed with most (partner), the share of that file's commits it changed in
/// too (ratio), and in how many (commits). A file counts from a ratio of 0.6 and 3 commits; at most 5,
/// highest ratio first, then most commits, then by path.
pub fn co_change(commits: &[HashSet<String>], paths: &HashSet<String>) -> Value {
    let (mut changes, mut together) = (
        HashMap::<&str, i64>::new(),
        HashMap::<(&str, &str), i64>::new(),
    );
    for files in commits {
        for partner in files.intersection(paths) {
            *changes.entry(partner).or_default() += 1;
            for path in files.difference(paths) {
                *together.entry((path, partner)).or_default() += 1;
            }
        }
    }
    let mut rows: Vec<(f64, i64, &str, &str)> = together
        .iter()
        .map(|(&(path, partner), &n)| (n as f64 / changes[partner] as f64, n, path, partner))
        .collect();
    rows.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap()
            .then(b.1.cmp(&a.1))
            .then(a.2.cmp(b.2))
            .then(a.3.cmp(b.3))
    });
    let mut seen = HashSet::new();
    let mut best = Vec::new();
    for (ratio, n, path, partner) in rows {
        if n >= 3 && ratio >= 0.6 && seen.insert(path) {
            best.push(json!({"path": path, "partner": partner, "ratio": ratio, "commits": n}));
        }
    }
    best.truncate(5);
    Value::Array(best)
}

/// The JSON objects output holds, one a line, such as the events go test -json prints.
pub fn json_lines(output: &str) -> Vec<Value> {
    output
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(Value::is_object)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_whose_surrounding_lines_alone_differ_names_the_hunks_they_differ_in() {
        let file = |second_context: &str, added: &str| {
            format!(
                "diff --git a/a.txt b/a.txt\nindex 1111111..2222222 100644\n--- a/a.txt\n+++ b/a.txt\n\
                 @@ -3,3 +3,4 @@ x\n c\n-d\n+D\n+E\n e\n\
                 @@ -20,3 +21,3 @@ y\n {second_context}\n-t\n+{added}\n u\n"
            )
        };
        let reviewed = file("s", "T");
        // The same change: nothing differs.
        assert_eq!(context_changed_hunks(&reviewed, &reviewed), Some(vec![]));
        // The base changed the line above the second hunk's change.
        assert_eq!(
            context_changed_hunks(&reviewed, &file("S", "T")),
            Some(vec![("a.txt".to_string(), 1)])
        );
        // The PR's own lines changed: no carry.
        assert_eq!(context_changed_hunks(&reviewed, &file("s", "T2")), None);
        // Another hunk shape: no carry.
        let fewer = reviewed
            .replace(" e\n@@", "@@")
            .replace("-3,3 +3,4", "-3,2 +3,3");
        assert_eq!(context_changed_hunks(&reviewed, &fewer), None);
    }

    /// A run's diff.patch with each kind of file git diff writes: a changed file with two hunks, an added
    /// file, a deleted file, a binary file, a pure rename, a path git quotes, and a path with a space,
    /// whose --- and +++ lines git ends with a tab.
    const PATCH: &str = concat!(
        "diff --git a/api/runs.go b/api/runs.go\nindex 1111111..2222222 100644\n--- a/api/runs.go\n+++ b/api/runs.go\n",
        "@@ -10,7 +10,8 @@ func List() {\n a\n b\n c\n-d\n+D\n+E\n f\n g\n h\n",
        "@@ -40,6 +41,7 @@ func Page() {\n p\n q\n r\n+s\n t\n u\n v\n",
        "diff --git a/api/cursor.go b/api/cursor.go\nnew file mode 100644\nindex 0000000..3333333\n--- /dev/null\n",
        "+++ b/api/cursor.go\n@@ -0,0 +1,3 @@\n+package api\n+\n+type Cursor string\n",
        "diff --git a/api/old.go b/api/old.go\ndeleted file mode 100644\nindex 4444444..0000000\n--- a/api/old.go\n",
        "+++ /dev/null\n@@ -1,2 +0,0 @@\n-package api\n-// Old paging.\n",
        "diff --git a/web/logo.png b/web/logo.png\nindex 5555555..6666666 100644\n",
        "Binary files a/web/logo.png and b/web/logo.png differ\n",
        "diff --git a/docs/a.md b/docs/b.md\nsimilarity index 100%\nrename from docs/a.md\nrename to docs/b.md\n",
        "diff --git \"a/docs/caf\\303\\251.md\" \"b/docs/caf\\303\\251.md\"\nindex 7777777..8888888 100644\n",
        "--- \"a/docs/caf\\303\\251.md\"\n+++ \"b/docs/caf\\303\\251.md\"\n@@ -1 +1 @@\n-old\n+new\n",
        "diff --git a/docs/read me.md b/docs/read me.md\nindex 9999999..aaaaaaa 100644\n",
        "--- a/docs/read me.md\t\n+++ b/docs/read me.md\t\n@@ -2,0 +3 @@ intro\n+added\n",
    );

    /// An overview of PATCH that keeps every rule of prompts/review.md's overview.
    fn overview() -> Value {
        json!({
            "summary": "Pages GET /v1/runs by a cursor, so exports of large projects finish.",
            "verdict_reason": "The cursor skips runs created in the same millisecond.",
            "before_after": [{"label": "API callers", "before": "GET /v1/runs returns at most 100 runs.",
                              "after": "It returns up to 500 runs and a next_cursor."}],
            "places": [{"id": "p1", "title": "Runs with equal timestamps",
                        "context": "GET /v1/runs lists a project's runs for the export button.",
                        "does": "Pages an export of runs by a cursor.",
                        "risk": "Two runs made in the same millisecond: the second page skips one.",
                        "check": "Does Page's ORDER BY match the cursor's fields?",
                        "evidence": {"kind": "ran", "detail": "TestPage at head and base"},
                        "path": "api/runs.go", "start_line": 41, "end_line": 47,
                        "suggested_comment": {"body": "**question:** Could two runs share a created_at here?", "line": 44}}],
            "layers": [
                {"id": "l1", "title": "The cursor", "intent": "A cursor type, and List and Page take it.", "read_hint": "read",
                 "ranges": [{"path": "api/cursor.go", "start_line": 1, "end_line": 3},
                            {"path": "api/runs.go", "start_line": 12, "end_line": 14},
                            {"path": "api/runs.go", "start_line": 41, "end_line": 47}]},
                {"id": "l2", "title": "The old paging", "intent": "Removed.", "read_hint": "skim",
                 "ranges": [{"path": "api/old.go", "start_line": 1, "end_line": 2}]},
                {"id": "l3", "title": "Docs", "intent": "Wording only.", "read_hint": "skip",
                 "ranges": [{"path": "docs/café.md", "start_line": 1, "end_line": 1},
                            {"path": "docs/read me.md", "start_line": 3, "end_line": 3}]},
            ],
            "flow": {"title": "Paging an export", "input": "GET /v1/runs?cursor=c1", "calls": [
                {"from": "handler", "to": "store", "label": "Page(c1)", "status": "changed", "old_label": "List()",
                 "path": "api/runs.go", "line": 44},
                {"from": "store", "to": "MySQL", "label": "SELECT ... LIMIT 500", "status": "same", "old_label": null,
                 "path": null, "line": null}]},
            "checked": ["Ran TestPage at head and base."],
            "not_checked": ["The query plan: the sandbox has no database."],
        })
    }

    fn range(path: &str, start: i64, end: i64) -> Value {
        json!({"path": path, "start_line": start, "end_line": end})
    }

    #[test]
    fn an_overview_that_keeps_every_rule_passes() {
        let kept = |value: Value| check_overview(value.clone(), PATCH, None) == Ok((value, vec![]));
        assert!(kept(overview()));
        // The caps on a place's words only catch runaway text, and count characters, not bytes.
        let mut at_caps = overview();
        at_caps["places"][0]["title"] = json!("é".repeat(200));
        for key in ["context", "does", "risk", "check"] {
            at_caps["places"][0][key] = json!("é".repeat(1000));
        }
        at_caps["places"][0]["reason"] = json!("é".repeat(500));
        at_caps["places"][0]["evidence"]["detail"] = json!("é".repeat(500));
        at_caps["places"][0]["suggested_comment"]["body"] = json!("é".repeat(3000));
        assert!(kept(at_caps));
        // A place needs no context or suggested comment, and a suggestion without a line goes on the
        // place's last line.
        let mut bare = overview();
        let place = bare["places"][0].as_object_mut().unwrap();
        place.remove("context");
        place["suggested_comment"]
            .as_object_mut()
            .unwrap()
            .remove("line");
        assert!(kept(bare.clone()));
        bare["places"][0]
            .as_object_mut()
            .unwrap()
            .remove("suggested_comment");
        assert!(kept(bare));
        // A run from before does, risk, and check wrote one reason for each place.
        let mut older = overview();
        let place = older["places"][0].as_object_mut().unwrap();
        for key in ["does", "risk", "check"] {
            place.remove(key);
        }
        place.insert("reason".into(), json!("Page orders by created_at only."));
        assert!(kept(older));
        // A file may be in several layers, even with the same lines in each.
        let mut twice = overview();
        let ranges = twice["layers"][1]["ranges"].as_array_mut().unwrap();
        ranges.push(range("api/cursor.go", 1, 3));
        ranges.push(range("api/runs.go", 41, 44));
        twice["layers"][2]["ranges"]
            .as_array_mut()
            .unwrap()
            .push(range("api/runs.go", 41, 47));
        assert!(kept(twice));
        // A PR that changes no flow between components has none.
        let mut no_flow = overview();
        no_flow["flow"] = Value::Null;
        assert!(kept(no_flow));
    }

    fn left_out(item: &str, at: &str, title: Option<&str>, reason: &str) -> Value {
        problem("left out", item, at, title, reason.into())
    }

    #[test]
    fn a_part_that_breaks_a_rule_is_left_out_or_trimmed_and_the_rest_kept() {
        type Change = fn(&mut Value);
        let place = Some("Runs with equal timestamps");
        let (cursor, old, docs) = (Some("The cursor"), Some("The old paging"), Some("Docs"));
        let no_layer = |path: &str| {
            problem(
                "found no layer for",
                "file",
                "layers",
                Some(path),
                format!("{path} is in no layer, so only the Diff shows it"),
            )
        };
        // Each case: what the run wrote differently, what Whooper keeps of overview() instead, and why.
        let cases: Vec<(Change, Change, Vec<Value>)> = vec![
            (
                |o| o["layers"][0]["ranges"][1] = range("api/runs.go", 20, 22),
                |o| {
                    o["layers"][0]["ranges"].as_array_mut().unwrap().remove(1);
                },
                vec![left_out("layer range", "layers[0].ranges[1]", cursor,
                    "its lines 20–22 of api/runs.go are outside every change the diff shows in that file")],
            ),
            // A layer range across two hunks splits into one range per hunk.
            (
                |o| o["layers"][0]["ranges"][1] = range("api/runs.go", 12, 45),
                |o| {
                    let ranges = o["layers"][0]["ranges"].as_array_mut().unwrap();
                    ranges.splice(1..2, [range("api/runs.go", 12, 17), range("api/runs.go", 41, 45)]);
                },
                vec![problem("split", "layer range", "layers[0].ranges[1]", cursor,
                    "its lines 12–45 of api/runs.go span 2 changes in the diff (10–17 and 41–47), so the walkthrough shows 12–17 and 41–45".into())],
            ),
            (
                |o| o["layers"][0]["ranges"][1] = range("api/runs.go", 14, 12),
                |o| {
                    o["layers"][0]["ranges"].as_array_mut().unwrap().remove(1);
                },
                vec![left_out("layer range", "layers[0].ranges[1]", cursor,
                    "its lines of api/runs.go run backward, from 14 to 12")],
            ),
            (
                |o| o["layers"][1]["ranges"][0]["end_line"] = json!(3),
                |_| {},
                vec![problem("trimmed", "layer range", "layers[1].ranges[0]", old,
                    "its lines 1–3 of api/old.go reach past the diff's change at 1–2, so the walkthrough shows 1–2".into())],
            ),
            (
                |o| o["layers"][2]["ranges"].as_array_mut().unwrap().push(range("web/logo.png", 1, 1)),
                |_| {},
                vec![left_out("layer range", "layers[2].ranges[2]", docs,
                    "its line 1 of web/logo.png is outside every change the diff shows in that file")],
            ),
            // A layer left with no range goes too, and its file is in no layer.
            (
                |o| o["layers"][1]["ranges"][0]["path"] = json!("api/other.go"),
                |o| {
                    o["layers"].as_array_mut().unwrap().remove(1);
                },
                vec![
                    left_out("layer range", "layers[1].ranges[0]", old, "it names api/other.go, which the diff does not change"),
                    left_out("layer", "layers[1]", old, "none of its ranges is left once those above are left out"),
                    no_layer("api/old.go"),
                ],
            ),
            (
                |o| {
                    o["layers"].as_array_mut().unwrap().pop();
                },
                |o| {
                    o["layers"].as_array_mut().unwrap().pop();
                },
                vec![no_layer("docs/café.md"), no_layer("docs/read me.md")],
            ),
            (
                |o| o["layers"][1] = json!("The old paging"),
                |o| {
                    o["layers"].as_array_mut().unwrap().remove(1);
                },
                vec![
                    left_out("layer", "layers[1]", None, "layers[1] is not of type object"),
                    no_layer("api/old.go"),
                ],
            ),
            (
                |o| o["layers"][0]["read_hint"] = json!("deep"),
                |o| {
                    o["layers"].as_array_mut().unwrap().remove(0);
                },
                vec![
                    left_out("layer", "layers[0]", cursor, r#"layers[0].read_hint is "deep", not one of ["read","skim","skip"]"#),
                    no_layer("api/runs.go"),
                    no_layer("api/cursor.go"),
                ],
            ),
            // A place across two hunks keeps the lines of the first; one outside every hunk goes.
            (
                |o| {
                    o["places"][0]["start_line"] = json!(15);
                    o["places"][0]["suggested_comment"] = json!({"body": "Why?"});
                },
                |o| {
                    o["places"][0]["start_line"] = json!(15);
                    o["places"][0]["end_line"] = json!(17);
                    o["places"][0]["suggested_comment"] = json!({"body": "Why?"});
                },
                vec![problem("trimmed", "place", "places[0]", place,
                    "its lines 15–47 span 2 changes in the diff (10–17 and 41–47), so the walkthrough shows 15–17".into())],
            ),
            (
                |o| {
                    o["places"][0]["start_line"] = json!(30);
                    o["places"][0]["end_line"] = json!(31);
                },
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place,
                    "its lines 30–31 of api/runs.go are outside every change the diff shows in that file")],
            ),
            (
                |o| o["places"][0]["path"] = json!("api/other.go"),
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place, "it names api/other.go, which the diff does not change")],
            ),
            (
                |o| o["places"] = json!(vec![o["places"][0].clone(); 6]),
                |o| o["places"] = json!(vec![o["places"][0].clone(); 5]),
                vec![left_out("place", "places[5]", place, "5 places come before it, the most the walkthrough shows")],
            ),
            (
                |o| o["places"][0]["title"] = json!("a".repeat(201)),
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", Some(&"a".repeat(201)), "places[0].title is longer than 200 characters")],
            ),
            (
                |o| o["places"][0]["risk"] = json!("a".repeat(1001)),
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place, "places[0].risk is longer than 1000 characters")],
            ),
            // A bad suggested comment is left out and its place kept.
            (
                |o| o["places"][0]["suggested_comment"]["line"] = json!(48),
                |o| {
                    o["places"][0].as_object_mut().unwrap().remove("suggested_comment");
                },
                vec![left_out("suggested comment", "places[0].suggested_comment", place,
                    "its line 48 is outside the place's lines 41–47")],
            ),
            (
                |o| o["places"][0]["suggested_comment"]["body"] = json!(" \n "),
                |o| {
                    o["places"][0].as_object_mut().unwrap().remove("suggested_comment");
                },
                vec![left_out("suggested comment", "places[0].suggested_comment", place,
                    "places[0].suggested_comment.body is blank")],
            ),
            (
                |o| o["places"][0]["suggested_comment"] = json!({"text": "Why?"}),
                |o| {
                    o["places"][0].as_object_mut().unwrap().remove("suggested_comment");
                },
                vec![left_out("suggested comment", "places[0].suggested_comment", place,
                    "places[0].suggested_comment lacks body")],
            ),
            // The suggestion is checked against the lines the trim keeps.
            (
                |o| {
                    o["places"][0]["start_line"] = json!(15);
                    o["places"][0]["suggested_comment"]["line"] = json!(44);
                },
                |o| {
                    o["places"][0]["start_line"] = json!(15);
                    o["places"][0]["end_line"] = json!(17);
                    o["places"][0].as_object_mut().unwrap().remove("suggested_comment");
                },
                vec![
                    problem("trimmed", "place", "places[0]", place,
                        "its lines 15–47 span 2 changes in the diff (10–17 and 41–47), so the walkthrough shows 15–17".into()),
                    left_out("suggested comment", "places[0].suggested_comment", place,
                        "its line 44 is outside the place's lines 15–17"),
                ],
            ),
            (
                |o| {
                    o["places"][0].as_object_mut().unwrap().remove("check");
                },
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place, "it needs does, risk, and check, or a reason")],
            ),
            (
                |o| o["places"][0]["evidence"]["kind"] = json!("guessed"),
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place,
                    r#"places[0].evidence.kind is "guessed", not one of ["ran","read","searched"]"#)],
            ),
            (
                |o| o["places"][0]["start_line"] = json!("41"),
                |o| o["places"] = json!([]),
                vec![left_out("place", "places[0]", place, "places[0].start_line is not of type integer")],
            ),
            (
                |o| o["flow"]["calls"][0]["status"] = json!("moved"),
                |o| o["flow"] = Value::Null,
                vec![left_out("call diagram", "flow", Some("Paging an export"),
                    r#"flow.calls[0].status is "moved", not one of ["same","added","removed","changed"]"#)],
            ),
            (
                |o| o["flow"] = json!([o["flow"], o["flow"]]),
                |o| o["flow"] = Value::Null,
                vec![left_out("call diagram", "flow", None, "flow is not of type null or object")],
            ),
            (
                |o| o["checked"] = json!([3, "Ran TestPage at head and base."]),
                |_| {},
                vec![left_out("checked line", "checked[0]", None, "checked[0] is not of type string")],
            ),
            (
                |o| {
                    o["before_after"][0].as_object_mut().unwrap().remove("after");
                },
                |o| o["before_after"] = json!([]),
                vec![left_out("before-and-after row", "before_after[0]", Some("API callers"), "before_after[0] lacks after")],
            ),
        ];
        for (n, (change, keep, problems)) in cases.into_iter().enumerate() {
            let (mut written, mut kept) = (overview(), overview());
            change(&mut written);
            keep(&mut kept);
            assert_eq!(
                check_overview(written, PATCH, None),
                Ok((kept, problems)),
                "case {n}"
            );
        }
    }

    /// overview() with every optional part that runs before them lack: before and now with the code
    /// line, undo and can_break, gaps with how to check them, and stack labels in two areas.
    fn with_extras() -> Value {
        let mut o = overview();
        o["before"] = json!("Before this PR, an export of 40,000 runs stopped at the first 100.");
        o["now"] = json!("Now it pages through all 40,000, 500 at a time.");
        o["code_line"] = json!("`Page` in `api/runs.go` takes a cursor.");
        o["undo"] = json!({"level": "easy", "reason": "A revert restores List; no data changes."});
        o["can_break"] = json!("Callers of `GET /v1/runs` only.");
        o["not_checked"] = json!([
            "The query plan: the sandbox has no database.",
            {"gap": "Exports over 100,000 runs.", "how": "Run `export --project big` against staging."}
        ]);
        o["stack_labels"] = json!([
            {"pr": 11, "label": "Add the cursor type", "area": "API"},
            {"pr": 12, "label": "Page the runs list", "area": "Storage"},
            {"pr": 13, "label": "Use it in exports"}
        ]);
        o
    }

    #[test]
    fn the_optional_parts_keep_their_rules_each_alone() {
        assert_eq!(
            check_overview(with_extras(), PATCH, None),
            Ok((with_extras(), vec![]))
        );
        type Change = fn(&mut Value);
        // Each case: what the run wrote differently from with_extras(), what Whooper keeps instead, and why.
        let cases: Vec<(Change, Change, Vec<Value>)> = vec![
            (
                |o| o["now"] = json!(""),
                |o| {
                    for key in ["before", "now", "code_line"] {
                        o.as_object_mut().unwrap().remove(key);
                    }
                },
                vec![
                    left_out(
                        "now paragraph",
                        "now",
                        None,
                        "now is shorter than 1 characters",
                    ),
                    left_out(
                        "before paragraph",
                        "before",
                        None,
                        "it needs now too, as the page shows the two together",
                    ),
                    left_out(
                        "In the code line",
                        "code_line",
                        None,
                        "it goes under before and now, which the overview lacks",
                    ),
                ],
            ),
            (
                |o| {
                    o.as_object_mut().unwrap().remove("before");
                    o.as_object_mut().unwrap().remove("code_line");
                },
                |o| {
                    for key in ["before", "now", "code_line"] {
                        o.as_object_mut().unwrap().remove(key);
                    }
                },
                vec![left_out(
                    "now paragraph",
                    "now",
                    None,
                    "it needs before too, as the page shows the two together",
                )],
            ),
            (
                |o| o["undo"]["level"] = json!("trivial"),
                |o| {
                    o.as_object_mut().unwrap().remove("undo");
                },
                vec![left_out(
                    "undo line",
                    "undo",
                    None,
                    r#"undo.level is "trivial", not one of ["easy","moderate","hard"]"#,
                )],
            ),
            (
                |o| o["can_break"] = json!(["callers"]),
                |o| {
                    o.as_object_mut().unwrap().remove("can_break");
                },
                vec![left_out(
                    "can-break line",
                    "can_break",
                    None,
                    "can_break is not of type string",
                )],
            ),
            (
                |o| o["not_checked"][1] = json!({"gap": "Exports over 100,000 runs."}),
                |o| {
                    o["not_checked"].as_array_mut().unwrap().remove(1);
                },
                vec![left_out(
                    "not-checked line",
                    "not_checked[1]",
                    None,
                    "not_checked[1] lacks how",
                )],
            ),
            (
                |o| o["stack_labels"][2] = json!({"pr": 11, "label": "Again"}),
                |o| {
                    o["stack_labels"].as_array_mut().unwrap().remove(2);
                },
                vec![left_out(
                    "stack label",
                    "stack_labels[2]",
                    Some("Again"),
                    "an earlier label names #11 too",
                )],
            ),
            (
                |o| o["stack_labels"][0]["area"] = json!(""),
                |o| {
                    o["stack_labels"].as_array_mut().unwrap().remove(0);
                },
                vec![left_out(
                    "stack label",
                    "stack_labels[0]",
                    Some("Add the cursor type"),
                    "stack_labels[0].area is shorter than 1 characters",
                )],
            ),
            (
                |o| {
                    o["stack_labels"][2]["area"] = json!("Pages");
                    o["stack_labels"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"pr": 14, "label": "Docs", "area": "Docs"}));
                },
                |o| {
                    o["stack_labels"] = json!([
                        {"pr": 11, "label": "Add the cursor type"},
                        {"pr": 12, "label": "Page the runs list"},
                        {"pr": 13, "label": "Use it in exports"},
                        {"pr": 14, "label": "Docs"}
                    ]);
                },
                vec![left_out(
                    "stack areas",
                    "stack_labels",
                    None,
                    "the labels name 4 areas, more than the 3 the stack map has columns for, so it shows one chain",
                )],
            ),
            (
                |o| o["stack_labels"] = json!({"pr": 11}),
                |o| {
                    o.as_object_mut().unwrap().remove("stack_labels");
                },
                vec![left_out(
                    "stack labels",
                    "stack_labels",
                    None,
                    "stack_labels is not of type array",
                )],
            ),
        ];
        for (n, (change, keep, problems)) in cases.into_iter().enumerate() {
            let (mut written, mut kept) = (with_extras(), with_extras());
            change(&mut written);
            keep(&mut kept);
            assert_eq!(
                check_overview(written, PATCH, None),
                Ok((kept, problems)),
                "case {n}"
            );
        }
    }

    /// The explainer keeps each part that fits: a glossary term goes alone when it breaks a rule,
    /// repeats an earlier term in another case, or comes past the eighth; a decision or code link goes
    /// alone when it breaks a rule or comes past the list's cap; why, a bad what, and now without before
    /// go alone; and all of it goes with neither point nor what.
    #[test]
    fn the_explainers_parts_are_left_out_one_by_one() {
        let term = |term: &str| json!({"term": term, "definition": format!("What {term} is.")});
        let decision = |choice: &str| json!({"choice": choice, "alternative": "A new table.", "tradeoff": "Fewer joins, wider rows."});
        let explainer = || {
            json!({
                "point": "Lets a researcher keep the runs list's filters between visits.",
                "why": "A researcher comparing two model runs reopens the same filters each morning.",
                "what": "Lets a user save the filters of the runs list as a saved view, a named set of filters.",
                "before": "Before this PR, closing the tab lost six filters.",
                "now": "Now a saved view named Nightly brings all six back.",
                "how": "`SaveView` in `api/views.go` writes the filters as one row.",
                "code": [{"name": "SaveView", "path": "api/views.go", "line": 12}],
                "decisions": [
                    decision("Stores the filters as one JSON column."),
                    {"choice": "Saves views per user.", "alternative": "Per project.",
                     "tradeoff": "No sharing yet.", "inferred": true, "path": "api/views.go", "line": 20}
                ],
                "how_it_fits": "The bottom PR of three: storage only.",
                "glossary": [term("saved view"), term("Case")]
            })
        };
        let with = |e: Value| {
            let mut o = overview();
            o["explainer"] = e;
            o
        };
        assert_eq!(
            check_overview(with(explainer()), PATCH, None),
            Ok((with(explainer()), vec![]))
        );
        let mut written = explainer();
        written["why"] = json!("");
        written["extra"] = json!("x");
        written.as_object_mut().unwrap().remove("before");
        written["code"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "List", "path": "api/views.go"}));
        let decisions = written["decisions"].as_array_mut().unwrap();
        decisions.push(json!({"choice": "No alternative."}));
        for i in 0..4 {
            decisions.push(decision(&format!("d{i}")));
        }
        let list = written["glossary"].as_array_mut().unwrap();
        list.push(term("Saved View"));
        list.push(json!({"term": "Keeper"}));
        for i in 0..8 {
            list.push(term(&format!("t{i}")));
        }
        let mut kept = explainer();
        for key in ["why", "before", "now"] {
            kept.as_object_mut().unwrap().remove(key);
        }
        let decisions = kept["decisions"].as_array_mut().unwrap();
        for i in 0..3 {
            decisions.push(decision(&format!("d{i}")));
        }
        let list = kept["glossary"].as_array_mut().unwrap();
        for i in 0..6 {
            list.push(term(&format!("t{i}")));
        }
        assert_eq!(
            check_overview(with(written), PATCH, None),
            Ok((
                with(kept),
                vec![
                    left_out(
                        "explainer part",
                        "explainer.extra",
                        None,
                        "explainer has unexpected extra"
                    ),
                    left_out(
                        "why paragraph",
                        "explainer.why",
                        None,
                        "explainer.why is shorter than 1 characters"
                    ),
                    left_out(
                        "now paragraph",
                        "explainer.now",
                        None,
                        "it needs before too, as the section shows the two together"
                    ),
                    left_out(
                        "code link",
                        "explainer.code[1]",
                        Some("List"),
                        "explainer.code[1] lacks line"
                    ),
                    left_out(
                        "decision",
                        "explainer.decisions[2]",
                        Some("No alternative."),
                        "explainer.decisions[2] lacks alternative, tradeoff"
                    ),
                    left_out(
                        "decision",
                        "explainer.decisions[6]",
                        Some("d3"),
                        "the section shows at most 5 decisions"
                    ),
                    left_out(
                        "glossary term",
                        "explainer.glossary[2]",
                        Some("Saved View"),
                        "an earlier term names it too"
                    ),
                    left_out(
                        "glossary term",
                        "explainer.glossary[3]",
                        Some("Keeper"),
                        "explainer.glossary[3] lacks definition"
                    ),
                    left_out(
                        "glossary term",
                        "explainer.glossary[10]",
                        Some("t6"),
                        "the section shows at most 8 terms"
                    ),
                    left_out(
                        "glossary term",
                        "explainer.glossary[11]",
                        Some("t7"),
                        "the section shows at most 8 terms"
                    ),
                ]
            ))
        );
        // A what that breaks a rule goes alone while the point stands, and an older explainer
        // with what and no point still fits.
        let mut bad_what = explainer();
        bad_what["what"] = json!(3);
        let mut no_what = explainer();
        no_what.as_object_mut().unwrap().remove("what");
        let (kept, problems) = check_overview(with(bad_what), PATCH, None).unwrap();
        assert_eq!(kept, with(no_what));
        assert_eq!(problems.len(), 1, "{problems:?}");
        let old = json!({"what": "Lets a user save filters.", "glossary": [term("saved view")]});
        assert_eq!(
            check_overview(with(old.clone()), PATCH, None),
            Ok((with(old), vec![]))
        );
        let mut neither = explainer();
        neither.as_object_mut().unwrap().remove("what");
        neither["point"] = json!("");
        assert_eq!(
            check_overview(with(neither), PATCH, None),
            Ok((
                overview(),
                vec![
                    left_out(
                        "point line",
                        "explainer.point",
                        None,
                        "explainer.point is shorter than 1 characters"
                    ),
                    left_out(
                        "explainer",
                        "explainer",
                        None,
                        "explainer lacks point and what"
                    )
                ]
            ))
        );
        assert_eq!(
            check_overview(with(json!("text")), PATCH, None),
            Ok((
                overview(),
                vec![left_out(
                    "explainer",
                    "explainer",
                    None,
                    "explainer is not of type object"
                )]
            ))
        );
    }

    /// A follow-up's follow_up keeps each comment that fits and names one of the comments it checks
    /// once; the rest go one by one, and all of it goes for a review that is no follow-up or when its
    /// summary does not fit.
    #[test]
    fn a_follow_ups_comments_are_left_out_one_by_one() {
        let ids: HashSet<String> = ["c1".to_string(), "c2".to_string()].into();
        let entry = |id: &str, status: &str| json!({"id": id, "summary": "Why 15", "status": status, "evidence": "`a.txt:21` explains it."});
        let with = |follow_up: Value| {
            let mut o = overview();
            o["follow_up"] = follow_up;
            o
        };
        let written = with(json!({"summary": "Fixed one.", "comments": [
            entry("c1", "fixed"), entry("c3", "open"), entry("c1", "open"), entry("c2", "unsure"), entry("c2", "answered")]}));
        let (kept, problems) = check_overview(written, PATCH, Some(&ids)).unwrap();
        assert_eq!(
            kept["follow_up"]["comments"],
            json!([entry("c1", "fixed"), entry("c2", "answered")])
        );
        let reasons: Vec<(&str, &str)> = problems
            .iter()
            .map(|p| (p["at"].as_str().unwrap(), p["reason"].as_str().unwrap()))
            .collect();
        assert_eq!(reasons.len(), 3, "{reasons:?}");

        // A fix or answer that doesn't hold keeps its entry with the problem that says why, and loses
        // it without one; an older run's statuses still read.
        let mut wrong_fix = entry("c1", "fixed_incorrectly");
        wrong_fix["problem"] = json!("`a.txt:21` still says 15.");
        let written = with(
            json!({"summary": "s", "comments": [wrong_fix.clone(), entry("c2", "answer_wrong")]}),
        );
        let (kept, problems) = check_overview(written, PATCH, Some(&ids)).unwrap();
        assert_eq!(kept["follow_up"]["comments"], json!([wrong_fix]));
        assert_eq!(
            problems[0]["reason"],
            "c2 is answer_wrong but says no problem"
        );
        assert_eq!(
            reasons[0],
            ("follow_up.comments[1]", "the facts list no comment c3")
        );
        assert_eq!(
            reasons[1],
            ("follow_up.comments[2]", "an earlier entry names c1 too")
        );
        assert_eq!(reasons[2].0, "follow_up.comments[3]");

        // The review message m may ask nothing (no_ask); a comment may not, and m counts only when
        // the follow-up checks it.
        let with_m: HashSet<String> = ["c1".to_string(), "m".to_string()].into();
        let written = with(
            json!({"summary": "s", "comments": [entry("m", "no_ask"), entry("c1", "no_ask")]}),
        );
        let (kept, problems) = check_overview(written.clone(), PATCH, Some(&with_m)).unwrap();
        assert_eq!(kept["follow_up"]["comments"], json!([entry("m", "no_ask")]));
        assert_eq!(
            problems[0]["reason"],
            "c1 is no_ask, which only a review message, such as r1-m, may be"
        );
        let (kept, _) = check_overview(written, PATCH, Some(&ids)).unwrap();
        assert_eq!(kept["follow_up"]["comments"], json!([]));
        // A comment may be wrong itself (doesnt_hold), and Whooper retracts it; a message may not.
        let written = with(
            json!({"summary": "s", "comments": [entry("m", "doesnt_hold"), entry("c1", "doesnt_hold")]}),
        );
        let (kept, problems) = check_overview(written, PATCH, Some(&with_m)).unwrap();
        assert_eq!(
            kept["follow_up"]["comments"],
            json!([entry("c1", "doesnt_hold")])
        );
        assert_eq!(
            problems[0]["reason"],
            "m is doesnt_hold, which only a comment, such as r1-c2, may be"
        );

        let whole = json!({"summary": "Fixed one.", "comments": [entry("c1", "fixed")]});
        let (kept, problems) = check_overview(with(whole.clone()), PATCH, None).unwrap();
        assert_eq!(kept, overview());
        assert_eq!(
            problems,
            vec![left_out(
                "follow-up",
                "follow_up",
                None,
                "the review is no follow-up, so it has no comments to account for"
            )]
        );
        let (kept, problems) =
            check_overview(with(json!({"comments": []})), PATCH, Some(&ids)).unwrap();
        assert_eq!(kept, overview());
        assert_eq!(problems[0]["reason"], "follow_up lacks summary");
        assert_eq!(
            check_overview(with(whole.clone()), PATCH, Some(&ids)),
            Ok((with(whole), vec![]))
        );
    }

    #[test]
    fn only_a_broken_top_level_drops_the_whole_overview() {
        type Change = fn(&mut Value);
        let cases: Vec<(Change, &str)> = vec![
            (
                |o| {
                    o.as_object_mut().unwrap().remove("not_checked");
                },
                "overview lacks not_checked",
            ),
            (
                |o| o["summary"] = json!(3),
                "overview.summary is not of type string",
            ),
            (
                |o| o["places"] = json!({}),
                "overview.places is not of type array",
            ),
            (|o| o["extra"] = json!(1), "overview has unexpected extra"),
            (|o| *o = json!([]), "overview is not of type object"),
        ];
        for (change, reason) in cases {
            let mut value = overview();
            change(&mut value);
            assert_eq!(check_overview(value, PATCH, None), Err(reason.to_string()));
        }
    }

    type Shown = (String, Option<String>, Vec<(i64, i64)>, Vec<i64>, Vec<i64>);

    fn shown(patch: &str) -> Vec<Shown> {
        diff_files(patch)
            .into_iter()
            .map(|f| {
                (
                    f.path,
                    f.old,
                    f.spans,
                    f.added.into_iter().collect(),
                    f.removed.into_iter().collect(),
                )
            })
            .collect()
    }

    fn file(
        path: &str,
        old: Option<&str>,
        spans: &[(i64, i64)],
        added: &[i64],
        removed: &[i64],
    ) -> Shown {
        (
            path.into(),
            old.map(String::from),
            spans.to_vec(),
            added.to_vec(),
            removed.to_vec(),
        )
    }

    #[test]
    fn diff_files_name_each_file_and_its_hunks_as_the_page_does() {
        // Each file by its path in the head, or a deleted file's at the merge base, with its path at the
        // merge base, each hunk's first and last line, and the lines the patch adds and removes. The
        // binary file and the pure rename show no lines.
        assert_eq!(
            shown(PATCH),
            vec![
                file(
                    "api/runs.go",
                    Some("api/runs.go"),
                    &[(10, 17), (41, 47)],
                    &[13, 14, 44],
                    &[13]
                ),
                file("api/cursor.go", None, &[(1, 3)], &[1, 2, 3], &[]),
                file("api/old.go", Some("api/old.go"), &[(1, 2)], &[], &[1, 2]),
                file("web/logo.png", Some("web/logo.png"), &[], &[], &[]),
                file("docs/b.md", Some("docs/a.md"), &[], &[], &[]),
                file("docs/café.md", Some("docs/café.md"), &[(1, 1)], &[1], &[1]),
                file(
                    "docs/read me.md",
                    Some("docs/read me.md"),
                    &[(3, 3)],
                    &[3],
                    &[]
                ),
            ]
        );
        // A form feed in a line of code ends no line, and "\ No newline at end of file" is none of the
        // file's.
        let patch = "diff --git a/x.py b/x.py\n--- a/x.py\n+++ b/x.py\n@@ -1,3 +1,3 @@\n a\n-b\x0cc\n+b\n d\n\\ No newline at end of file\n";
        assert_eq!(
            shown(patch),
            vec![file("x.py", Some("x.py"), &[(1, 3)], &[2], &[2])]
        );
    }

    #[test]
    fn a_rebase_that_moves_the_prs_lines_keeps_its_own_change_and_maps_each_hunk_line() {
        // The base gained 10 lines above the PR's change: other hunk numbers, function context, and
        // blob names, but the same files and lines.
        let before = "diff --git a/a.go b/a.go\nindex 1111111..2222222 100644\n--- a/a.go\n+++ b/a.go\n@@ -3,4 +3,5 @@ func A()\n x\n y\n+z\n w\n-v\n+u\n";
        let after = "diff --git a/a.go b/a.go\nindex 3333333..4444444 100644\n--- a/a.go\n+++ b/a.go\n@@ -13,4 +13,5 @@ func B()\n x\n y\n+z\n w\n-v\n+u\n";
        assert_eq!(context_changed_hunks(before, after), Some(vec![]));
        let (old, new) = (diff_files(before), diff_files(after));
        assert_eq!(remap_line(&old, &new, "a.go", "RIGHT", 5), Some(15));
        assert_eq!(remap_line(&old, &new, "a.go", "LEFT", 6), Some(16));
        // Outside every hunk, only the files could place the line.
        assert_eq!(remap_line(&old, &new, "a.go", "RIGHT", 40), None);
        // One changed character or a mode is another change; a changed line around the change names
        // its hunk.
        for other in [
            after.replace("+u\n", "+U\n"),
            after.replace(
                "index 3333333..4444444 100644\n",
                "old mode 100644\nnew mode 100755\nindex 3333333..4444444\n",
            ),
        ] {
            assert_eq!(context_changed_hunks(before, &other), None, "{other}");
        }
        assert_eq!(
            context_changed_hunks(before, &after.replace(" w\n", " W\n")),
            Some(vec![("a.go".to_string(), 0)])
        );
        // A binary file's only sign of its content is its index line.
        let binary = |index: &str| {
            format!(
                "diff --git a/l.png b/l.png\nindex {index} 100644\nBinary files a/l.png and b/l.png differ\n"
            )
        };
        assert_eq!(
            context_changed_hunks(&binary("1111111..2222222"), &binary("1111111..3333333")),
            None
        );
    }

    #[test]
    fn files_named_keeps_the_parts_of_the_files_named_by_either_path() {
        let part = |from: &str| {
            let start = PATCH.find(from).unwrap();
            let end = PATCH[start + 1..]
                .find("diff --git ")
                .map_or(PATCH.len(), |i| start + 1 + i);
            &PATCH[start..end]
        };
        let named =
            |paths: &[&str]| files_named(PATCH, &paths.iter().map(|p| p.to_string()).collect());
        assert_eq!(named(&["docs/a.md"]), part("diff --git a/docs/a.md"));
        assert_eq!(named(&["docs/b.md"]), part("diff --git a/docs/a.md"));
        assert_eq!(
            named(&["api/old.go", "docs/café.md"]),
            format!(
                "{}{}",
                part("diff --git a/api/old.go"),
                part("diff --git \"a/docs/caf")
            )
        );
        assert_eq!(named(&["api/other.go"]), "");
    }

    #[test]
    fn read_overview_keeps_what_fits_and_says_why_it_drops_the_rest() {
        let run = tempfile::tempdir().unwrap();
        let file = run.path().join("overview.json");
        assert_eq!(read_overview(run.path(), PATCH), Overview::Missing);
        fs::write(&file, overview().to_string()).unwrap();
        let kept = Overview::Kept {
            overview: overview(),
            problems: vec![],
        };
        assert_eq!(read_overview(run.path(), PATCH), kept);
        fs::write(&file, r#"{"summary": "Pages GET"#).unwrap();
        let Overview::Dropped { reason, written } = read_overview(run.path(), PATCH) else {
            panic!("kept an overview that is not JSON")
        };
        assert!(
            reason.starts_with("overview.json is not JSON: "),
            "{reason}"
        );
        assert_eq!(written, json!(r#"{"summary": "Pages GET"#));
        fs::write(&file, b"\xff\xfe{}").unwrap();
        assert_eq!(
            read_overview(run.path(), PATCH),
            Overview::Dropped {
                reason: "overview.json cannot be read: it is not UTF-8".into(),
                written: Value::Null
            }
        );
        // Without overview.json, an older review's overview.invalid.json is checked again: one whose
        // only fault was a place across two hunks keeps the rest, and one that was not JSON stays
        // dropped for the reason it gave.
        fs::remove_file(&file).unwrap();
        let mut across = overview();
        across["places"][0]["start_line"] = json!(15);
        across["places"][0]
            .as_object_mut()
            .unwrap()
            .remove("suggested_comment");
        let aside = run.path().join("overview.invalid.json");
        fs::write(
            &aside,
            json!({"reason": "overview.places[0] ... is not inside one hunk of the diff", "overview": across})
                .to_string(),
        )
        .unwrap();
        let Overview::Kept {
            overview: shown,
            problems,
        } = read_overview(run.path(), PATCH)
        else {
            panic!("dropped an overview with one bad place")
        };
        assert_eq!(
            (
                &shown["places"][0]["start_line"],
                &shown["places"][0]["end_line"]
            ),
            (&json!(15), &json!(17))
        );
        assert_eq!(problems.len(), 1);
        fs::write(
            &aside,
            json!({"reason": "overview.json is not JSON: EOF", "overview": "{\"summary"})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            read_overview(run.path(), PATCH),
            Overview::Dropped {
                reason: "overview.json is not JSON: EOF".into(),
                written: json!("{\"summary")
            }
        );
    }

    fn commits(list: &[(&[&str], usize)]) -> Vec<HashSet<String>> {
        list.iter()
            .flat_map(|(files, n)| {
                std::iter::repeat_n(files.iter().map(|f| f.to_string()).collect(), *n)
            })
            .collect()
    }

    fn set(files: &[&str]) -> HashSet<String> {
        files.iter().map(|f| f.to_string()).collect()
    }

    #[test]
    fn a_file_co_changes_from_60_percent_of_a_pr_files_commits_and_3_commits() {
        // p changed in 3 of x's 5 commits, 60%; in 3 of 6, in both of y's 2, or as one of the PR's
        // files, it does not count.
        assert_eq!(
            co_change(&commits(&[(&["x", "p"], 3), (&["x"], 2)]), &set(&["x"])),
            json!([{"path": "p", "partner": "x", "ratio": 0.6, "commits": 3}])
        );
        assert_eq!(
            co_change(&commits(&[(&["x", "p"], 3), (&["x"], 3)]), &set(&["x"])),
            json!([])
        );
        assert_eq!(
            co_change(&commits(&[(&["y", "p"], 2)]), &set(&["y"])),
            json!([])
        );
        assert_eq!(
            co_change(&commits(&[(&["x", "p"], 3)]), &set(&["x", "p"])),
            json!([])
        );
    }

    #[test]
    fn co_change_lists_at_most_5_files_highest_ratio_first_each_with_its_closest_pr_file() {
        let list = commits(&[
            (&["app", "c1", "c2", "c3", "d1", "d2"], 3),
            (&["app", "c1", "c2"], 1),
            (&["app", "c1"], 1),
            (&["lib", "d1", "e1"], 3),
            (&["lib", "d1"], 1),
        ]);
        // d1 changed in 3 of app's 5 commits but in all 4 of lib's, so it counts once, with lib. d2 ties
        // c3 at 3 of app's 5 commits, and comes sixth by its path.
        assert_eq!(
            co_change(&list, &set(&["app", "lib"])),
            json!([
                {"path": "c1", "partner": "app", "ratio": 1.0, "commits": 5},
                {"path": "d1", "partner": "lib", "ratio": 1.0, "commits": 4},
                {"path": "c2", "partner": "app", "ratio": 0.8, "commits": 4},
                {"path": "e1", "partner": "lib", "ratio": 0.75, "commits": 3},
                {"path": "c3", "partner": "app", "ratio": 0.6, "commits": 3},
            ])
        );
    }

    #[test]
    fn a_problem_says_what_whooper_did_to_it_in_plain_english() {
        let problem = |action: &str| {
            json!({"action": action, "item": "layer range", "at": "layers[1].ranges[0]", "title": "Client",
                   "reason": "it names src/other.rs, which the diff does not change"})
        };
        let words = "layers[1].ranges[0] (layer range “Client”): it names src/other.rs, which the diff does not change.";
        assert_eq!(
            problem_words(&problem("left out")),
            format!("{words} Whooper left it out.")
        );
        assert_eq!(
            problem_words(&problem("trimmed")),
            format!("{words} Whooper trimmed it.")
        );
    }
}
