//! A review's several sessions of one agent ([review] sessions), merged by code, without a model
//! judging them: running the same model twice catches the findings a single bad session leaks, where a
//! model that chairs both results did worse.
//!
//! Each session reviews in its own folder of the run directory, sessions/<n>/, with its own worktrees
//! (src/review.rs). Once they end, merge reads each session's findings.json and writes the review's:
//!
//! - Two findings of different sessions are the same comment when they sit on the same path and side,
//!   at lines at most NEAR apart, with the same kind; or at most NEARBY apart, whatever their kind, when
//!   their titles share words (similar_titles); or within NEARBY when a short run on the cheap model
//!   judged them the same (near_pairs lists those the review asks about, src/review.rs). Sessions often
//!   word one problem with another kind or anchor it a few lines away, and of the duplicates in two
//!   weeks of reviews, the first rule alone merged none of those. The comment keeps the wording of the
//!   session the page shows (shown), else of the lowest-numbered session that found it, and
//!   sessions.json says which sessions found it, which the page shows as "found by both" or "found by
//!   1 of 2".
//! - A finding one session reported and another left out in its dropped list at the same place (path,
//!   side, lines at most NEAR apart; a dropped candidate has no kind) is disputed, and a check session
//!   (src/review.rs) runs a probe for that one claim and answers valid or invalid (settle). The
//!   reporting session's own overview settles nothing, even a place it marks ran: that label is the
//!   session's own word, and a bad session can claim it. A finding found invalid moves to the dropped
//!   list, so it starts left out; one found valid, or whose check could not tell, stays in.
//! - The verdict is look_first when any session says so, with the reason of the session shown.
//! - The session shown, whose overview, walkthrough, and examples the review's top level holds, is the
//!   one that said look_first, or when all agree, the one with the most findings; ties go to the
//!   lowest number.
//!
//! A review with one session has no sessions/ folder and no sessions.json, and reads as before.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::fsx::{self, Result};

/// The folder of a run directory that holds each session's own folder, and each check's.
pub const DIR: &str = "sessions";
/// The file in the run directory that says how the sessions merged.
pub const RECORD: &str = "sessions.json";
/// How many lines apart two findings at the same place may sit and still be the same comment.
pub const NEAR: i64 = 3;
/// How many lines apart two findings may sit and still be the same comment when their titles share
/// words, or a judge says so: duplicates sat up to 11 lines apart, as when one session anchored a
/// comment on a function's first line and another on the line it names.
pub const NEARBY: i64 = 12;
/// The share of the shorter title's words, and how many words at least, two titles share to name one
/// problem (similar_titles). In two weeks of two-session reviews, the duplicates' titles shared 0.33 to
/// 0.88 of their words, 3 or more, and different comments a few lines apart 0.12 at most. The floor of
/// 3 words keeps apart two comments about one function whose titles share only its names; the judge
/// still sees those pairs.
const SHARED: f64 = 0.3;
const SHARED_WORDS: usize = 3;
/// Words too common to tell two titles apart.
const COMMON: [&str; 46] = [
    "the", "and", "but", "are", "was", "for", "with", "its", "this", "that", "these", "those",
    "from", "into", "once", "now", "when", "while", "not", "only", "same", "than", "then", "there",
    "their", "they", "you", "your", "our", "can", "could", "would", "should", "does", "has",
    "have", "had", "all", "any", "out", "who", "what", "which", "why", "how", "too",
];
/// The most characters a dropped comment's body takes (schemas/findings.json).
const BODY_CHARS: usize = 3000;

/// Session n's folder in run.
pub fn dir(run: &Path, n: usize) -> PathBuf {
    run.join(DIR).join(n.to_string())
}

/// The folder in run of the check of a disputed finding, by its number from 1.
pub fn check_dir(run: &Path, n: usize) -> PathBuf {
    run.join(DIR).join(format!("check-{n}"))
}

/// What one session left: its findings.json once it fit the schema, and why it failed.
pub struct Session {
    pub n: usize,
    pub result: Option<Value>,
    pub failure: Option<String>,
}

/// A disputed finding a check session settles: the finding as the review's findings.json holds it, and
/// the candidate another session left out at its place.
#[derive(Clone, Debug)]
pub struct Dispute {
    pub finding: Value,
    pub found_by: usize,
    pub drop: Value,
    pub dropped_by: usize,
}

/// The merged review: its findings.json, its sessions.json, and the disputes a check must settle.
pub struct Merged {
    pub result: Value,
    pub record: Value,
    pub shown: usize,
    pub checks: Vec<Dispute>,
}

/// What a check session found of a disputed finding: whether it holds, or None when the check could
/// not tell, and its evidence in its own words.
pub struct Check {
    pub valid: Option<bool>,
    pub evidence: String,
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

/// Whether a and b, each a finding or a dropped candidate, sit at the same place: path and side, and
/// lines at most NEAR apart. A candidate without a line sits at none.
pub fn same_place(a: &Value, b: &Value) -> bool {
    a["path"] == b["path"]
        && a["side"] == b["side"]
        && match (a["line"].as_i64(), b["line"].as_i64()) {
            (Some(x), Some(y)) => (x - y).abs() <= NEAR,
            _ => false,
        }
}

/// Whether a and b sit on the same path and side at lines at most NEARBY apart.
fn nearby(a: &Value, b: &Value) -> bool {
    a["path"] == b["path"]
        && a["side"] == b["side"]
        && match (a["line"].as_i64(), b["line"].as_i64()) {
            (Some(x), Some(y)) => (x - y).abs() <= NEARBY,
            _ => false,
        }
}

/// The words of a title that can tell it apart: lowercase, from a letter or _, 3 characters or more,
/// and not COMMON. "The `avg_tokens` skips trials" has avg_tokens, skips, and trials.
fn title_words(title: &str) -> std::collections::BTreeSet<String> {
    title
        .to_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| {
            w.len() >= 3
                && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && !COMMON.contains(w)
        })
        .map(String::from)
        .collect()
}

/// Whether the titles of findings a and b share at least SHARED of the shorter's words, and at least
/// SHARED_WORDS: "Selected row is marked only by color once the checkbox is hidden" and "The
/// selected row is now marked by color alone" share 4 of the second's 5.
fn similar_titles(a: &Value, b: &Value) -> bool {
    let (x, y) = (
        title_words(a["title"].as_str().unwrap_or_default()),
        title_words(b["title"].as_str().unwrap_or_default()),
    );
    let shared = x.intersection(&y).count();
    shared >= SHARED_WORDS && shared as f64 >= SHARED * x.len().min(y.len()) as f64
}

/// A test of whether a finding belongs to a group, given the group's finding and the finding.
type Matches<'a> = dyn Fn(&Value, &Value) -> bool + 'a;

/// Whether findings a and b are one comment for certain: the same place and the same kind.
fn exact(a: &Value, b: &Value) -> bool {
    same_place(a, b) && a["kind"] == b["kind"]
}

/// Whether findings a and b are the same comment by code alone, when the model gave no answer: exact,
/// or nearby with titles that share words.
pub fn same_finding(a: &Value, b: &Value) -> bool {
    exact(a, b) || nearby(a, b) && similar_titles(a, b)
}

/// The pairs of findings of different sessions, each with its session's prefixed ID, that sit nearby
/// and aren't exact: the review asks the cheap model which of them are the same comment, and merge
/// takes its answer. Titles that share words often name one function's two problems, so only the
/// model decides those too.
pub fn near_pairs(sessions: &[Session]) -> Vec<(Value, Value)> {
    let found: Vec<(usize, Value)> = sessions
        .iter()
        .filter_map(|s| Some((s.n, s.result.as_ref()?)))
        .filter(|(_, r)| r["status"] == "reviewed")
        .flat_map(|(n, r)| list(r, "findings").map(move |f| (n, prefixed(f, n))))
        .collect();
    let mut pairs = vec![];
    for (i, (n, a)) in found.iter().enumerate() {
        for (m, b) in &found[i + 1..] {
            if n != m && nearby(a, b) && !exact(a, b) {
                pairs.push((a.clone(), b.clone()));
            }
        }
    }
    pairs
}

/// item with its ID prefixed by its session's, s<n>-, so the IDs of different sessions stay apart.
fn prefixed(item: &Value, n: usize) -> Value {
    let mut item = item.clone();
    let id = item["id"].as_str().unwrap_or_default().to_string();
    item["id"] = json!(format!("s{n}-{id}"));
    item
}

/// How each session ended, for sessions.json.
fn summaries(sessions: &[Session]) -> Vec<Value> {
    sessions
        .iter()
        .map(|s| match &s.result {
            Some(r) => json!({
                "n": s.n,
                "status": r["status"],
                "verdict": r["approval"]["verdict"],
                "reason": r["approval"]["reason"],
                "findings": list(r, "findings").count(),
                "failure": null,
            }),
            None => json!({"n": s.n, "status": "failed", "verdict": null, "reason": null,
                           "findings": 0, "failure": s.failure}),
        })
        .collect()
}

/// Merges the sessions as the module's note says, with same the pairs of prefixed finding IDs the
/// model found to be the same comment (near_pairs), or None when it gave no answer, and the title rule
/// decides instead (same_finding); None when no session left findings that fit.
pub fn merge(same: Option<&[(String, String)]>, sessions: &[Session]) -> Option<Merged> {
    let judged = |a: &Value, b: &Value| {
        let (a, b) = (a["id"].as_str(), b["id"].as_str());
        same.into_iter().flatten().any(|(x, y)| {
            (Some(x.as_str()), Some(y.as_str())) == (a, b)
                || (Some(y.as_str()), Some(x.as_str())) == (a, b)
        })
    };
    let reviewed: Vec<&Session> = sessions
        .iter()
        .filter(|s| s.result.as_ref().is_some_and(|r| r["status"] == "reviewed"))
        .collect();
    let base_record = |shown: usize, of: usize| {
        json!({"count": sessions.len(), "of": of, "shown": shown, "sessions": summaries(sessions),
               "findings": {}, "dropped": {}})
    };
    if reviewed.is_empty() {
        // Every session that ended declined the PR: the first one's skip stands.
        let first = sessions.iter().find(|s| s.result.is_some())?;
        return Some(Merged {
            result: first.result.clone()?,
            record: base_record(first.n, 0),
            shown: first.n,
            checks: vec![],
        });
    }
    fn result(s: &Session) -> &Value {
        s.result.as_ref().unwrap_or(&Value::Null)
    }
    let look_first = |s: &&Session| result(s)["approval"]["verdict"] == "look_first";
    let candidates: Vec<&Session> = if reviewed.iter().any(look_first) {
        reviewed.iter().copied().filter(look_first).collect()
    } else {
        reviewed.clone()
    };
    let mut shown = candidates[0];
    for s in &candidates[1..] {
        if list(result(s), "findings").count() > list(result(shown), "findings").count() {
            shown = s;
        }
    }
    // The session shown first, then the rest by number: the first finding of a comment gives its words.
    let mut order = vec![shown];
    order.extend(reviewed.iter().copied().filter(|s| s.n != shown.n));

    struct Group {
        finding: Value,
        members: Vec<usize>,
    }
    let mut groups: Vec<Group> = vec![];
    for s in &order {
        // Each session's findings join the groups pass by pass, the strongest match first: at the
        // finding's place and kind, then as the model answered, or without an answer by the title
        // rule. So an exact duplicate never loses its comment to a nearby finding, whatever order
        // the session lists them in. A group takes one finding of each session.
        let mut left: Vec<Value> = list(result(s), "findings")
            .map(|f| prefixed(f, s.n))
            .collect();
        let second: &Matches<'_> = if same.is_some() {
            &judged
        } else {
            &same_finding
        };
        let passes: [&Matches<'_>; 2] = [&exact, second];
        for test in passes {
            left.retain(|f| {
                // The closest of the groups that match, so a finding near two comments joins
                // the one on its own lines.
                let matches = |g: &Group| !g.members.contains(&s.n) && test(&g.finding, f);
                let distance = |g: &Group| {
                    (g.finding["line"].as_i64().unwrap_or(0) - f["line"].as_i64().unwrap_or(0))
                        .abs()
                };
                match groups
                    .iter_mut()
                    .filter(|g| matches(g))
                    .min_by_key(|g| distance(g))
                {
                    Some(g) => {
                        g.members.push(s.n);
                        false
                    }
                    None => true,
                }
            });
        }
        groups.extend(left.into_iter().map(|finding| Group {
            finding,
            members: vec![s.n],
        }));
    }
    let mut dropped: Vec<(usize, Value, bool)> = order
        .iter()
        .flat_map(|s| {
            list(result(s), "dropped")
                .filter(|d| d.is_object())
                .map(|d| (s.n, prefixed(d, s.n), false))
                .collect::<Vec<_>>()
        })
        .collect();
    let of = reviewed.len();
    let mut record = base_record(shown.n, of);
    let mut checks = vec![];
    for g in &mut groups {
        g.members.sort();
        let id = g.finding["id"].as_str().unwrap_or_default().to_string();
        let mut entry = json!({"found_by": g.members});
        let at = order
            .iter()
            .filter(|s| !g.members.contains(&s.n))
            .find_map(|s| {
                dropped
                    .iter()
                    .position(|(n, d, used)| *n == s.n && !*used && same_place(&g.finding, d))
            });
        if let Some(at) = at {
            let (dropped_by, drop, used) = &mut dropped[at];
            *used = true;
            entry["disputed"] = json!({
                "dropped_by": *dropped_by,
                "drop_id": drop["id"],
                "drop_reason": drop["reason"],
                "check": null,
            });
            checks.push(Dispute {
                finding: g.finding.clone(),
                found_by: g.members[0],
                drop: drop.clone(),
                dropped_by: *dropped_by,
            });
        }
        record["findings"][id] = entry;
    }
    let mut merged = Map::new();
    merged.insert("status".into(), json!("reviewed"));
    merged.insert("skip_reason".into(), json!(""));
    merged.insert(
        "approval".into(),
        json!({
            "verdict": if reviewed.iter().any(look_first) { "look_first" } else { "approve_once_ci_passes" },
            "reason": result(shown)["approval"]["reason"],
        }),
    );
    merged.insert(
        "findings".into(),
        Value::Array(groups.into_iter().map(|g| g.finding).collect()),
    );
    let kept: Vec<Value> = dropped
        .into_iter()
        .filter(|(.., used)| !used)
        .map(|(_, d, _)| d)
        .collect();
    if !kept.is_empty() {
        merged.insert("dropped".into(), Value::Array(kept));
    }
    // A follow-up's replies and a carried draft's place: the first session's entry for each item.
    for (key, by) in [("thread_replies", "comment"), ("carried", "from")] {
        let mut entries: Vec<Value> = vec![];
        for s in &order {
            for e in list(result(s), key) {
                if !entries.iter().any(|k| k[by] == e[by]) {
                    entries.push(e.clone());
                }
            }
        }
        if !entries.is_empty() {
            merged.insert(key.into(), Value::Array(entries));
        }
    }
    Some(Merged {
        result: Value::Object(merged),
        record,
        shown: shown.n,
        checks,
    })
}

/// Saves what the check of the disputed finding id found: a finding found invalid leaves the findings
/// for the dropped list, with the dispute and the check's evidence as its reason, so it starts left out.
pub fn settle(merged: &mut Merged, id: &str, check: Check) {
    let Some(mut entry) = merged.record["findings"]
        .as_object_mut()
        .and_then(|f| f.remove(id))
    else {
        return;
    };
    entry["disputed"]["check"] = json!({"valid": check.valid, "evidence": check.evidence});
    if check.valid != Some(false) {
        merged.record["findings"][id] = entry;
        return;
    }
    let findings = merged.result["findings"].as_array_mut();
    let Some(at) = findings
        .as_ref()
        .and_then(|f| f.iter().position(|f| f["id"] == id))
    else {
        merged.record["findings"][id] = entry;
        return;
    };
    let finding = findings.unwrap().remove(at);
    let disputed = &entry["disputed"];
    let reason = format!(
        "Disputed: session {} left it out ({}), and the check found it does not hold: {}",
        disputed["dropped_by"],
        disputed["drop_reason"]
            .as_str()
            .unwrap_or("no reason given"),
        check.evidence
    );
    let mut candidate = json!({
        "id": id,
        "path": finding["path"],
        "side": finding["side"],
        "title": finding["title"],
        // Opened with the label the finding would post with, as a left-out comment's body is.
        "body": crate::submit::labeled(finding["draft"].as_str().unwrap_or(""), &finding["kind"])
            .chars()
            .take(BODY_CHARS)
            .collect::<String>(),
        "reason": reason,
    });
    if finding["line"].is_i64() {
        candidate["line"] = finding["line"].clone();
    }
    match merged.result["dropped"].as_array_mut() {
        Some(list) => list.push(candidate),
        None => merged.result["dropped"] = json!([candidate]),
    }
    merged.record["dropped"][id] = entry;
}

/// What a check session's findings.json, result, says of its one claim: valid when it returned the
/// claim as a finding, invalid when it returned none, and unsettled when it declined (skipped). Its
/// approval reason, and a dropped candidate's reason, are its evidence.
pub fn read_check(result: &Value) -> Check {
    let mut evidence = result["approval"]["reason"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if result["status"] == "skipped" {
        return Check {
            valid: None,
            evidence: result["skip_reason"].as_str().unwrap_or("").to_string(),
        };
    }
    let valid = list(result, "findings").next().is_some();
    if !valid && let Some(why) = list(result, "dropped").find_map(|d| d["reason"].as_str()) {
        evidence = format!("{evidence} {why}").trim().to_string();
    }
    Check {
        valid: Some(valid),
        evidence,
    }
}

/// Copies the files at run's top level, the review's shared inputs such as diff.patch, github.json,
/// and test_gaps.json, into a session's or check's folder, links its skills folder to run's, and
/// writes its run.json with its own worktrees, so its agent, check-overview, and the examples step
/// read only that folder and its worktrees.
pub fn prepare(run: &Path, folder: &Path, worktrees: &Value) -> Result<()> {
    fs::create_dir_all(folder.join("tmp"))?;
    for entry in fsx::entries(run) {
        let name = fsx::name_of(&entry);
        if entry.is_file() && name != crate::status::PROGRESS {
            fs::copy(&entry, folder.join(&name))?;
        }
    }
    let skills = run.join(crate::skill_source::FOLDER);
    if skills.is_dir() {
        std::os::unix::fs::symlink(&skills, folder.join(crate::skill_source::FOLDER))?;
    }
    let mut ran = fsx::read_object(&run.join("run.json")).unwrap_or_default();
    ran.insert("worktrees".into(), worktrees.clone());
    fs::write(
        folder.join("run.json"),
        fsx::pretty(&Value::Object(ran)) + "\n",
    )?;
    Ok(())
}

/// The review's log.md: how the sessions merged, then each session's own log under its number.
pub fn log(run: &Path, merged: &Merged, count: usize) -> String {
    let mut text = format!(
        "# Review log: {count} sessions\n\nWhooper merged the sessions' findings by place (src/sessions.rs). Each session's own log is below, under its number; a finding or left-out candidate ID s<n>-<id> is <id> in session n's log.\n\n## Merge\n\n- The page shows session {}'s overview, walkthrough, and examples.\n",
        merged.shown
    );
    for (key, word) in [("findings", "finding"), ("dropped", "left out")] {
        for (id, entry) in merged.record[key].as_object().into_iter().flatten() {
            let by: Vec<String> = list(entry, "found_by").map(Value::to_string).collect();
            text += &format!("- {id} ({word}): found by session {}", by.join(", "));
            let d = &entry["disputed"];
            if d.is_object() {
                text += &format!(
                    "; disputed: session {} left it out as {}: {}",
                    d["dropped_by"],
                    d["drop_id"].as_str().unwrap_or(""),
                    d["drop_reason"].as_str().unwrap_or("")
                );
                let c = &d["check"];
                text += &match c["valid"].as_bool() {
                    Some(v) => format!(
                        "; the check found it {}: {}",
                        if v { "holds" } else { "does not hold" },
                        c["evidence"].as_str().unwrap_or("")
                    ),
                    None => format!(
                        "; the check could not tell: {}",
                        c["evidence"].as_str().unwrap_or("")
                    ),
                };
            }
            text += "\n";
        }
    }
    for s in list(&merged.record, "sessions") {
        let n = s["n"].as_u64().unwrap_or(0) as usize;
        text += &format!("\n## Session {n}\n\n");
        match fsx::read_text(&dir(run, n).join("log.md")) {
            Some(log) => text += log.trim_end(),
            None => text += "This session wrote no log.md.",
        }
        if let Some(why) = s["failure"].as_str() {
            text += &format!("\n\nThis session failed: {why}");
        }
        text += "\n";
    }
    text
}

/// sessions.json of run, with each other session's overview, examples, and places.patch for the page's
/// switch; null for a review with one session. The session shown has them at the run's top level.
pub fn read(run: &Path) -> Value {
    let Some(mut record) = fsx::read_json(&run.join(RECORD)) else {
        return Value::Null;
    };
    let shown = record["shown"].clone();
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    for s in record["sessions"].as_array_mut().into_iter().flatten() {
        if s["n"] == shown {
            continue;
        }
        let folder = dir(run, s["n"].as_u64().unwrap_or(0) as usize);
        let (overview, problems) = match crate::diff::read_overview(&folder, &patch) {
            crate::diff::Overview::Kept { overview, problems } => (overview, json!(problems)),
            _ => (Value::Null, json!([])),
        };
        s["overview"] = overview;
        s["overview_problems"] = problems;
        s["examples"] = fsx::read_json(&folder.join("examples.json")).unwrap_or(Value::Null);
        s["places_patch"] =
            fsx::read_text(&folder.join("places.patch")).map_or(Value::Null, Value::from);
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finding as a review session writes it.
    fn finding(id: &str, path: &str, line: i64, kind: &str, title: &str) -> Value {
        json!({"id": id, "path": path, "line": line, "side": "RIGHT", "title": title,
               "draft": format!("{title}. Could this return 400?"), "kind": kind})
    }

    fn dropped(id: &str, path: &str, line: i64, reason: &str) -> Value {
        json!({"id": id, "path": path, "line": line, "side": "RIGHT", "title": "Empty cursor",
               "body": "**question:** Does an empty cursor page from the start?", "reason": reason})
    }

    fn result(verdict: &str, reason: &str, findings: Vec<Value>, dropped: Vec<Value>) -> Value {
        let mut r = json!({"status": "reviewed", "skip_reason": "", "findings": findings,
                           "approval": {"verdict": verdict, "reason": reason}});
        if !dropped.is_empty() {
            r["dropped"] = json!(dropped);
        }
        r
    }

    fn session(n: usize, result: Value) -> Session {
        Session {
            n,
            result: Some(result),
            failure: None,
        }
    }

    const API: &str = "services/runs/internal/api/list.go";
    const STORE: &str = "services/runs/internal/store/cursor.go";

    fn ids(merged: &Merged) -> Vec<String> {
        list(&merged.result, "findings")
            .map(|f| f["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn findings_at_the_same_place_and_kind_merge_and_others_say_which_session_found_them() {
        let one = result(
            "look_first",
            "Ran TestListRuns at head: a bad cursor returns 500.",
            vec![
                finding(
                    "f1",
                    API,
                    88,
                    "caller_visible_bug",
                    "A bad cursor returns 500",
                ),
                finding("f2", API, 140, "nit", "Doc comment says 50"),
                finding("f3", STORE, 12, "question", "Why decode twice?"),
            ],
            vec![],
        );
        let two = result(
            "look_first",
            "Ran the list test at head and base.",
            vec![
                // Three lines from session 1's f1, same kind: the same comment.
                finding(
                    "f1",
                    API,
                    91,
                    "caller_visible_bug",
                    "Malformed cursor gives 500",
                ),
                // Four lines away, about something else: another comment.
                finding("f2", API, 144, "nit", "Limit defaults to 100"),
                // The same line as session 1's f3 but another kind: another comment.
                finding(
                    "f3",
                    STORE,
                    12,
                    "caller_visible_bug",
                    "Decoding twice drops the sort",
                ),
            ],
            vec![],
        );
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2", "s1-f3", "s2-f2", "s2-f3"]);
        // The merged comment keeps the words of the session shown, which said look_first like the other
        // and has as many findings, so the lower number.
        assert_eq!(merged.shown, 1);
        assert_eq!(
            merged.result["findings"][0]["title"],
            "A bad cursor returns 500"
        );
        let found = |id: &str| merged.record["findings"][id]["found_by"].clone();
        assert_eq!(found("s1-f1"), json!([1, 2]));
        assert_eq!(found("s1-f2"), json!([1]));
        assert_eq!(found("s2-f3"), json!([2]));
        assert_eq!(merged.record["of"], 2);
        assert_eq!(merged.record["count"], 2);
        assert!(merged.checks.is_empty());
    }

    #[test]
    fn findings_up_to_12_lines_apart_whose_titles_share_words_merge_whatever_their_kind() {
        let one = result(
            "look_first",
            "r",
            vec![
                finding(
                    "f1",
                    API,
                    477,
                    "question",
                    "Selected row is marked only by color once the checkbox is hidden",
                ),
                finding(
                    "f2",
                    API,
                    757,
                    "question",
                    "Rollup sets an unfinished job's cached byte count",
                ),
            ],
            vec![],
        );
        let two = result(
            "approve_once_ci_passes",
            "r",
            vec![
                // 7 lines away, another kind, sharing 4 of its 5 title words: the same comment.
                finding(
                    "f1",
                    API,
                    484,
                    "other",
                    "The selected row is now marked by color alone",
                ),
                // 2 lines away, sharing one word: another comment.
                finding(
                    "f2",
                    API,
                    759,
                    "nit",
                    "Reuse parseRows for the job-plus-steps error walk",
                ),
                // 13 lines away, sharing every word: too far to be the same.
                finding(
                    "f3",
                    API,
                    490,
                    "question",
                    "Selected row is marked only by color",
                ),
            ],
            vec![],
        );
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2", "s2-f2", "s2-f3"]);
        assert_eq!(
            merged.record["findings"]["s1-f1"]["found_by"],
            json!([1, 2])
        );
    }

    #[test]
    fn a_finding_joins_the_group_at_its_place_and_kind_before_one_whose_title_shares_words() {
        let bug = finding(
            "f1",
            API,
            100,
            "caller_visible_bug",
            "Cursor parse error returns status 500",
        );
        let nit = |id: &str| finding(id, API, 105, "nit", "Cursor parse error message wording");
        let one = result("look_first", "r", vec![bug, nit("f2")], vec![]);
        let two = result("look_first", "r", vec![nit("f1")], vec![]);
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2"]);
        assert_eq!(merged.record["findings"]["s1-f1"]["found_by"], json!([1]));
        assert_eq!(
            merged.record["findings"]["s1-f2"]["found_by"],
            json!([1, 2])
        );
    }

    #[test]
    fn a_sessions_exact_duplicate_joins_its_comment_whatever_order_the_session_lists_it_in() {
        let bug = |id: &str| {
            finding(
                id,
                API,
                10,
                "caller_visible_bug",
                "Cursor parse error returns status 500",
            )
        };
        let question = finding(
            "f1",
            API,
            15,
            "question",
            "Cursor parse error message wording",
        );
        // Session 1, with the most findings, is shown, so its findings make the groups.
        let elsewhere = finding("f2", STORE, 40, "nit", "Name the limit");
        let one = result("look_first", "r", vec![bug("f1"), elsewhere], vec![]);
        let two = result("look_first", "r", vec![question, bug("f2")], vec![]);
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2", "s2-f1"]);
        assert_eq!(
            merged.record["findings"]["s1-f1"]["found_by"],
            json!([1, 2])
        );
        assert_eq!(merged.record["findings"]["s2-f1"]["found_by"], json!([2]));
    }

    #[test]
    fn a_bug_and_a_nit_whose_titles_match_stay_apart_when_the_model_says_so() {
        let one = result(
            "look_first",
            "r",
            vec![
                finding("f1", API, 15, "nit", "Cursor parse error message wording"),
                finding("f2", STORE, 40, "nit", "Name the limit"),
            ],
            vec![],
        );
        let two = result(
            "look_first",
            "r",
            vec![finding(
                "f1",
                API,
                10,
                "caller_visible_bug",
                "Cursor parse error returns status 500",
            )],
            vec![],
        );
        let sessions = [session(1, one), session(2, two)];
        assert_eq!(near_pairs(&sessions).len(), 1);
        let merged = merge(Some(&[]), &sessions).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2", "s2-f1"]);
    }

    #[test]
    fn titles_that_share_only_two_words_stay_apart() {
        // A bug and a doc nit about one function share its name and an argument's, nothing more.
        let bug = finding(
            "f1",
            API,
            40,
            "caller_visible_bug",
            "A malformed `cursor` makes `parse_query` return 500",
        );
        let nit = finding(
            "f1",
            API,
            46,
            "nit",
            "`parse_query`'s doc comment still says `cursor` is optional",
        );
        assert!(!same_finding(&bug, &nit));
    }

    #[test]
    fn a_finding_the_title_rule_matches_twice_joins_the_closest_comment() {
        let one = result(
            "look_first",
            "r",
            vec![
                finding(
                    "f1",
                    API,
                    10,
                    "question",
                    "Cursor parse error returns status 500",
                ),
                finding(
                    "f2",
                    API,
                    20,
                    "question",
                    "Cursor parse error message wording",
                ),
            ],
            vec![],
        );
        let two = result(
            "look_first",
            "r",
            vec![finding(
                "f1",
                API,
                20,
                "other",
                "Cursor parse error message wording is unclear",
            )],
            vec![],
        );
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(merged.record["findings"]["s1-f1"]["found_by"], json!([1]));
        assert_eq!(
            merged.record["findings"]["s1-f2"]["found_by"],
            json!([1, 2])
        );
    }

    #[test]
    fn near_findings_the_rules_leave_apart_are_asked_about_and_merge_when_judged_the_same() {
        let one = result(
            "look_first",
            "r",
            vec![
                finding(
                    "f1",
                    API,
                    10,
                    "nit",
                    "Mean and the interval now come from two copies of one formula",
                ),
                finding("f2", API, 80, "nit", "Unrelated far away"),
            ],
            vec![],
        );
        let two = result(
            "look_first",
            "r",
            vec![
                finding(
                    "f1",
                    API,
                    10,
                    "other",
                    "The mean is now computed twice, here and inside intervalFor",
                ),
                finding("f2", API, 85, "nit", "Unrelated far away too"),
            ],
            vec![],
        );
        let sessions = [session(1, one), session(2, two)];
        // Every pair within 12 lines that isn't at one place with one kind goes to the model: the
        // f1s, whose titles share 1 word, and the f2s, 5 lines apart, whose titles share 3 of 3.
        let pairs = near_pairs(&sessions);
        let named: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(a, b)| (a["id"].as_str().unwrap(), b["id"].as_str().unwrap()))
            .collect();
        assert_eq!(named, [("s1-f1", "s2-f1"), ("s1-f2", "s2-f2")]);
        // The model's answer decides: none the same keeps all four, though the f2s' titles match.
        assert_eq!(
            ids(&merge(Some(&[]), &sessions).unwrap()),
            ["s1-f1", "s1-f2", "s2-f1", "s2-f2"]
        );
        // Without an answer, as when the model's run failed, the title rule decides.
        assert_eq!(
            ids(&merge(None, &sessions).unwrap()),
            ["s1-f1", "s1-f2", "s2-f1"]
        );
        let same = [("s1-f1".to_string(), "s2-f1".to_string())];
        let merged = merge(Some(&same), &sessions).unwrap();
        assert_eq!(ids(&merged), ["s1-f1", "s1-f2", "s2-f2"]);
        assert_eq!(
            merged.record["findings"]["s1-f1"]["found_by"],
            json!([1, 2])
        );
    }

    #[test]
    fn one_look_first_makes_the_verdict_look_first_with_its_reason_and_its_session_shown() {
        let approve = result(
            "approve_once_ci_passes",
            "Read the diff.",
            vec![
                finding("f1", API, 10, "nit", "Typo"),
                finding("f2", API, 30, "nit", "Typo"),
            ],
            vec![],
        );
        let look = result(
            "look_first",
            "Ran TestListRuns: a bad cursor returns 500.",
            vec![finding(
                "f1",
                API,
                88,
                "caller_visible_bug",
                "A bad cursor returns 500",
            )],
            vec![],
        );
        let merged = merge(None, &[session(1, approve), session(2, look)]).unwrap();
        assert_eq!(merged.result["approval"]["verdict"], "look_first");
        assert_eq!(
            merged.result["approval"]["reason"],
            "Ran TestListRuns: a bad cursor returns 500."
        );
        assert_eq!(merged.shown, 2);
        // Session 2's finding comes first, as the session shown.
        assert_eq!(ids(&merged), ["s2-f1", "s1-f1", "s1-f2"]);
    }

    #[test]
    fn when_all_agree_the_session_with_the_most_findings_is_shown() {
        let few = result("approve_once_ci_passes", "a", vec![], vec![]);
        let more = result(
            "approve_once_ci_passes",
            "b",
            vec![finding("f1", API, 10, "nit", "Typo")],
            vec![],
        );
        let merged = merge(None, &[session(1, few), session(2, more)]).unwrap();
        assert_eq!(merged.shown, 2);
        assert_eq!(
            merged.result["approval"]["verdict"],
            "approve_once_ci_passes"
        );
        assert_eq!(merged.result["approval"]["reason"], "b");
    }

    #[test]
    fn a_finding_another_session_left_out_at_its_place_is_disputed_and_needs_a_check() {
        let one = result(
            "look_first",
            "r",
            vec![finding(
                "f1",
                STORE,
                40,
                "caller_visible_bug",
                "An empty cursor pages from the start",
            )],
            vec![],
        );
        let two = result(
            "approve_once_ci_passes",
            "r",
            vec![],
            vec![
                dropped(
                    "d1",
                    STORE,
                    42,
                    "TestEmptyCursor at head returns the first page as before",
                ),
                dropped("d2", API, 7, "already covered"),
            ],
        );
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(merged.checks.len(), 1);
        let check = &merged.checks[0];
        assert_eq!((check.found_by, check.dropped_by), (1, 2));
        assert_eq!(check.finding["id"], "s1-f1");
        assert_eq!(check.drop["id"], "s2-d1");
        let d = &merged.record["findings"]["s1-f1"]["disputed"];
        assert_eq!(d["dropped_by"], 2);
        assert_eq!(
            d["drop_reason"],
            "TestEmptyCursor at head returns the first page as before"
        );
        assert!(d["check"].is_null());
        // The candidate the dispute used is no left-out comment of its own; the other one is.
        let left: Vec<&Value> = list(&merged.result, "dropped").map(|d| &d["id"]).collect();
        assert_eq!(left, [&json!("s2-d2")]);
    }

    fn merge_input_one() -> Value {
        result(
            "look_first",
            "r",
            vec![finding(
                "f1",
                STORE,
                40,
                "caller_visible_bug",
                "An empty cursor pages from the start",
            )],
            vec![],
        )
    }

    #[test]
    fn a_check_that_finds_a_disputed_finding_invalid_moves_it_to_the_left_out_comments() {
        let two = result(
            "approve_once_ci_passes",
            "r",
            vec![],
            vec![dropped("d1", STORE, 43, "page 2 differs")],
        );
        let mut merged = merge(None, &[session(1, merge_input_one()), session(2, two)]).unwrap();
        settle(
            &mut merged,
            "s1-f1",
            Check {
                valid: Some(false),
                evidence: "Ran TestEmptyCursor at head: page 2 starts after page 1.".into(),
            },
        );
        assert!(ids(&merged).is_empty());
        let d = &merged.result["dropped"][0];
        assert_eq!(d["id"], "s1-f1");
        assert_eq!(d["line"], 40);
        assert_eq!(
            d["body"],
            "**issue:** An empty cursor pages from the start. Could this return 400?"
        );
        assert_eq!(
            d["reason"],
            "Disputed: session 2 left it out (page 2 differs), and the check found it does not hold: Ran TestEmptyCursor at head: page 2 starts after page 1."
        );
        assert_eq!(
            merged.record["dropped"]["s1-f1"]["disputed"]["check"]["valid"],
            false
        );
        assert!(merged.record["findings"].get("s1-f1").is_none());
        // It fits the schema's dropped list, so the page shows it as a left-out comment.
        let (kept, problems) = crate::submit::dropped_comments(&merged.result);
        assert_eq!((kept.len(), problems.len()), (1, 0));
    }

    #[test]
    fn a_check_that_finds_it_valid_or_cannot_tell_keeps_the_finding() {
        for valid in [Some(true), None] {
            let two = result(
                "approve_once_ci_passes",
                "r",
                vec![],
                vec![dropped("d1", STORE, 40, "x")],
            );
            let mut merged =
                merge(None, &[session(1, merge_input_one()), session(2, two)]).unwrap();
            settle(
                &mut merged,
                "s1-f1",
                Check {
                    valid,
                    evidence: "e".into(),
                },
            );
            assert_eq!(ids(&merged), ["s1-f1"]);
            assert_eq!(
                merged.record["findings"]["s1-f1"]["disputed"]["check"],
                json!({"valid": valid, "evidence": "e"})
            );
        }
    }

    #[test]
    fn a_failed_session_leaves_the_others_to_merge_and_says_why() {
        let failed = Session {
            n: 2,
            result: None,
            failure: Some("the review run passed its 45-minute limit".into()),
        };
        let merged = merge(None, &[session(1, merge_input_one()), failed]).unwrap();
        assert_eq!(merged.record["of"], 1);
        assert_eq!(merged.record["findings"]["s1-f1"]["found_by"], json!([1]));
        assert_eq!(merged.record["sessions"][1]["status"], "failed");
        assert_eq!(
            merged.record["sessions"][1]["failure"],
            "the review run passed its 45-minute limit"
        );
        let none = Session {
            n: 1,
            result: None,
            failure: Some("x".into()),
        };
        assert!(merge(None, &[none]).is_none());
    }

    #[test]
    fn sessions_that_all_skip_keep_the_first_skip() {
        let skip = json!({"status": "skipped", "skip_reason": "A generated file only.", "findings": [],
                          "approval": {"verdict": "approve_once_ci_passes", "reason": "Skipped."}});
        let merged = merge(None, &[session(1, skip.clone()), session(2, skip.clone())]).unwrap();
        assert_eq!(merged.result, skip);
    }

    #[test]
    fn a_check_reads_valid_from_a_finding_invalid_from_none_and_unsettled_from_a_skip() {
        let valid = read_check(&result(
            "look_first",
            "Ran it: 500 at head.",
            vec![finding("f1", API, 1, "nit", "t")],
            vec![],
        ));
        assert_eq!(
            (valid.valid, valid.evidence.as_str()),
            (Some(true), "Ran it: 500 at head.")
        );
        let invalid = read_check(&result(
            "approve_once_ci_passes",
            "Ran it.",
            vec![],
            vec![dropped("d1", API, 1, "200 at head and base.")],
        ));
        assert_eq!(
            (invalid.valid, invalid.evidence.as_str()),
            (Some(false), "Ran it. 200 at head and base.")
        );
        let skip = read_check(
            &json!({"status": "skipped", "skip_reason": "no Docker", "findings": [],
                                      "approval": {"verdict": "look_first", "reason": ""}}),
        );
        assert_eq!((skip.valid, skip.evidence.as_str()), (None, "no Docker"));
    }

    #[test]
    fn follow_up_replies_and_carried_places_take_the_first_sessions_entry_for_each() {
        let mut one = result("look_first", "r", vec![], vec![]);
        one["thread_replies"] = json!([{"comment": "r1-c1", "body": "**issue:** one"}]);
        let mut two = result("approve_once_ci_passes", "r", vec![], vec![]);
        two["thread_replies"] = json!([{"comment": "r1-c1", "body": "**issue:** two"}, {"comment": "r1-c2", "body": "**issue:** b"}]);
        two["carried"] = json!([{"from": "c1", "status": "fixed", "path": API, "side": "RIGHT", "reason": "Fixed in a1b2c3d: done"}]);
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        assert_eq!(merged.result["thread_replies"][0]["body"], "**issue:** one");
        assert_eq!(merged.result["thread_replies"][1]["comment"], "r1-c2");
        assert_eq!(merged.result["carried"][0]["from"], "c1");
    }

    #[test]
    fn the_merged_result_fits_the_findings_schema() {
        let one = result(
            "look_first",
            "r",
            vec![finding("f1", API, 88, "caller_visible_bug", "t")],
            vec![dropped("d1", STORE, 4, "x")],
        );
        let two = result(
            "look_first",
            "r",
            vec![finding("f1", API, 90, "caller_visible_bug", "u")],
            vec![],
        );
        let merged = merge(None, &[session(1, one), session(2, two)]).unwrap();
        crate::status::check_findings(
            &merged.result,
            &crate::status::findings_schema().unwrap(),
            "merged",
        )
        .unwrap();
    }
}
