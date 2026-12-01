//! whooper sync: reads, for the newest review of each PR in the lists, whether GitHub has merged or
//! closed the PR and whether it has new commits since the review, with a few batched GraphQL reads.
//! It skips the review of a merged PR, and of a closed one when [sync] skip_closed is on, as
//! whooper-skip does but with the reason in the mark, so Undo skip undoes it. It starts no review and
//! posts nothing. It saves what it found in <state>/sync/last.json, which whooper-status reads, with
//! each PR's base and head branches, from which whooper-status finds the stacks among the lists' PRs.
//! The same reads bring each PR's details for the review page's PR tab, its labels, reviewers, and CI
//! checks, which it saves in the newest review's run folder (src/details.rs).
//!
//! A sync holds an exclusive flock on <state>/sync while it runs, and whooper-select holds it too, so
//! no two syncs run at once and a sync never marks a review while a round selects its work.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::config::SyncSettings;
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::status::{REMOVED_BY_USER, SKIPPED_BY_USER, parse_run_id, running_runs};

/// PRs a GraphQL read asks about at once: about 90 PRs take 2 reads. Each PR asks for its last
/// COMMITS commits and at most 100 checks and 150 labels and reviewers, so a read returns about
/// 17,500 nodes, far under GitHub's 500,000.
const CHUNK: usize = 50;
/// The commits a read lists for each PR, to count those after the reviewed head. A PR with more new
/// commits than this, or whose reviewed head a force push dropped, has new commits but no count.
const COMMITS: usize = 100;
/// A gh call that takes longer is stopped, so a hung network never holds the sync lock.
const GH_SECONDS: u64 = 60;
/// A sync stops before its next read when GitHub's GraphQL rate limit has fewer points left than
/// this, leaving the rest for the user's own gh.
const RESERVE: i64 = 100;

/// The folder a sync locks and saves last.json in.
pub fn folder(state: &Path) -> PathBuf {
    state.join("sync")
}

/// Waits for the sync lock, the flock on <state>/sync, and holds it while the value lives. A stop
/// while it waits ends the wait.
pub fn lock(state: &Path) -> Result<crate::lock::Flock> {
    let dir = folder(state);
    fs::create_dir_all(&dir)?;
    crate::lock::wait_exclusive(&dir)
}

/// What the last sync saved, or None before the first.
pub fn last(state: &Path) -> Option<Object> {
    read_object(&folder(state).join("last.json"))
}

/// The newest review of one PR, which a sync reads the PR for.
struct Target {
    repo: String,
    pr: i64,
    run: PathBuf,
    run_id: String,
    head: Option<String>,
}

/// The newest run of each PR whose run.json names its repo, oldest PR number first within a repo,
/// leaving out a PR whose newest run the user removed, as the lists do; and beside them each PR
/// that has a run, by <owner>/<repo>#<pr>, those the user removed too.
fn targets(state: &Path) -> (Vec<Target>, std::collections::HashSet<String>) {
    targets_of(
        fsx::entries(&state.join("runs"))
            .into_iter()
            .rev()
            .map(|run| {
                let item = read_object(&run.join("run.json"));
                let removed = run.join(REMOVED_BY_USER).exists();
                (run, item, removed)
            }),
    )
}

/// targets from the run folders, newest first, each with its run.json and whether the user removed
/// it, as whooper status already read them.
fn targets_of(
    runs: impl Iterator<Item = (PathBuf, Option<Object>, bool)>,
) -> (Vec<Target>, std::collections::HashSet<String>) {
    let mut seen = std::collections::HashSet::new();
    let mut found = vec![];
    for (run, item, removed) in runs {
        let run_id = fsx::name_of(&run);
        let Some((_, pr)) = parse_run_id(&run_id) else {
            continue;
        };
        let Some(item) = item else {
            continue;
        };
        let Some(repo) = str_of(&item, "repo").map(String::from) else {
            continue;
        };
        if !seen.insert(key(&repo, pr)) || removed {
            continue;
        }
        found.push(Target {
            head: str_of(&item, "head_sha").map(String::from),
            repo,
            pr,
            run,
            run_id,
        });
    }
    found.sort_by(|a, b| (&a.repo, a.pr).cmp(&(&b.repo, b.pr)));
    (found, seen)
}

fn key(repo: &str, pr: i64) -> String {
    format!("{repo}#{pr}")
}

/// The last sync's entry for each PR, by <owner>/<repo>#<pr>.
fn previous(state: &Path) -> HashMap<String, Object> {
    last(state)
        .and_then(|l| l.get("prs").and_then(Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_object().cloned())
        .map(|p| {
            (
                key(
                    str_of(&p, "repo").unwrap_or(""),
                    p["pr"].as_i64().unwrap_or(0),
                ),
                p,
            )
        })
        .collect()
}

/// Whether the last sync found the PR merged with this same newest run: merging is final, so a sync
/// does not ask again, and an Undo skip of it stays undone.
fn known_merged(entry: Option<&Object>, target: &Target) -> bool {
    entry.is_some_and(|e| {
        str_of(e, "state") == Some("merged") && str_of(e, "run_id") == Some(&target.run_id)
    })
}

/// How many PRs a sync would ask GitHub about now, for the page's "Syncing 6 PRs…", from the run
/// folders as targets_of takes them.
pub fn to_ask(state: &Path, runs: impl Iterator<Item = (PathBuf, Option<Object>, bool)>) -> usize {
    let previous = previous(state);
    targets_of(runs)
        .0
        .iter()
        .filter(|t| !known_merged(previous.get(&key(&t.repo, t.pr)), t))
        .count()
}

/// The GraphQL read of the PRs in chunk, each under the alias p<index>, with the rate limit.
fn query(chunk: &[&Target]) -> String {
    let mut text = String::from("query {\n  rateLimit { limit remaining resetAt cost }\n");
    for (i, target) in chunk.iter().enumerate() {
        let (owner, name) = target.repo.split_once('/').unwrap_or_default();
        text.push_str(&format!(
            "  p{i}: repository(owner: {}, name: {}) {{ pullRequest(number: {}) {{ state headRefOid baseRefName headRefName isCrossRepository commits(last: {COMMITS}) {{ nodes {{ commit {{ oid }} }} }} {} }} }}\n",
            json!(owner),
            json!(name),
            target.pr,
            crate::details::FIELDS
        ));
    }
    text.push('}');
    text
}

/// What one gh read returned: the response, or why the whole read failed and whether it was for the
/// rate limit.
enum Read {
    Answer(Value),
    Failed { why: String, rate_limited: bool },
}

fn read(query: &str) -> Result<Read> {
    let captured = crate::proc::run_captured(
        Command::new("gh").args(["api", "graphql", "-f", &format!("query={query}")]),
        Some(Duration::from_secs(GH_SECONDS)),
    )?;
    crate::proc::check()?;
    // gh prints GitHub's answer even when it exits 1 for errors inside it, such as one PR not found.
    if let Ok(answer) = serde_json::from_str::<Value>(captured.out.trim())
        && answer.get("data").is_some_and(Value::is_object)
    {
        return Ok(Read::Answer(answer));
    }
    let said = format!("{}{}", captured.err.trim(), captured.out.trim());
    let rate_limited = Regex::new(r"(?i)rate limit").unwrap().is_match(&said);
    let why = match captured.code {
        None => format!("gh api graphql took longer than {GH_SECONDS} seconds"),
        Some(_) if said.is_empty() => "gh api graphql failed".to_string(),
        Some(_) => said.lines().next().unwrap_or_default().to_string(),
    };
    Ok(Read::Failed { why, rate_limited })
}

/// What GitHub said of one PR: its state, head, recent commits, oldest first, base and head
/// branches, and whether its head branch is in a fork.
struct Found {
    state: String,
    head: String,
    commits: Vec<String>,
    base_ref: String,
    head_ref: String,
    fork: bool,
}

/// The PR under alias in a response, or why there is none, such as a repo the user cannot see.
fn found(answer: &Value, alias: &str) -> std::result::Result<Found, String> {
    let said: Vec<&str> = answer["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["path"][0] == alias)
        .filter_map(|e| e["message"].as_str())
        .collect();
    let pr = &answer["data"][alias]["pullRequest"];
    match (pr["state"].as_str(), pr["headRefOid"].as_str()) {
        (Some(state), Some(head)) => Ok(Found {
            state: state.to_lowercase(),
            head: head.to_string(),
            commits: pr["commits"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n["commit"]["oid"].as_str().map(String::from))
                .collect(),
            base_ref: pr["baseRefName"].as_str().unwrap_or_default().to_string(),
            head_ref: pr["headRefName"].as_str().unwrap_or_default().to_string(),
            fork: pr["isCrossRepository"] == true,
        }),
        _ if !said.is_empty() => Err(said.join("; ")),
        _ => Err("GitHub returned no such pull request".into()),
    }
}

/// The commits after reviewed among commits, oldest first: 0 when the head is the reviewed one, and
/// None when reviewed is not among them, after a force push or more than COMMITS new commits.
fn new_commits(found: &Found, reviewed: Option<&str>) -> Option<usize> {
    let reviewed = reviewed?;
    if found.head == reviewed {
        return Some(0);
    }
    let at = found.commits.iter().position(|c| c == reviewed)?;
    Some(found.commits.len() - at - 1)
}

/// What a sync does with one PR's newest review, given what GitHub said, and the entry it saves.
fn apply(
    target: &Target,
    found: &Found,
    before: Option<&Object>,
    settings: &SyncSettings,
    running: &HashMap<String, i64>,
) -> Result<Object> {
    let mark = target.run.join(SKIPPED_BY_USER);
    let reason = fsx::read_text(&mark).map(|t| t.trim().to_string());
    // The run this or an earlier sync skipped, so an Undo skip of it is not skipped again.
    let mut skipped_run = before
        .filter(|b| str_of(b, "run_id") == Some(&target.run_id))
        .and_then(|b| str_of(b, "skipped_run"))
        .map(String::from);
    let posted = read_object(&target.run.join("submit.json"))
        .is_some_and(|s| str_of(&s, "status") == Some("posted"));
    let can_skip = reason.is_none()
        && !posted
        && !running.contains_key(&target.run_id)
        && skipped_run.as_deref() != Some(&target.run_id);
    let count = new_commits(found, target.head.as_deref());
    let moved = target.head.as_deref() != Some(&found.head);
    let outcome = match found.state.as_str() {
        "merged" if can_skip => "skipped_merged",
        "closed" if can_skip && settings.skip_closed => "skipped_closed",
        "merged" => "merged",
        "closed" => "closed",
        // A PR that reopened gets back the review a sync skipped when it closed.
        _ if reason.as_deref() == Some("closed") => "reopened",
        _ if moved => "new_commits",
        _ => "open",
    };
    match outcome {
        "skipped_merged" | "skipped_closed" => {
            fs::write(&mark, format!("{}\n", found.state))?;
            skipped_run = Some(target.run_id.clone());
        }
        "reopened" => {
            fs::remove_file(&mark)?;
            skipped_run = None;
        }
        _ => {}
    }
    Ok(json!({
        "repo": target.repo, "pr": target.pr, "run_id": target.run_id, "asked": true,
        "state": found.state, "head_sha": found.head, "reviewed_head": target.head,
        "new_commits": if found.state == "open" { json!(count) } else { Value::Null },
        "outcome": outcome, "error": null, "skipped_run": skipped_run,
    })
    .as_object()
    .cloned()
    .unwrap())
}

/// For each open PR whose head moved since its newest review, at prs[i], whether its change at the new
/// head is the one the review read, as after a rebase that changed no code: such a review carries forward
/// to the head (crate::rebase), and the entry's outcome says rebased. The entry's code_change says true
/// when the change differs, false when it is the same, and null when git could not tell. A head this or
/// an earlier sync found changed is not compared again, so each sync fetches only for heads that are new.
fn check_rebases(
    state: &Path,
    before: &HashMap<String, Object>,
    moved: &[(usize, &Target, Found)],
    prs: &mut [Value],
) -> Result<()> {
    let mut moves = vec![];
    let mut at = vec![];
    for (i, target, found) in moved {
        let entry = &mut prs[*i];
        entry["code_change"] = Value::Null;
        let ran = read_object(&target.run.join("run.json")).unwrap_or_default();
        if crate::rebase::applies_to(&target.run, &ran).as_deref() == Some(&found.head) {
            entry["outcome"] = json!("rebased");
            entry["code_change"] = json!(false);
            continue;
        }
        let checked = before.get(&key(&target.repo, target.pr)).is_some_and(|b| {
            str_of(b, "run_id") == Some(&target.run_id)
                && str_of(b, "head_sha") == Some(&found.head)
                && b.get("code_change") == Some(&json!(true))
        });
        if checked {
            entry["code_change"] = json!(true);
            continue;
        }
        // The review's work item at the new head, as whooper-select would review it: against the base
        // branch the PR has now, since a request's parent head holds only at the head it was asked at.
        let mut item = ran;
        item.insert("head_sha".into(), json!(found.head));
        item.insert("base_ref".into(), json!(found.base_ref));
        item.remove("base_sha");
        item.remove("force_full");
        if let Some(m) = crate::rebase::candidate(state, &item) {
            moves.push(m);
            at.push(*i);
        }
    }
    if moves.is_empty() {
        return Ok(());
    }
    for (i, same) in at
        .into_iter()
        .zip(crate::rebase::carry_forward(state, &moves, "sync")?)
    {
        prs[i]["code_change"] = same.map_or(Value::Null, |s| json!(!s));
        if same == Some(true) {
            prs[i]["outcome"] = json!("rebased");
        }
    }
    Ok(())
}

fn failed_entry(target: &Target, why: &str) -> Value {
    json!({"repo": target.repo, "pr": target.pr, "run_id": target.run_id, "asked": true,
           "state": null, "head_sha": null, "reviewed_head": target.head, "new_commits": null,
           "outcome": "error", "error": why, "skipped_run": null})
}

/// The outcomes a sync counts, in the order its message names them.
const OUTCOMES: [(&str, &str); 10] = [
    ("skipped_merged", "merged and skipped"),
    ("skipped_closed", "closed and skipped"),
    ("merged", "merged"),
    ("closed", "closed"),
    ("reopened", "reopened and unskipped"),
    ("new_commits", "with new commits"),
    ("rebased", "rebased with no code change"),
    ("error", "couldn't be read"),
    ("open", "open"),
    ("not_asked", "known merged, not asked"),
];

/// The sync's one-line summary, such as "82 merged and skipped, 2 closed, 1 with new commits": each
/// outcome but open and not asked, or "nothing changed" with how many are open.
fn message(counts: &Object) -> String {
    let n = |k: &str| counts.get(k).and_then(Value::as_u64).unwrap_or(0);
    let parts: Vec<String> = OUTCOMES
        .iter()
        .filter(|(k, _)| !matches!(*k, "open" | "not_asked") && n(k) > 0)
        .map(|(k, words)| format!("{} {words}", n(k)))
        .collect();
    if parts.is_empty() {
        format!(
            "nothing changed; {} open",
            fsx::plural(n("open") as usize, "PR", "PRs")
        )
    } else {
        parts.join(", ")
    }
}

/// How many reads of GitHub a sync spends on the stacks of open PRs whose newest review saved none,
/// such as reviews from before Whooper saved stacks: each read takes a GitHub read for each step of
/// the stack (21 s for a stack of 40), and the next syncs read the rest.
const MISSING_STACK_READS: usize = 10;

/// Reads again the stack of each open PR in a stack, for the walkthrough's stack map and the lists'
/// stacks (src/stack.rs): one whose newest review saved a stack of two or more PRs, or that the lists'
/// PRs, linked by the branches this sync read (branches), put in one. Then reads the stacks of open
/// PRs whose newest review saved none, at most MISSING_STACK_READS reads. One read covers a whole
/// stack, so a PR whose stack an earlier read found costs none. A PR alone at its review whose new
/// child is not in the lists keeps its stack of one, since reading every PR's stack would cost each
/// sync two reads a PR; read every open PR's when that gap shows.
fn save_stacks(open: &[&Target], branches: &Object) -> Result<()> {
    let listed: Vec<crate::request::Branches> = branches
        .iter()
        .filter_map(|(name, entry)| {
            let (repo, pr) = name.rsplit_once('#')?;
            crate::status::branches_of(repo, pr.parse().ok()?, entry)
        })
        .collect();
    let in_lists = crate::request::list_stacks(&listed);
    let (again, others): (Vec<&Target>, Vec<&Target>) =
        open.iter().partition(|t| in_stack(t, &in_lists));
    let missing = others
        .into_iter()
        .filter(|t| crate::stack::read(&t.run).is_none());
    let targets: Vec<crate::stack::Target> = again
        .iter()
        .copied()
        .chain(missing)
        .map(|t| crate::stack::Target {
            run: t.run.clone(),
            repo: t.repo.clone(),
            pr: t.pr,
        })
        .collect();
    // The rereads come first and take at most one read each, so only the missing ones run out.
    for why in crate::stack::save_all(&targets, again.len() + MISSING_STACK_READS)? {
        eprintln!("whooper-sync: couldn't read a stack for the page: {why}");
    }
    Ok(())
}

/// Whether t's PR is in a stack: its newest review saved one of two or more PRs, or the lists' PRs
/// put it in one (in_lists).
fn in_stack(t: &Target, in_lists: &HashMap<crate::request::Ref, Value>) -> bool {
    crate::stack::size(&t.run) > 1
        || in_lists.contains_key(&crate::request::Ref {
            repo: t.repo.clone(),
            pr: t.pr,
        })
}

/// whooper sync: reads the PRs, marks their reviews, saves last.json, and returns what it saves. It
/// fails, after saving, when every read failed.
pub fn sync(state: &Path, settings: &SyncSettings) -> Result<Value> {
    let _held = lock(state)?;
    let started = fsx::now();
    let before = previous(state);
    let running = running_runs(state);
    let (all, with_runs) = targets(state);
    // Each PR's branches, as this sync read them, else as an earlier one did, while the PR has a run:
    // a merged PR a sync no longer asks about, one the user removed, and one whose read failed keep
    // theirs, so Past reviews finds stacks too.
    let mut branches: Object = last(state)
        .and_then(|l| l.get("branches").and_then(Value::as_object).cloned())
        .unwrap_or_default();
    branches.retain(|k, _| with_runs.contains(k));
    let (carried, asking): (Vec<&Target>, Vec<&Target>) = all
        .iter()
        .partition(|t| known_merged(before.get(&key(&t.repo, t.pr)), t));
    let mut prs: Vec<Value> = carried
        .iter()
        .map(|t| {
            let mut entry = before[&key(&t.repo, t.pr)].clone();
            entry.insert("asked".into(), json!(false));
            entry.insert("outcome".into(), json!("not_asked"));
            Value::Object(entry)
        })
        .collect();
    let (mut calls, mut cost, mut rate, mut errors) = (0, 0, Value::Null, Vec::<String>::new());
    let valid = Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$").unwrap();
    let (asked, invalid): (Vec<&Target>, Vec<&Target>) =
        asking.into_iter().partition(|t| valid.is_match(&t.repo));
    for target in invalid {
        prs.push(failed_entry(
            target,
            "the repo's name is not one GitHub allows",
        ));
    }
    let chunks: Vec<&[&Target]> = asked.chunks(CHUNK).collect();
    let mut stop: Option<String> = None;
    let mut moved: Vec<(usize, &Target, Found)> = vec![];
    // The PRs this sync read that are open, whose stacks it may read again.
    let mut open_now: Vec<&Target> = vec![];
    for chunk in chunks {
        if let Some(why) = &stop {
            prs.extend(chunk.iter().map(|t| failed_entry(t, why)));
            continue;
        }
        calls += 1;
        let answer = match read(&query(chunk))? {
            Read::Answer(answer) => answer,
            Read::Failed { why, rate_limited } => {
                errors.push(why.clone());
                prs.extend(chunk.iter().map(|t| failed_entry(t, &why)));
                if rate_limited {
                    stop = Some(format!("not read: {why}"));
                }
                continue;
            }
        };
        if answer["data"]["rateLimit"].is_object() {
            let limit = &answer["data"]["rateLimit"];
            cost += limit["cost"].as_i64().unwrap_or(0);
            rate = json!({"limit": limit["limit"], "remaining": limit["remaining"], "reset_at": limit["resetAt"]});
            if limit["remaining"].as_i64().is_some_and(|r| r < RESERVE) {
                stop = Some(format!(
                    "not read: GitHub's rate limit has {} points left until {}",
                    limit["remaining"],
                    limit["resetAt"].as_str().unwrap_or("its reset")
                ));
            }
        }
        for (i, target) in chunk.iter().enumerate() {
            let entry = match found(&answer, &format!("p{i}")) {
                Ok(found) => Value::Object({
                    let mut details =
                        crate::details::details_of(&answer["data"][format!("p{i}")]["pullRequest"]);
                    if let Err(e) = crate::details::save(
                        &target.run,
                        &mut details,
                        crate::description::Images::KeepForSameBody,
                    ) {
                        eprintln!(
                            "whooper-sync: couldn't save {}'s PR details: {}",
                            key(&target.repo, target.pr),
                            e.message
                        );
                    }
                    branches.insert(
                        key(&target.repo, target.pr),
                        json!({"state": found.state, "base_ref": found.base_ref,
                               "head_ref": found.head_ref, "fork": found.fork}),
                    );
                    let entry = apply(
                        target,
                        &found,
                        before.get(&key(&target.repo, target.pr)),
                        settings,
                        &running,
                    )?;
                    if found.state == "open" {
                        open_now.push(target);
                    }
                    if entry["outcome"] == "new_commits" {
                        moved.push((prs.len(), target, found));
                    }
                    entry
                }),
                Err(why) => failed_entry(target, &why),
            };
            prs.push(entry);
        }
    }
    check_rebases(state, &before, &moved, &mut prs)?;
    if stop.is_none() {
        save_stacks(&open_now, &branches)?;
    }
    if let Some(why) = stop.filter(|_| errors.is_empty()) {
        errors.push(why);
    }
    prs.sort_by_key(|p| {
        (
            p["repo"].as_str().unwrap_or("").to_string(),
            p["pr"].as_i64(),
        )
    });
    let mut counts = Object::new();
    for (k, _) in OUTCOMES {
        let n = prs.iter().filter(|p| p["outcome"] == k).count();
        counts.insert(k.into(), json!(n));
    }
    let asked_count = prs.iter().filter(|p| p["asked"] == true).count();
    let failed = counts["error"].as_u64().unwrap_or(0) as usize;
    let result = if failed == 0 {
        "done"
    } else if failed < asked_count {
        "partial"
    } else {
        "failed"
    };
    let text = if result == "failed" {
        errors
            .first()
            .cloned()
            .unwrap_or_else(|| "GitHub returned none of the pull requests".into())
    } else {
        message(&counts)
    };
    let saved = json!({
        "format": 1,
        "started_at": fsx::iso(&started),
        "ended_at": fsx::iso(&fsx::now()),
        "result": result,
        "message": text,
        "asked": asked_count,
        "calls": calls,
        "counts": counts,
        "rate_limit": if rate.is_null() { Value::Null } else { let mut r = rate; r["cost"] = json!(cost); r },
        "errors": errors,
        "prs": prs,
        "branches": branches,
    });
    fsx::write_file(
        &folder(state).join("last.json"),
        &(fsx::pretty(&saved) + "\n"),
        false,
    )?;
    Ok(saved)
}

/// whooper sync, the command: syncs with the config's [sync] and prints what it saved, failing with
/// its message when every read failed.
pub fn command(whooper: &crate::config::Whooper) -> Result<()> {
    let settings = crate::config::read_sync(&whooper.values)?;
    let saved = sync(&whooper.state, &settings)?;
    println!("{}", fsx::pretty(&saved));
    if saved["result"] == "failed" {
        crate::fail!(
            "whooper-sync: {}",
            saved["message"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

/// The line whooper-round and whooper-run log for a sync, such as "sync: 2 merged and skipped (1
/// GitHub read)".
pub fn log_line(saved: &Value) -> String {
    let message = saved["message"].as_str().unwrap_or_default();
    match saved["result"].as_str() {
        Some("failed") => format!("sync failed: {message}"),
        _ => format!(
            "sync: {message} ({})",
            fsx::plural(
                saved["calls"].as_u64().unwrap_or(0) as usize,
                "GitHub read",
                "GitHub reads"
            )
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(head: &str, commits: &[&str]) -> Found {
        Found {
            state: "open".into(),
            head: head.into(),
            commits: commits.iter().map(|c| c.to_string()).collect(),
            base_ref: String::new(),
            head_ref: String::new(),
            fork: false,
        }
    }

    #[test]
    fn new_commits_count_those_after_the_reviewed_head() {
        assert_eq!(
            new_commits(&found("c", &["a", "b", "c"]), Some("c")),
            Some(0)
        );
        assert_eq!(
            new_commits(&found("c", &["a", "b", "c"]), Some("a")),
            Some(2)
        );
        // A force push dropped the reviewed head.
        assert_eq!(new_commits(&found("z", &["x", "z"]), Some("a")), None);
        assert_eq!(new_commits(&found("z", &["x", "z"]), None), None);
    }

    #[test]
    fn the_query_quotes_each_repo_and_aliases_each_pr() {
        let t = Target {
            repo: "example-org/example-repo".into(),
            pr: 12,
            run: PathBuf::new(),
            run_id: "r".into(),
            head: None,
        };
        let q = query(&[&t, &t]);
        assert!(q.contains(r#"p0: repository(owner: "example-org", name: "example-repo") { pullRequest(number: 12)"#), "{q}");
        assert!(q.contains("p1: repository("));
        assert!(q.contains("rateLimit { limit remaining resetAt cost }"));
    }
}
