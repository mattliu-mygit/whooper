//! whooper sync: reads, for the newest review of each PR in the lists, whether GitHub has merged or
//! closed the PR and whether it has new commits since the review, with a few batched GraphQL reads.
//! The PR's state it saves puts the review of a merged or closed PR in Done
//! (crate::decide::section); it marks nothing in the run's folder. It posts nothing. When the
//! commits since the PR's newest review change the PR's code, not a rebase that changes none, it
//! puts a review of the new head on the recheck list for the next round: a follow-up when the
//! newest review the user posted of the PR is a comment (src/follow_up.rs), else a re-review when
//! the user has not posted or removed the newest review, nor parked the PR (queue_rereview). A PR
//! whose newest review the user removed is read only when they posted that review as a comment in
//! the last REMOVED_COMMENT_DAYS days: removing a posted review means done for now, and the
//! author's next code change still gets a follow-up. It saves what it found in
//! <state>/sync/last.json, which whooper-status reads, with each PR's base and head branches, from
//! which whooper-status finds the stacks among the lists' PRs. The same reads bring each PR's
//! details for the review page's PR tab, its description, labels, and reviewers, which it saves in
//! the newest review's run folder (src/details.rs). The list of CI checks takes GitHub far longer
//! to answer, so a second set of smaller reads asks for it only for the PRs whose head or checks'
//! state changed since the list saved, or whose checks still run.
//!
//! GitHub fails a read it works on for more than about 10 seconds with HTTP 504, so a read GitHub
//! times out on is read again in two halves, down to one PR, until the sync has read for READ_SECONDS.
//!
//! For each open PR whose newest posted review is a comment, a sync also reads the PR's review threads
//! and conversation comments, in reads of their own, and puts a follow-up on the recheck list when
//! someone other than the user and no bot replied in a thread of that review, or, for a review with a
//! message, commented in the PR's conversation after it, since the PR's newest review
//! (crate::follow_up::new_replies), with no code change too.
//!
//! A sync holds an exclusive flock on <state>/sync while it runs, and whooper-select holds it too, so
//! no two syncs run at once and a sync never queues a review while a round selects its work.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::{Value, json};

use crate::base_change::{BaseNow, Merged};
use crate::config::SyncSettings;
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::status::parse_run_id;

/// PRs a GraphQL read asks about at once, without their checks' lists: on 2026-12-01, 25 of example-org/widgets's
/// PRs took GitHub about 3 seconds and 50 about 4.5, against its limit of about 10. Each PR asks for
/// its last COMMITS commits and at most 150 labels and reviewers.
const CHUNK: usize = 25;
/// PRs a read asks the checks' lists of at once: GitHub takes about 0.4 seconds a PR to list 100
/// checks, and example-org/widgets's PRs have about 140, so 10 took it 4 seconds and 20 failed with HTTP 504.
const CHECKS_CHUNK: usize = 8;
/// PRs a read asks the review threads and conversation comments of at once
/// (crate::follow_up::REPLY_FIELDS): up to 100 threads of 100 comments each and 100 conversation
/// comments is about 10,100 nodes a PR, so 8 come to about 81,000 of GitHub's 500,000.
const THREADS_CHUNK: usize = 8;
/// How long a sync may read GitHub in all, in seconds: past it, it reads no more, and the PRs left
/// fail with why, so reads GitHub keeps timing out on never hold the sync lock for long.
const READ_SECONDS: u64 = 120;
/// The commits a read lists for each PR, to count those after the reviewed head. A PR with more new
/// commits than this, or whose reviewed head a force push dropped, has new commits but no count.
const COMMITS: usize = 100;
/// A gh call that takes longer is stopped, so a hung network never holds the sync lock; GitHub itself
/// gives up on a read after about 10 seconds.
const GH_SECONDS: u64 = 30;
/// How long the look at whether PRs are still open, and at their bases, just before their reviews start
/// (look), may take: the review waits on it, and a look that fails lets the review start anyway.
const LOOK_SECONDS: u64 = 10;
/// A sync stops before its next read when GitHub's GraphQL rate limit has fewer points left than
/// this, leaving the rest for the user's own gh.
const RESERVE: i64 = 100;
/// How long after the user posted a review as a comment, by its submit.json's time, a sync still reads
/// its PR once they removed the review, so the author's code changes get follow-ups. Past it, a PR
/// whose newest review is removed is left alone, as one the user removed without posting always is,
/// so closed PRs and long-quiet ones stop costing reads.
const REMOVED_COMMENT_DAYS: u64 = 30;
/// An <owner>/<repo> GitHub allows, which a sync asks about; another fails without a read.
static VALID_REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$").unwrap());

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

/// The folder in which each whooper sync of state keeps a file named after its process ID while it
/// runs (Marked), so whooper processes lists the syncs of this state, not another's.
fn pids(state: &Path) -> PathBuf {
    folder(state).join("pids")
}

/// This process's file in pids, which goes with the value; one a killed sync left names a process
/// that no longer runs whooper sync, and the next sync removes it.
pub struct Marked(PathBuf);

impl Drop for Marked {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Marks this process as a sync of state while the value lives, removing the files of syncs that
/// no longer run.
pub fn mark(state: &Path) -> Marked {
    let dir = pids(state);
    let _ = fs::create_dir_all(&dir);
    for file in fsx::entries(&dir) {
        let pid = fsx::name_of(&file).parse::<i64>().unwrap_or_default();
        if !crate::lock::runs(pid, "whooper-sync") {
            let _ = fs::remove_file(&file);
        }
    }
    let mine = dir.join(std::process::id().to_string());
    let _ = fs::write(&mine, "");
    Marked(mine)
}

/// Whether process pid marked itself a sync of state (mark).
pub fn marked(state: &Path, pid: i64) -> bool {
    pids(state).join(pid.to_string()).is_file()
}

/// Whether a sync runs now: some process holds the sync lock, a sync or a round's select.
pub fn running(state: &Path) -> bool {
    matches!(crate::lock::try_exclusive(&folder(state)), Ok(None))
}

/// The longest a sync reads GitHub: READ_SECONDS, and a gh call that started just before they passed.
pub const LONGEST: Duration = Duration::from_secs(READ_SECONDS + GH_SECONDS);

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
/// leaving out a PR whose newest run the user removed, as the lists do, unless follows_removed; and
/// beside them each PR that has a run, by <owner>/<repo>#<pr>, those the user removed too.
fn targets(state: &Path) -> (Vec<Target>, std::collections::HashSet<String>) {
    let hold = |repo: &str, pr: i64, head: &str| crate::decide::hold_at(state, repo, pr, head);
    targets_of(
        state,
        &Holds {
            hold: &hold,
            may_follow: &|_| true,
        },
        fsx::entries(&state.join("runs"))
            .into_iter()
            .rev()
            .map(|run| {
                let item = read_object(&run.join("run.json"));
                (run, item)
            }),
    )
}

/// How targets_of reads a PR's hold and whether a sync reads a removed review's PR: from the files, as
/// a sync does, or from what whooper status already read of them.
pub struct Holds<'a> {
    /// The hold of repo's PR pr at a head (crate::decide::hold_at).
    pub hold: &'a dyn Fn(&str, i64, &str) -> crate::decide::Hold,
    /// Whether the run's review may have posted as a comment, which follows_removed reads; false only
    /// when it surely did not, which spares follows_removed's reads.
    pub may_follow: &'a dyn Fn(&Path) -> bool,
}

/// targets from the run folders, newest first, each with its run.json, as whooper status already read
/// them.
fn targets_of(
    state: &Path,
    holds: &Holds,
    runs: impl Iterator<Item = (PathBuf, Option<Object>)>,
) -> (Vec<Target>, std::collections::HashSet<String>) {
    let mut seen = std::collections::HashSet::new();
    let mut found = vec![];
    let now = SystemTime::now();
    for (run, item) in runs {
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
        if !seen.insert(key(&repo, pr)) {
            continue;
        }
        let head = str_of(&item, "head_sha").unwrap_or_default();
        if (holds.hold)(&repo, pr, head) == crate::decide::Hold::Removed
            && !((holds.may_follow)(&run) && follows_removed(state, &repo, pr, &run, now))
        {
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

/// Whether a sync reads the PR of run, its newest review, which the user removed: they posted it
/// with whooper submit as a comment, not an approval, REMOVED_COMMENT_DAYS days ago or less, and
/// did not park the PR. Removing a posted comment means done for now, not never again, so the
/// author's next code change gets a follow-up (crate::follow_up::queue); a review the user removed
/// without posting stays unread, which holds back its re-reviews.
fn follows_removed(state: &Path, repo: &str, pr: i64, run: &Path, now: SystemTime) -> bool {
    let window = Duration::from_secs(REMOVED_COMMENT_DAYS * 24 * 60 * 60);
    !crate::intent::parked(state, repo, pr)
        && crate::follow_up::commented_head(run).is_some()
        && fs::metadata(run.join("submit.json"))
            .and_then(|m| m.modified())
            .is_ok_and(|at| now.duration_since(at).unwrap_or_default() <= window)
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

/// Whether the last sync found the PR merged with this same newest run, whose folder holds the PR's
/// details: merging is final, so a sync does not ask again. A
/// merged PR's review with no details yet is asked about once more, so it shows its description too.
fn known_merged(entry: Option<&Object>, target: &Target) -> bool {
    entry.is_some_and(|e| {
        str_of(e, "state") == Some("merged") && str_of(e, "run_id") == Some(&target.run_id)
    }) && crate::details::saved(&target.run)
}

/// How many PRs a sync would ask GitHub about now, for the page's "Syncing 6 PRs…", from the run
/// folders as targets_of takes them.
pub fn to_ask(
    state: &Path,
    holds: &Holds,
    runs: impl Iterator<Item = (PathBuf, Option<Object>)>,
) -> usize {
    let previous = previous(state);
    targets_of(state, holds, runs)
        .0
        .iter()
        .filter(|t| !known_merged(previous.get(&key(&t.repo, t.pr)), t))
        .count()
}

/// The GraphQL read of fields of each PR in chunk, each under the alias p<index>, with the rate limit.
fn query_of(chunk: &[&Target], fields: &str) -> String {
    let mut text = String::from("query {\n  rateLimit { limit remaining resetAt cost }\n");
    for (i, target) in chunk.iter().enumerate() {
        let (owner, name) = target.repo.split_once('/').unwrap_or_default();
        text.push_str(&format!(
            "  p{i}: repository(owner: {}, name: {}) {{ pullRequest(number: {}) {{ {fields} }} }}\n",
            json!(owner),
            json!(name),
            target.pr,
        ));
    }
    text.push('}');
    text
}

/// The read of the PRs in chunk: each one's state, head, commits, and branches, and its details but
/// the checks' list.
fn query(chunk: &[&Target]) -> String {
    query_of(
        chunk,
        &format!(
            "state headRefOid baseRefName headRefName isCrossRepository commits(last: {COMMITS}) {{ nodes {{ commit {{ oid }} }} }} {} {}",
            crate::details::FIELDS,
            crate::details::CHECKS_STATE
        ),
    )
}

/// The read of the checks' list of each PR in chunk.
fn checks_query(chunk: &[&Target]) -> String {
    query_of(chunk, crate::details::CHECKS)
}

/// The read of the review threads and conversation comments of each PR in chunk.
fn threads_query(chunk: &[&Target]) -> String {
    query_of(chunk, crate::follow_up::REPLY_FIELDS)
}

/// The new replies to the user's posted comment (crate::follow_up::new_replies) of each PR of open, the
/// open PRs a sync read, by <owner>/<repo>#<pr>, where login is the user and bots [github]
/// review_bots; it reads the threads only of those
/// whose newest posted review is a comment (follow_up::watches), so most syncs read none. A PR whose
/// threads couldn't be read has none; read_all logged why.
fn read_replies(
    reads: &mut Reads,
    state: &Path,
    bots: &[String],
    login: &str,
    open: &[&Target],
) -> Result<HashMap<String, crate::follow_up::NewReplies>> {
    let mut found = HashMap::new();
    if open.is_empty() {
        return Ok(found);
    }
    let posted = crate::follow_up::posted_prs(state);
    let watched: Vec<&Target> = open
        .iter()
        .copied()
        .filter(|t| {
            posted.contains(&(t.repo.clone(), t.pr)) && crate::follow_up::watches(state, &t.run)
        })
        .collect();
    if watched.is_empty() {
        return Ok(found);
    }
    for (target, answer) in reads.read_all(
        &watched,
        THREADS_CHUNK,
        threads_query,
        "the review threads of ",
    )? {
        if let Some(replies) = answer
            .ok()
            .and_then(|pr| crate::follow_up::new_replies(state, &target.run, &pr, bots, login))
        {
            found.insert(key(&target.repo, target.pr), replies);
        }
    }
    Ok(found)
}

/// Why a whole gh read failed: GitHub gave up on it or gh's time ran out, which a smaller read may
/// pass; the rate limit is used up, which stops the sync; or anything else.
#[derive(PartialEq)]
enum Failure {
    TooSlow,
    RateLimited,
    Other,
}

/// What one gh read returned: the response, or why the whole read failed.
enum Read {
    Answer(Value),
    Failed { why: String, failure: Failure },
}

/// The first line of text, without the HTML page GitHub sends with an HTTP error, which gh prints
/// right after its own words on the same line, such as "gh: HTTP 504<!DOCTYPE html>".
fn first_line(text: &str) -> &str {
    let line = text.trim().lines().next().unwrap_or_default();
    let html = Regex::new(r"(?i)<!doctype|<html").unwrap();
    html.find(line).map_or(line, |m| &line[..m.start()]).trim()
}

/// Runs query with gh, stopping gh after seconds.
fn read(query: &str, seconds: u64) -> Result<Read> {
    let captured = crate::proc::run_captured(
        Command::new("gh").args(["api", "graphql", "-f", &format!("query={query}")]),
        Some(Duration::from_secs(seconds)),
    )?;
    crate::proc::check()?;
    // gh prints GitHub's answer even when it exits 1 for errors inside it, such as one PR not found.
    if let Ok(answer) = serde_json::from_str::<Value>(captured.out.trim())
        && answer.get("data").is_some_and(Value::is_object)
    {
        return Ok(Read::Answer(answer));
    }
    // GitHub answers a read it gave up on with HTTP 502 or 504, or with data null and an error
    // that says it timed out.
    let said: Vec<String> = serde_json::from_str::<Value>(captured.out.trim())
        .ok()
        .and_then(|answer| answer["errors"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|e| e["message"].as_str().map(String::from))
        .collect();
    let why = if captured.code.is_none() {
        format!("gh api graphql took longer than {seconds} seconds")
    } else if !said.is_empty() {
        said.join("; ")
    } else {
        [&captured.err, &captured.out]
            .into_iter()
            .map(|text| first_line(text))
            .find(|line| !line.is_empty())
            .unwrap_or("gh api graphql failed")
            .to_string()
    };
    let failure = if Regex::new(r"(?i)rate limit").unwrap().is_match(&why) {
        Failure::RateLimited
    } else if captured.code.is_none()
        || Regex::new(r"(?i)HTTP 50[234]|timeout|timed out")
            .unwrap()
            .is_match(&why)
    {
        Failure::TooSlow
    } else {
        Failure::Other
    };
    Ok(Read::Failed { why, failure })
}

/// A sync's GitHub reads so far: how many it made, the points they cost, the rate limit the last
/// left, why each read that failed for good failed, and why the sync reads no more, if it doesn't.
struct Reads {
    calls: usize,
    cost: i64,
    rate: Value,
    errors: Vec<String>,
    stop: Option<String>,
    until: Instant,
}

impl Reads {
    fn new() -> Reads {
        Reads {
            calls: 0,
            cost: 0,
            rate: Value::Null,
            errors: vec![],
            stop: None,
            until: Instant::now() + Duration::from_secs(READ_SECONDS),
        }
    }

    /// Reads each of targets with query, size PRs a read, and returns each one's pullRequest, or why
    /// it couldn't be read. A read GitHub gave up on is read again as two halves, the first half
    /// first, down to one PR. Once the rate limit has fewer than RESERVE points left, or the reads
    /// took READ_SECONDS, the PRs left are not read. Each read that fails logs one line, which names
    /// what it read as what, such as "the checks of ", then the PRs.
    fn read_all<'a>(
        &mut self,
        targets: &[&'a Target],
        size: usize,
        query: fn(&[&Target]) -> String,
        what: &str,
    ) -> Result<Vec<(&'a Target, std::result::Result<Value, String>)>> {
        let mut chunks: VecDeque<Vec<&'a Target>> =
            targets.chunks(size).map(<[_]>::to_vec).collect();
        let mut out = vec![];
        let mut not_read = 0;
        while let Some(chunk) = chunks.pop_front() {
            if self.stop.is_none() && Instant::now() >= self.until {
                self.stop = Some(format!(
                    "not read: the sync read GitHub for {READ_SECONDS} seconds"
                ));
            }
            if let Some(why) = &self.stop {
                not_read += chunk.len();
                out.extend(chunk.iter().map(|t| (*t, Err(why.clone()))));
                continue;
            }
            self.calls += 1;
            match read(&query(&chunk), GH_SECONDS)? {
                Read::Answer(answer) => {
                    self.count(&answer);
                    for (i, target) in chunk.iter().enumerate() {
                        out.push((*target, pull_request(&answer, &format!("p{i}"))));
                    }
                }
                Read::Failed { why, failure } if failure == Failure::TooSlow && chunk.len() > 1 => {
                    let (first, second) = chunk.split_at(chunk.len().div_ceil(2));
                    eprintln!(
                        "whooper-sync: couldn't read {what}{}: {why}; reading them again as {} and {}",
                        named(&chunk),
                        first.len(),
                        second.len()
                    );
                    chunks.push_front(second.to_vec());
                    chunks.push_front(first.to_vec());
                }
                Read::Failed { why, failure } => {
                    eprintln!("whooper-sync: couldn't read {what}{}: {why}", named(&chunk));
                    self.errors.push(why.clone());
                    if failure == Failure::RateLimited {
                        self.stop = Some(format!("not read: {why}"));
                    }
                    out.extend(chunk.iter().map(|t| (*t, Err(why.clone()))));
                }
            }
        }
        if let Some(why) = self.stop.as_ref().filter(|_| not_read > 0) {
            eprintln!(
                "whooper-sync: didn't read {what}{}: {}",
                fsx::plural(not_read, "PR", "PRs"),
                why.strip_prefix("not read: ").unwrap_or(why)
            );
        }
        Ok(out)
    }

    /// Adds a read's cost and keeps the rate limit it left, stopping the reads when few points are left.
    fn count(&mut self, answer: &Value) {
        let limit = &answer["data"]["rateLimit"];
        if !limit.is_object() {
            return;
        }
        self.cost += limit["cost"].as_i64().unwrap_or(0);
        self.rate = json!({"limit": limit["limit"], "remaining": limit["remaining"], "reset_at": limit["resetAt"]});
        if limit["remaining"].as_i64().is_some_and(|r| r < RESERVE) {
            self.stop = Some(format!(
                "not read: GitHub's rate limit has {} points left until {}",
                limit["remaining"],
                limit["resetAt"].as_str().unwrap_or("its reset")
            ));
        }
    }
}

/// The PRs of a read in a log line, such as "25 PRs, example-org/example-repo#11 to #40".
fn named(chunk: &[&Target]) -> String {
    match chunk {
        [one] => key(&one.repo, one.pr),
        [first, .., last] => format!(
            "{} PRs, {} to {}",
            chunk.len(),
            key(&first.repo, first.pr),
            if last.repo == first.repo {
                format!("#{}", last.pr)
            } else {
                key(&last.repo, last.pr)
            }
        ),
        [] => "no PRs".into(),
    }
}

/// The pullRequest under alias in a response, or why there is none, such as a repo the user cannot see.
fn pull_request(answer: &Value, alias: &str) -> std::result::Result<Value, String> {
    let pr = &answer["data"][alias]["pullRequest"];
    if pr.is_object() {
        return Ok(pr.clone());
    }
    let said: Vec<&str> = answer["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["path"][0] == alias)
        .filter_map(|e| e["message"].as_str())
        .collect();
    Err(if said.is_empty() {
        "GitHub returned no such pull request".into()
    } else {
        said.join("; ")
    })
}

/// Whether a sync reads pr's list of checks: when GitHub has checks on its head and the saved details
/// hold no list of them at that head with that overall state, or they still run, as the list changes
/// while they do. A failed check rerun that failed again leaves the head and state as they were, so
/// its list waits for the PR tab's Refresh.
fn needs_checks(saved: Option<&Object>, pr: &Value) -> bool {
    let commit = &pr["checksAt"]["nodes"][0]["commit"];
    let Some(state) = commit["statusCheckRollup"]["state"].as_str() else {
        return false;
    };
    let state = state.to_lowercase();
    let same = saved.is_some_and(|s| {
        s.get("head_sha") == Some(&commit["oid"])
            && s.get("checks").and_then(|c| c["state"].as_str()) == Some(&state)
    });
    !same || matches!(state.as_str(), "pending" | "expected")
}

/// What GitHub said of one PR: its state, head, recent commits, oldest first, base and head
/// branches, and whether its head branch is in a fork.
#[derive(Clone)]
struct Found {
    state: String,
    head: String,
    commits: Vec<String>,
    base_ref: String,
    head_ref: String,
    fork: bool,
}

/// What a pullRequest of query says of the PR, or why it says nothing.
fn found(pr: &Value) -> std::result::Result<Found, String> {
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

/// The entry a sync saves for one PR's newest review, given what GitHub said.
fn apply(target: &Target, found: &Found) -> Object {
    let count = new_commits(found, target.head.as_deref());
    let moved = target.head.as_deref() != Some(&found.head);
    let outcome = match found.state.as_str() {
        "merged" => "merged",
        "closed" => "closed",
        _ if moved => "new_commits",
        _ => "open",
    };
    json!({
        "repo": target.repo, "pr": target.pr, "run_id": target.run_id, "asked": true,
        "state": found.state, "head_sha": found.head, "reviewed_head": target.head,
        "new_commits": if found.state == "open" { json!(count) } else { Value::Null },
        "outcome": outcome, "error": null,
    })
    .as_object()
    .cloned()
    .unwrap()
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
        item.remove(crate::base_change::FIELD);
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

/// The reason a re-review's work item gives, which the review page shows.
const REREVIEW_REASON: &str = "New commits changed the code since this PR's last review, which you have not posted, so this run reviews the PR again.";

/// For a PR whose new commits change its code (the caller checked), puts a re-review on the recheck
/// list: the newest review's work item, of the same kind, at found's head and against the base
/// branch the PR has now. None when the user posted that review, as a follow-up (crate::follow_up)
/// or nothing comes after a posted comment or approval; when they parked the PR (sync reads no PR
/// whose newest review they removed without posting it); when it is a follow-up, which
/// follow_up::queue covers; or when whooper request queued it without --rereview, as an agent asks
/// for one review of its own PR, and asks again when it wants another: its rereview is false
/// (crate::request::REREVIEW). At most one per head: none once a record at the new head and kind
/// exists, as after a review there, or when the list holds the PR at that head or for another kind
/// of work, such as a follow-up (work::list_new_head). Select then holds it as any listed item: no
/// round starts outside the schedule's hours or while paused. Returns whether it listed one.
fn queue_rereview(state: &Path, target: &Target, found: &Found) -> Result<bool> {
    let Some(mut item) = read_object(&target.run.join("run.json")) else {
        return Ok(false);
    };
    let posted = read_object(&target.run.join("submit.json"))
        .is_some_and(|s| str_of(&s, "status") == Some("posted"));
    let kind = str_of(&item, "kind");
    let asked_once = crate::request::runs_once(&item);
    if posted
        || asked_once
        || crate::intent::parked(state, &target.repo, target.pr)
        || kind.is_none_or(|k| k == crate::follow_up::KIND)
    {
        return Ok(false);
    }
    item.insert("head_sha".into(), json!(found.head));
    item.insert("base_ref".into(), json!(found.base_ref));
    item.insert("reason".into(), json!(REREVIEW_REASON));
    item.insert(crate::settle::QUEUED_BY.into(), json!(crate::settle::SYNC));
    // The parent's head a request reviewed against, and Review anyway's full review, hold only at
    // the head they were asked at.
    item.remove("base_sha");
    item.remove(crate::base_change::FIELD);
    item.remove("force_full");
    if crate::work::record_path(state, &item).exists() {
        return Ok(false);
    }
    crate::work::list_new_head(state, &item)
}

fn failed_entry(target: &Target, why: &str) -> Value {
    json!({"repo": target.repo, "pr": target.pr, "run_id": target.run_id, "asked": true,
           "state": null, "head_sha": null, "reviewed_head": target.head, "new_commits": null,
           "outcome": "error", "error": why})
}

/// The outcomes a sync counts, in the order its message names them.
const OUTCOMES: [(&str, &str); 7] = [
    ("merged", "merged"),
    ("closed", "closed"),
    ("new_commits", "with new commits"),
    ("rebased", "rebased with no change to their own lines"),
    ("error", "couldn't be read"),
    ("open", "open"),
    ("not_asked", "known merged, not asked"),
];

/// The sync's one-line summary, such as "82 merged, 2 closed, 1 with new commits": each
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

/// Saves the details of each PR read, as pr-details.json in its review's run folder, with its checks'
/// list read again in reads of their own when needs_checks says it may have changed, else as saved.
/// A PR whose checks couldn't be read keeps the pr-details.json it had, so a merged PR with none is
/// asked about again by the next sync, and the page reads one when it opens the review.
fn save_details(reads: &mut Reads, read_prs: Vec<(&Target, Value)>) -> Result<()> {
    let saved: Vec<Option<Object>> = read_prs
        .iter()
        .map(|(t, _)| read_object(&t.run.join(crate::details::FILE)))
        .collect();
    let stale: Vec<&Target> = read_prs
        .iter()
        .zip(&saved)
        .filter(|((_, pr), saved)| needs_checks(saved.as_ref(), pr))
        .map(|((t, _), _)| *t)
        .collect();
    let mut checks: HashMap<String, std::result::Result<Value, String>> = reads
        .read_all(&stale, CHECKS_CHUNK, checks_query, "the checks of ")?
        .into_iter()
        .map(|(t, answer)| (key(&t.repo, t.pr), answer))
        .collect();
    for ((target, mut pr), saved) in read_prs.into_iter().zip(saved) {
        let name = key(&target.repo, target.pr);
        let mut details = match checks.remove(&name) {
            Some(Ok(read)) => {
                pr["checksAt"] = read["checksAt"].clone();
                crate::details::details_of(&pr)
            }
            // read_all logged why.
            Some(Err(_)) => continue,
            None => {
                let mut details = crate::details::details_of(&pr);
                // needs_checks found the saved list is of this head and state, or GitHub has no checks.
                if let Some(list) = saved.as_ref().and_then(|s| s.get("checks"))
                    && details["checks"]["state"].is_string()
                {
                    details["checks"] = list.clone();
                }
                details
            }
        };
        if let Some(d) = details.as_object_mut() {
            d.remove("body_html");
        }
        if let Err(e) = crate::details::write(&target.run, &details) {
            eprintln!(
                "whooper-sync: couldn't save {name}'s PR details: {}",
                e.message
            );
        }
    }
    Ok(())
}

/// For each PR at prs[i] whose new commits change its code, puts the next review on the recheck list,
/// marking its entry: a follow-up (crate::follow_up::queue), else a re-review (queue_rereview). Then
/// for each open PR of open with new replies in its posted comment's threads (replies, by
/// <owner>/<repo>#<pr>), marks its entry's new_replies, and when no follow-up was queued for it, puts
/// one on the list for the replies (follow_up::queue_replies); a code change and replies at once get
/// the one follow-up, which checks both. Returns how many follow-ups and re-reviews it queued.
fn queue_next_reviews(
    state: &Path,
    moved: &[(usize, &Target, Found)],
    open: &[(usize, &Target, Found)],
    replies: &HashMap<String, crate::follow_up::NewReplies>,
    prs: &mut [Value],
) -> Result<(usize, usize)> {
    let (mut follow_ups, mut rereviews) = (0, 0);
    for (i, target, found) in moved {
        if prs[*i]["outcome"] != "new_commits" || prs[*i]["code_change"] != true {
            continue;
        }
        let new = replies.get(&key(&target.repo, target.pr));
        if crate::follow_up::queue(state, &target.run, &found.head, &found.base_ref, new)? {
            prs[*i]["follow_up_queued"] = json!(true);
            follow_ups += 1;
        } else if queue_rereview(state, target, found)? {
            prs[*i]["rereview_queued"] = json!(true);
            rereviews += 1;
        }
    }
    for (i, target, found) in open {
        let Some(new) = replies.get(&key(&target.repo, target.pr)) else {
            continue;
        };
        prs[*i]["new_replies"] = json!(new.count);
        if prs[*i]["follow_up_queued"] != true
            && crate::follow_up::queue_replies(
                state,
                &target.run,
                &found.head,
                &found.base_ref,
                new,
            )?
        {
            prs[*i]["follow_up_queued"] = json!(true);
            follow_ups += 1;
        }
    }
    Ok((follow_ups, rereviews))
}

/// Saves since.json, what the new commits change of the review (src/since.rs), for each PR at prs[i]
/// whose new commits change its code, unless one is saved at that head already.
fn save_since(moved: &[(usize, &Target, Found)], prs: &[Value]) -> Result<()> {
    let targets: Vec<crate::since::Target> = moved
        .iter()
        .filter(|(i, ..)| prs[*i]["outcome"] == "new_commits" && prs[*i]["code_change"] == true)
        .filter_map(|(_, target, found)| {
            let since = target.head.clone()?;
            crate::since::saved_for(&target.run, &since, &found.head)
                .is_none()
                .then(|| crate::since::Target {
                    run: target.run.clone(),
                    repo: target.repo.clone(),
                    since,
                    head: found.head.clone(),
                    base_ref: found.base_ref.clone(),
                })
        })
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    crate::since::refresh(&targets)
}

/// The read of one PR's head for whooper sync --run: what found takes, without the PR's details.
fn head_query(chunk: &[&Target]) -> String {
    query_of(
        chunk,
        &format!(
            "state headRefOid baseRefName headRefName isCrossRepository commits(last: {COMMITS}) {{ nodes {{ commit {{ oid }} }} }}"
        ),
    )
}

/// Saves entry, one PR's as check_one found it, and branch, its branches, in last.json in place of
/// the PR's, keeping the rest; before any sync, in a last.json of that one PR, as a sync of it
/// that read GitHub calls times would save.
fn save_one(
    state: &Path,
    target: &Target,
    entry: &Value,
    branch: Value,
    calls: usize,
) -> Result<()> {
    let mut saved = last(state).unwrap_or_else(|| {
        let mut counts = Object::new();
        for (k, _) in OUTCOMES {
            counts.insert(k.into(), json!(usize::from(entry["outcome"] == k)));
        }
        let now = fsx::iso(&fsx::now());
        json!({"format": 1, "started_at": now, "ended_at": now, "result": "done",
               "message": message(&counts), "asked": 1, "calls": calls, "counts": counts,
               "rate_limit": null, "errors": [], "prs": [], "branches": {}})
        .as_object()
        .cloned()
        .unwrap()
    });
    let mut listed: Vec<Value> = saved
        .get("prs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    listed.retain(|p| !(p["repo"] == target.repo && p["pr"] == target.pr));
    listed.push(entry.clone());
    listed.sort_by_key(|p| {
        (
            p["repo"].as_str().unwrap_or("").to_string(),
            p["pr"].as_i64(),
        )
    });
    saved.insert("prs".into(), Value::Array(listed));
    if !saved.get("branches").is_some_and(Value::is_object) {
        saved.insert("branches".into(), json!({}));
    }
    saved["branches"][key(&target.repo, target.pr)] = branch;
    eevee_os::fs::write_atomic(
        &folder(state).join("last.json"),
        (fsx::pretty(&Value::Object(saved)) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// whooper sync --run <run-id>: reads run's PR's state and head now, with one small GraphQL read, and
/// its review threads with another when its newest posted review is a comment, as
/// the page does when it opens the review, and saves what it found in last.json the way a sync does
/// for that PR: its entry and branches replace the PR's, and the review is marked, its rebase checked,
/// a follow-up or re-review queued, and since.json saved as a sync would. The rest of last.json stays, its counts
/// and message those of the last whole sync. It reads GitHub before it takes the sync lock and saves
/// nothing while a sync or select holds that lock, since that sync saves the PR itself. Returns
/// {run_id, checked, why, entry}: checked false with why for a run that is not its PR's newest, one
/// the user removed (unless follows_removed), a merged PR's, or one a sync holds the lock over; fails
/// when GitHub's read fails.
pub fn check_one(state: &Path, settings: &SyncSettings, run_id: &str) -> Result<Value> {
    crate::status::run_dir(state, run_id, "whooper-sync")?;
    let not_checked =
        |why: &str| Ok(json!({"run_id": run_id, "checked": false, "why": why, "entry": null}));
    let (all, _) = targets(state);
    let Some(target) = all.iter().find(|t| t.run_id == run_id) else {
        return not_checked("not the newest review of its PR in the lists");
    };
    if known_merged(previous(state).get(&key(&target.repo, target.pr)), target) {
        return not_checked("the PR is merged");
    }
    if !VALID_REPO.is_match(&target.repo) {
        crate::fail!("whooper-sync: the repo's name is not one GitHub allows");
    }
    let mut reads = Reads::new();
    // read_all answers each target it is given, so one here.
    let (_, answer) = reads.read_all(&[target], 1, head_query, "")?.remove(0);
    let found = match answer.and_then(|pr| found(&pr)) {
        Ok(found) => found,
        Err(why) => crate::fail!(
            "whooper-sync: couldn't read {}: {why}",
            key(&target.repo, target.pr)
        ),
    };
    let open: Vec<&Target> = if found.state == "open" {
        vec![target]
    } else {
        vec![]
    };
    let replies = read_replies(&mut reads, state, &settings.bots, &settings.login, &open)?;
    let Some(_held) = crate::lock::try_exclusive(&folder(state))? else {
        return not_checked("a sync runs now, which saves what it finds");
    };
    let before = previous(state);
    let entry = apply(target, &found);
    let branch = json!({"state": found.state, "base_ref": found.base_ref,
                        "head_ref": found.head_ref, "fork": found.fork});
    let mut prs = vec![Value::Object(entry)];
    let open: Vec<(usize, &Target, Found)> = open.iter().map(|t| (0, *t, found.clone())).collect();
    let moved = if prs[0]["outcome"] == "new_commits" {
        vec![(0, target, found)]
    } else {
        vec![]
    };
    check_rebases(state, &before, &moved, &mut prs)?;
    queue_next_reviews(state, &moved, &open, &replies, &mut prs)?;
    save_since(&moved, &prs)?;
    let mut entry = prs.pop().unwrap_or_default();
    // Its own time, so the head it read counts as newer than a poll's since the last whole sync.
    entry["checked_at"] = json!(fsx::iso(&fsx::now()));
    save_one(state, target, &entry, branch, reads.calls)?;
    Ok(json!({"run_id": run_id, "checked": true, "why": null, "entry": entry}))
}

/// What look found of a PR as its review is about to start: its repo, number, state (open, merged, or
/// closed), head, and base, and, when asked, the Unix time of its newest activity
/// (crate::settle::activity).
#[derive(Clone)]
pub struct Look {
    pub repo: String,
    pub pr: i64,
    pub state: String,
    pub head: String,
    pub base: BaseNow,
    pub activity: Option<i64>,
}

/// A PR look asks about: its repo, number, and the base branch its review was queued against, from
/// which look also asks for the newest PR GitHub merged (crate::base_change::Merged), and whether to
/// read its activity too, for a review that waits for its PR to settle (src/settle.rs).
pub struct Asked {
    pub repo: String,
    pub pr: i64,
    pub base_ref: String,
    pub activity: bool,
}

/// The look of the PRs in chunk: each one's state, head, commits, and branches as head_query reads
/// them, its base's commit and the open PR whose head branch the base is with that PR's head, the
/// repo's trunk, and the newest PR merged from the branch its review was queued against; and when
/// asked, what crate::settle::ACTIVITY_FIELDS reads.
fn look_query(chunk: &[&Asked]) -> String {
    let mut text = String::from("query {\n  rateLimit { limit remaining resetAt cost }\n");
    for (i, asked) in chunk.iter().enumerate() {
        let (owner, name) = asked.repo.split_once('/').unwrap_or_default();
        let merged = if asked.base_ref.is_empty() {
            String::new()
        } else {
            format!(
                " merged: pullRequests(headRefName: {}, states: MERGED, first: 1, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ number headRefOid baseRefName }} }}",
                json!(asked.base_ref)
            )
        };
        let activity = if asked.activity {
            format!(" {}", crate::settle::ACTIVITY_FIELDS)
        } else {
            String::new()
        };
        text.push_str(&format!(
            "  p{i}: repository(owner: {}, name: {}) {{ defaultBranchRef {{ name }} pullRequest(number: {}) {{ state headRefOid baseRefName headRefName isCrossRepository commits(last: {COMMITS}) {{ nodes {{ commit {{ oid }} }} }} baseRefOid baseRef {{ associatedPullRequests(states: OPEN, first: 2) {{ nodes {{ number headRefOid }} }} }}{activity} }}{merged} }}\n",
            json!(owner),
            json!(name),
            asked.pr,
        ));
    }
    text.push('}');
    text
}

/// The base of the PR asked, pr, as a look's answer under repo, the alias of its repository, gives it.
fn base_now(repo: &Value, pr: &Value, asked: &Asked, found: &Found) -> BaseNow {
    let merged = &repo["merged"]["nodes"][0];
    let parent = pr["baseRef"]["associatedPullRequests"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|n| n["number"].as_i64().is_some_and(|n| n != asked.pr));
    BaseNow {
        base_ref: found.base_ref.clone(),
        base_oid: pr["baseRefOid"].as_str().map(String::from),
        trunk: repo["defaultBranchRef"]["name"].as_str().map(String::from),
        parent: parent.and_then(|n| n["number"].as_i64()),
        parent_head: parent.and_then(|n| n["headRefOid"].as_str().map(String::from)),
        merged: match (
            merged["number"].as_i64(),
            merged["headRefOid"].as_str(),
            merged["baseRefName"].as_str(),
        ) {
            (Some(pr), Some(head), Some(into)) => Some(Merged {
                pr,
                head: head.into(),
                into: into.into(),
            }),
            _ => None,
        },
    }
}

/// Reads each PR of asked as GitHub has it now, as its review is about to start, with one small read
/// of at most CHUNK PRs that gh gets LOOK_SECONDS for, and returns what it found of each PR GitHub
/// answered for: its state, head, and base (crate::base_change), and its activity where asked, without
/// the user's and settings.bots' (crate::settle::activity). A read that failed returns why, so the
/// caller starts the reviews as before. Each merged or closed PR with a review in the lists is saved in
/// last.json as check_one saves it, which puts its newest review in Done as a sync would, unless a
/// sync holds the sync lock, since that sync saves it.
pub fn look(
    state: &Path,
    settings: &SyncSettings,
    asked: &[Asked],
) -> std::result::Result<Vec<Look>, String> {
    let asked: Vec<&Asked> = asked
        .iter()
        .filter(|a| VALID_REPO.is_match(&a.repo))
        .collect();
    let (mut looks, mut closed) = (vec![], vec![]);
    for chunk in asked.chunks(CHUNK) {
        let answer = match read(&look_query(chunk), LOOK_SECONDS).map_err(|e| e.message)? {
            Read::Answer(answer) => answer,
            Read::Failed { why, .. } => return Err(why),
        };
        for (i, asked) in chunk.iter().enumerate() {
            let alias = format!("p{i}");
            let Ok(pr) = pull_request(&answer, &alias) else {
                continue;
            };
            let Ok(found) = found(&pr) else {
                continue;
            };
            looks.push(Look {
                repo: asked.repo.clone(),
                pr: asked.pr,
                state: found.state.clone(),
                head: found.head.clone(),
                base: base_now(&answer["data"][&alias], &pr, asked, &found),
                activity: asked
                    .activity
                    .then(|| crate::settle::activity(&pr, &settings.bots, &settings.login))
                    .flatten(),
            });
            if found.state != "open" {
                closed.push((asked.repo.clone(), asked.pr, found));
            }
        }
    }
    if !closed.is_empty()
        && let Err(e) = save_closed(state, &closed)
    {
        eprintln!(
            "whooper: couldn't save what GitHub said of the merged or closed PRs: {}",
            e.message
        );
    }
    Ok(looks)
}

/// Saves each merged or closed PR of look with a review in the lists in last.json, as check_one
/// does: its entry (apply) and branches replace the PR's. It saves
/// nothing while a sync or select holds the sync lock.
fn save_closed(state: &Path, closed: &[(String, i64, Found)]) -> Result<()> {
    fs::create_dir_all(folder(state))?;
    let Some(_held) = crate::lock::try_exclusive(&folder(state))? else {
        return Ok(());
    };
    let (all, _) = targets(state);
    for (repo, pr, found) in closed {
        let Some(target) = all.iter().find(|t| t.repo == *repo && t.pr == *pr) else {
            continue;
        };
        let mut entry = Value::Object(apply(target, found));
        entry["checked_at"] = json!(fsx::iso(&fsx::now()));
        let branch = json!({"state": found.state, "base_ref": found.base_ref,
                            "head_ref": found.head_ref, "fork": found.fork});
        save_one(state, target, &entry, branch, 1)?;
    }
    Ok(())
}

/// whooper sync: reads the PRs, queues their reviews, saves last.json, and returns what it saves.
/// It fails, after saving, when every read failed.
pub fn sync(state: &Path, settings: &SyncSettings) -> Result<Value> {
    let _held = lock(state)?;
    let started = fsx::now();
    let before = previous(state);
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
    let mut reads = Reads::new();
    let (asked, invalid): (Vec<&Target>, Vec<&Target>) = asking
        .into_iter()
        .partition(|t| VALID_REPO.is_match(&t.repo));
    for target in invalid {
        prs.push(failed_entry(
            target,
            "the repo's name is not one GitHub allows",
        ));
    }
    let mut moved: Vec<(usize, &Target, Found)> = vec![];
    // The PRs this sync read that are open, whose stacks it may read again and whose threads it reads
    // for new replies.
    let mut open_now: Vec<(usize, &Target, Found)> = vec![];
    // Each PR this sync read, with its pullRequest, whose details it saves once it has their checks.
    let mut read_prs: Vec<(&Target, Value)> = vec![];
    for (target, answer) in reads.read_all(&asked, CHUNK, query, "")? {
        let (found, pr) = match answer.and_then(|pr| Ok((found(&pr)?, pr))) {
            Ok(read) => read,
            Err(why) => {
                prs.push(failed_entry(target, &why));
                continue;
            }
        };
        // The description now, while GitHub's signed addresses of its images hold.
        if let Err(e) = crate::description::save(
            &target.run,
            &pr["body"],
            pr["bodyHTML"].as_str().unwrap_or_default(),
            crate::description::Images::KeepForSameBody,
        ) {
            eprintln!(
                "whooper-sync: couldn't save {}'s description: {}",
                key(&target.repo, target.pr),
                e.message
            );
        }
        branches.insert(
            key(&target.repo, target.pr),
            json!({"state": found.state, "base_ref": found.base_ref,
                   "head_ref": found.head_ref, "fork": found.fork}),
        );
        let entry = apply(target, &found);
        let i = prs.len();
        if found.state == "open" {
            open_now.push((i, target, found.clone()));
        }
        prs.push(Value::Object(entry));
        if prs[i]["outcome"] == "new_commits" {
            moved.push((i, target, found));
        }
        read_prs.push((target, pr));
    }
    save_details(&mut reads, read_prs)?;
    let open_targets: Vec<&Target> = open_now.iter().map(|(_, t, _)| *t).collect();
    let replies = read_replies(
        &mut reads,
        state,
        &settings.bots,
        &settings.login,
        &open_targets,
    )?;
    check_rebases(state, &before, &moved, &mut prs)?;
    let (follow_ups, rereviews) = queue_next_reviews(state, &moved, &open_now, &replies, &mut prs)?;
    save_since(&moved, &prs)?;
    if reads.stop.is_none() {
        save_stacks(&open_targets, &branches)?;
    }
    let Reads {
        calls,
        cost,
        rate,
        mut errors,
        stop,
        ..
    } = reads;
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
        let queued = [
            (follow_ups, "follow-up", "follow-ups"),
            (rereviews, "re-review", "re-reviews"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!(", {} queued", fsx::plural(n, one, many)));
        std::iter::once(message(&counts)).chain(queued).collect()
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
    eevee_os::fs::write_atomic(
        &folder(state).join("last.json"),
        (fsx::pretty(&saved) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(saved)
}

/// whooper sync, the command: syncs with the config's [sync] and prints what it saved, failing with
/// its message when every read failed; with --run, checks only that review's PR (check_one). A sync
/// the user runs, bin/whooper sync, then starts the recheck list's items a round would start, the
/// re-reviews and follow-ups it queued among them, whatever the [schedule] hours (start_queued); whooper
/// run's own syncs start only the re-reviews and follow-ups syncs queued (Starts::Synced) within the
/// hours and while not paused, and none (Starts::None) otherwise, leaving them to its rounds; a sync
/// whose every read failed starts none, since their reviews would read GitHub too.
pub fn command(whooper: &crate::config::Whooper, run: Option<&str>, starts: Starts) -> Result<()> {
    let _marked = mark(&whooper.state);
    let settings = crate::config::read_sync(&whooper.values)?;
    if let Some(run_id) = run {
        println!(
            "{}",
            fsx::pretty(&check_one(&whooper.state, &settings, run_id)?)
        );
        return Ok(());
    }
    let mut saved = sync(&whooper.state, &settings)?;
    if starts != Starts::None && saved["result"] != "failed" {
        saved["start"] = start_queued(whooper, starts)?;
    }
    println!("{}", fsx::pretty(&saved));
    if saved["result"] == "failed" {
        crate::fail!(
            "whooper-sync: {}",
            saved["message"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

/// Which of the recheck list's items whooper sync starts once it synced.
#[derive(Clone, Copy, PartialEq)]
pub enum Starts {
    /// Every item a round would start now, as for a sync the user runs.
    All,
    /// Only the re-reviews and follow-ups a sync queued (crate::settle::QUEUED_BY), as for whooper
    /// run's own syncs within the [schedule] hours, which leave failed reviews' retries and the reviews
    /// a cause held back to the rounds.
    Synced,
    /// None, as for whooper run's own syncs outside the hours or while paused.
    None,
}

/// Starts the recheck list's items a round would start now (crate::round::start_listed), of those
/// starts names, and says so as
/// {reviews, words}: reviews, each started item's {repo, pr, kind, head_sha, start}, start one of
/// started, waits, settles (it waits for its PR to settle, src/settle.rs), paused, stopped, or pending;
/// words, what whooper sync's output adds, such as "started 2 re-reviews and 1 follow-up", "1 follow-up
/// queued until activity on the PR settles", or "3 re-reviews queued (Whooper is paused)", or null for
/// none.
fn start_queued(whooper: &crate::config::Whooper, starts: Starts) -> Result<Value> {
    use crate::round::Start;
    let asked = crate::round::start_listed(
        whooper,
        |item| {
            starts == Starts::All
                || str_of(item, crate::settle::QUEUED_BY) == Some(crate::settle::SYNC)
        },
        false,
    )?;
    let word = |start: &Start| match start {
        Start::Started => "started",
        Start::Waits(_) => "waits",
        Start::Settles(_) => "settles",
        Start::Paused => "paused",
        Start::NotRunning => "stopped",
        Start::Pending => "pending",
    };
    let reviews: Vec<Value> = asked
        .work
        .iter()
        .zip(&asked.starts)
        .map(|(item, start)| {
            json!({"repo": item.get("repo"), "pr": item.get("pr"), "kind": item.get("kind"),
                   "head_sha": item.get("head_sha"), "start": word(start)})
        })
        .collect();
    // The items of each start, by kind, such as "2 re-reviews and 1 follow-up", or "" for none.
    let named = |of: &str| {
        [("re-review", "re-reviews"), ("follow-up", "follow-ups")]
            .into_iter()
            .filter_map(|(one, many)| {
                let n = asked
                    .work
                    .iter()
                    .zip(&asked.starts)
                    .filter(|(item, start)| word(start) == of && crate::round::noun(item).0 == one)
                    .count();
                (n > 0).then(|| fsx::plural(n, one, many))
            })
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let parts: Vec<String> = [
        ("started", "started {}"),
        ("waits", "{} wait for a free slot"),
        ("pending", "{} start soon"),
        ("settles", "{} queued until activity on the PR settles"),
        ("paused", "{} queued (Whooper is paused)"),
        ("stopped", "{} queued (Whooper isn't running)"),
    ]
    .into_iter()
    .filter_map(|(of, words)| {
        let names = named(of);
        (!names.is_empty()).then(|| words.replace("{}", &names))
    })
    .collect();
    Ok(json!({
        "reviews": reviews,
        "words": if parts.is_empty() { Value::Null } else { json!(parts.join("; ")) },
    }))
}

/// The line whooper-round and whooper-run log for a sync, such as "sync: 2 merged (1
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

    #[test]
    fn a_failed_reads_line_leaves_out_githubs_error_page() {
        assert_eq!(
            first_line("gh: HTTP 504<!DOCTYPE html>\n<!--\nHello"),
            "gh: HTTP 504"
        );
        assert_eq!(first_line("<html><body>x"), "");
        assert_eq!(
            first_line("gh: Bad credentials (HTTP 401)\n"),
            "gh: Bad credentials (HTTP 401)"
        );
    }

    #[test]
    fn reads_past_their_time_read_nothing_more_and_say_why() {
        let t = Target {
            repo: "example-org/example-repo".into(),
            pr: 12,
            run: PathBuf::new(),
            run_id: "r".into(),
            head: None,
        };
        let mut reads = Reads::new();
        reads.until = Instant::now();
        let read = reads.read_all(&[&t, &t, &t], 2, query, "").unwrap();
        assert_eq!(reads.calls, 0);
        assert_eq!(read.len(), 3);
        let why = format!("not read: the sync read GitHub for {READ_SECONDS} seconds");
        assert!(read.iter().all(|(_, r)| r.as_ref().err() == Some(&why)));
        assert_eq!(reads.stop, Some(why));
    }
}
