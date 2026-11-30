//! What whooper-status, whooper-reviews, and whooper-show print: the reviews of the last 30 days, the
//! round history, and what blocks every review; each PR's newest review since a time and each older
//! one that waits on the user; and one review in full, read from the state folder without calling GitHub,
//! Slack, or a model.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};
use regex::Regex;
use serde_json::{Value, json};

use crate::diff;
use crate::fail;
use crate::fsx::{self, Object, Result, local_time, read_object, str_of};
use crate::lock;
use crate::request::{Branches, Ref, list_stacks};
use crate::submit;
use crate::work::MAX_FAILURES;

/// whooper-status lists the review runs that started in the last 30 days.
const REVIEW_DAYS: i64 = 30;
/// whooper-status counts the rounds that started on each of the last 15 local days, by result.
pub const ROUND_DAYS: i64 = 15;
const ROUND_RESULTS: [&str; 4] = ["done", "poll_failed", "interrupted", "skipped"];
/// Status format 2 lists at most this many items.
const STATUS_ITEMS: usize = 50;
/// The empty file whooper-skip leaves in the folder of a run the user marked skipped.
pub const SKIPPED_BY_USER: &str = "skipped-by-user";
/// The empty file whooper-remove leaves in the folder of a run the user removed from their lists.
pub const REMOVED_BY_USER: &str = "removed-by-user";

/// The UTC start time and the PR number in a review run's ID, such as 20310727T010246Z-12, or None
/// for a name that is not a run ID.
pub fn parse_run_id(run_id: &str) -> Option<(Timestamp, i64)> {
    let re = Regex::new(r"^([0-9]{8})T([0-9]{6})Z-([0-9]+)$").unwrap();
    let m = re.captures(run_id)?;
    let (d, t) = (&m[1], &m[2]);
    let date = Date::new(
        d[..4].parse().ok()?,
        d[4..6].parse().ok()?,
        d[6..].parse().ok()?,
    )
    .ok()?;
    let time = jiff::civil::Time::new(
        t[..2].parse().ok()?,
        t[2..4].parse().ok()?,
        t[4..].parse().ok()?,
        0,
    )
    .ok()?;
    let when = date
        .to_datetime(time)
        .to_zoned(TimeZone::UTC)
        .ok()?
        .timestamp();
    Some((when, m[3].parse().ok()?))
}

/// The folder of the review run run_id under the state folder, for command, such as whooper-skip:
/// refuses a run ID that names no run folder, so a path such as ../x reads nothing outside runs/.
pub fn run_dir(state: &Path, run_id: &str, command: &str) -> Result<PathBuf> {
    let run = state.join("runs").join(run_id);
    if parse_run_id(run_id).is_none() || !run.is_dir() {
        fail!(
            "{command}: no run {run_id} in {}",
            state.join("runs").display()
        );
    }
    Ok(run)
}

/// The IDs of the review runs a live whooper-review still runs, each with the process ID its lock
/// names: the PR's lock names the run in run_id, and its process runs whooper-review. A lock whose
/// process is gone, or now runs another program, is stale.
pub fn running_runs(state: &Path) -> HashMap<String, i64> {
    let mut running = HashMap::new();
    for lock in fsx::entries(&state.join("locks")) {
        let (Some(pid), Some(run_id)) = (
            lock::pid_in(&lock),
            fs::read_to_string(lock.join("run_id")).ok(),
        ) else {
            continue;
        };
        if lock::runs(pid, "whooper-review") {
            running.insert(run_id.trim().to_string(), pid);
        }
    }
    running
}

/// What stops a review, by the cause's ID: a summary, and whether it stops every review ("all") or
/// only its PR's ("pr").
const CAUSES: [(&str, &str, &str); 7] = [
    ("docker_unavailable", "Docker isn't running", "all"),
    ("setup_failed", "The repo's setup script failed", "all"),
    ("gh_signed_out", "gh isn't signed in to GitHub", "all"),
    (
        "repo_not_configured",
        "Whooper isn't set up for this repo",
        "pr",
    ),
    (
        "agent_no_findings",
        "The review agent left no usable findings",
        "pr",
    ),
    ("time_limit", "The review ran past its time limit", "pr"),
    ("unknown", "The review stopped unexpectedly", "pr"),
];

/// What stopped a review, as {id, summary, scope}, from the step of whooper-review it stopped at and
/// that step's error output: the setup script's failure is docker_unavailable when it could not reach
/// Docker and setup_failed otherwise, and the fetch's is gh_signed_out when GitHub refused it for want
/// of a login. Any other step, such as an interrupt, is unknown.
pub fn failure_cause(step: &str, output: &str) -> Value {
    let docker = Regex::new(r"(?i)Cannot connect to the Docker daemon|failed to connect to the docker API|Is the docker daemon running").unwrap();
    let signed_out = Regex::new(
        r"(?i)could not read Username for 'https://github\.com'|Invalid username or token|Authentication failed for 'https://github\.com/|gh auth login|Bad credentials",
    )
    .unwrap();
    let id = match step {
        "setup" if docker.is_match(output) => "docker_unavailable",
        "setup" => "setup_failed",
        "fetch" if signed_out.is_match(output) => "gh_signed_out",
        "clone" => "repo_not_configured",
        "time-limit" => "time_limit",
        "findings" => "agent_no_findings",
        _ => "unknown",
    };
    let (_, summary, scope) = CAUSES.iter().find(|(c, ..)| *c == id).unwrap();
    json!({"id": id, "summary": summary, "scope": scope})
}

/// The cause whooper-review saved in failure.json as it stopped a failed review, or the one in
/// waiting.json for a review that waits; unknown without one, as after a kill -9; None for any other
/// outcome.
fn read_cause(run: &Path, outcome: &str) -> Value {
    if outcome != "failed" && outcome != "waiting" {
        return Value::Null;
    }
    let saved = read_object(&run.join(if outcome == "waiting" {
        "waiting.json"
    } else {
        "failure.json"
    }))
    .unwrap_or_default();
    let fits = saved.get("id").is_some_and(Value::is_string)
        && saved.get("summary").is_some_and(Value::is_string)
        && matches!(str_of(&saved, "scope"), Some("all" | "pr"));
    if fits {
        return json!({"id": saved["id"], "summary": saved["summary"], "scope": saved["scope"]});
    }
    failure_cause("", "")
}

/// The JSON Schema a review's findings.json must fit.
pub fn findings_schema() -> Result<Value> {
    Ok(serde_json::from_str(&fs::read_to_string(
        crate::config::root().join("schemas").join("findings.json"),
    )?)?)
}

/// How the review in run went, as whooper-status and whooper-show report it.
pub struct Review {
    pub item: Option<Object>,
    pub outcome: &'static str,
    pub findings: Option<Value>,
    pub posted: Option<Object>,
    pub cause: Value,
    pub skipped: bool,
    pub removed: bool,
    pub safe: bool,
}

/// Reads the review in the run folder: running while a live whooper-review runs it (running holds
/// those runs, running_runs); waiting for one whooper-round did not start; reviewed once it ended with
/// findings that fit the schema and without failure.txt; and failed otherwise. A file that is missing,
/// cut short, or does not fit reads as None, so a run folder Whooper cannot read gives a failed review
/// rather than an error. The posted review is submit.json once it says posted. It is safe to approve
/// once reviewed with nothing run_concerns argues against approving.
pub fn read_review(run: &Path, running: &HashMap<String, i64>, schema: &Value) -> Review {
    let (outcome, findings) = if running.contains_key(&fsx::name_of(run)) {
        ("running", None)
    } else if run.join("waiting.json").exists() {
        ("waiting", None)
    } else {
        let result = fsx::read_json(&run.join("findings.json"))
            .filter(|r| r.is_object() && crate::schema::check(r, schema, "findings.json").is_ok());
        let outcome = if result.is_some() && !run.join("failure.txt").exists() {
            "reviewed"
        } else {
            "failed"
        };
        (outcome, result)
    };
    let posted =
        read_object(&run.join("submit.json")).filter(|s| str_of(s, "status") == Some("posted"));
    let safe = outcome == "reviewed"
        && findings
            .as_ref()
            .is_some_and(|f| submit::run_concerns(run, f).is_empty());
    Review {
        item: read_object(&run.join("run.json")),
        outcome,
        findings,
        posted,
        cause: read_cause(run, outcome),
        skipped: run.join(SKIPPED_BY_USER).exists(),
        removed: run.join(REMOVED_BY_USER).exists(),
        safe,
    }
}

/// The PR's title and its author's login in the run's github.json, each None when missing.
fn title_and_author(run: &Path) -> (Value, Value) {
    let github = read_object(&run.join("github.json")).unwrap_or_default();
    let pr = github
        .get("pr")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let text = |key: &str| {
        pr.get(key)
            .filter(|v| v.is_string())
            .cloned()
            .unwrap_or(Value::Null)
    };
    (text("title"), text("author"))
}

/// The lines the run's diff.patch adds and removes and the files it changes, as the review page's
/// header counts them: {additions, deletions, changed_files}, each None before the run wrote the patch.
fn patch_size(run: &Path) -> (Value, Value, Value) {
    match fsx::read_text(&run.join("diff.patch")) {
        Some(patch) => {
            let (added, removed, files) = diff::patch_size(&patch);
            (json!(added), json!(removed), json!(files))
        }
        None => (Value::Null, Value::Null, Value::Null),
    }
}

type Heads = HashMap<(String, i64), (f64, String)>;

/// When path was last written, in Unix seconds with the fraction, or None when it cannot be read.
fn written_at(path: &Path) -> Option<f64> {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
}

/// The PRs in poll/github.json, those whose review requests name the user, with each one's head, and
/// when the fetch wrote the file in Unix seconds (0 without it).
struct Requested {
    when: f64,
    heads: HashMap<(String, i64), String>,
}

fn requested_heads(state: &Path) -> Requested {
    let path = state.join("poll").join("github.json");
    let heads = fsx::read_json(&path)
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pr| {
            Some((
                (
                    pr["repository"]["nameWithOwner"].as_str()?.to_string(),
                    pr["number"].as_i64()?,
                ),
                pr["headRefOid"].as_str()?.to_string(),
            ))
        })
        .collect();
    Requested {
        when: written_at(&path).unwrap_or(0.0),
        heads,
    }
}

/// The head of each PR that Whooper's latest poll saw, in poll/github.json (requested) and the newest
/// poll's items, or the recheck list holds, each dated by when its file was written, and of two for one
/// PR the newer.
fn polled_heads(state: &Path, requested: &Requested) -> Heads {
    let mut heads: Heads = HashMap::new();
    let mut note = |when: f64, repo: Option<&str>, pr: Option<i64>, head: Option<&str>| {
        if let (Some(repo), Some(pr), Some(head)) = (repo, pr, head) {
            let key = (repo.to_string(), pr);
            if heads.get(&key).is_none_or(|(w, _)| when >= *w) {
                heads.insert(key, (when, head.to_string()));
            }
        }
    };
    let stamped = |path: &Path| -> (f64, Option<Value>) {
        match (written_at(path), fsx::read_json(path)) {
            (Some(w), Some(v)) => (w, Some(v)),
            _ => (0.0, None),
        }
    };
    let poll = state.join("poll");
    for ((repo, pr), head) in &requested.heads {
        note(requested.when, Some(repo), Some(*pr), Some(head));
    }
    let mut items = Vec::new();
    if let Some(newest) = newest_poll(&poll) {
        let (when, out) = stamped(&newest);
        for item in out
            .and_then(|o| o.get("items").and_then(Value::as_array).cloned())
            .unwrap_or_default()
        {
            items.push((when, item));
        }
    }
    for path in fsx::entries(&state.join("rechecks"))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        if let (when, Some(item)) = stamped(&path) {
            items.push((when, item));
        }
    }
    for (when, item) in items {
        note(
            when,
            item["repo"].as_str(),
            item["pr"].as_i64(),
            item["head_sha"].as_str(),
        );
    }
    heads
}

/// The newest poll output, <state>/poll/<UTC start time>.json, whose names sort by time.
pub fn newest_poll(poll: &Path) -> Option<PathBuf> {
    let re = Regex::new(r"^[0-9].*Z\.json$").unwrap();
    fsx::entries(poll)
        .into_iter()
        .rfind(|p| re.is_match(&fsx::name_of(p)))
}

/// The newest head Whooper knows of repo's PR: of its polled head and the heads its records under
/// prs/ name, the one Whooper learned last. A record dates its head by its started_at.
fn pr_head(state: &Path, polled: &Heads, repo: &str, pr: i64) -> Value {
    let mut known: Vec<(f64, String)> = polled
        .get(&(repo.to_string(), pr))
        .cloned()
        .into_iter()
        .collect();
    for path in fsx::entries(
        &state
            .join("prs")
            .join(format!("{}-{pr}", repo.replace('/', "-"))),
    ) {
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let record = read_object(&path).unwrap_or_default();
        if let Some(when) = str_of(&record, "started_at").and_then(fsx::parse_time) {
            let head = fsx::name_of(&path)
                .split('.')
                .next()
                .unwrap_or_default()
                .to_string();
            known.push((when.as_second() as f64, head));
        }
    }
    known
        .into_iter()
        .max_by(|a, b| a.partial_cmp(b).unwrap())
        .map(|(_, h)| json!(h))
        .unwrap_or(Value::Null)
}

/// A review run's folder under runs/, with the UTC start time, the PR number its ID names, and the
/// repo of its PR (see run_folders).
struct RunFolder {
    path: PathBuf,
    started: Timestamp,
    pr: i64,
    repo: Option<String>,
}

/// A PR's branches from a sync's or a request's entry for it, which needs both branch names.
fn branches_of(repo: &str, pr: i64, entry: &Value) -> Option<Branches> {
    Some(Branches {
        repo: repo.to_string(),
        pr,
        state: entry["state"].as_str()?.to_lowercase(),
        fork: entry["fork"] == true,
        base_ref: entry["base_ref"].as_str()?.to_string(),
        head_ref: entry["head_ref"].as_str()?.to_string(),
    })
}

/// The review run folders under runs/, newest first. Each run's repo is the one its run.json names. A
/// run that stopped before it wrote run.json, as one interrupted while it fetched, takes the repo of
/// the run of the same PR number nearest in time that names one, so it counts as one more run of that
/// PR rather than of a PR of its own; with no such run its repo is None. Two repos with PRs of the same
/// number, each with runs, could claim such a run for the wrong one; tell them apart by the PR's lock or
/// record if that happens.
fn run_folders(state: &Path) -> Vec<RunFolder> {
    let mut runs: Vec<RunFolder> = fsx::entries(&state.join("runs"))
        .into_iter()
        .rev()
        .filter_map(|path| {
            let (started, pr) = parse_run_id(&fsx::name_of(&path))?;
            let repo = read_object(&path.join("run.json"))
                .as_ref()
                .and_then(|i| str_of(i, "repo"))
                .map(String::from);
            path.is_dir().then_some(RunFolder {
                path,
                started,
                pr,
                repo,
            })
        })
        .collect();
    let claimed: Vec<Option<String>> = runs
        .iter()
        .map(|run| {
            run.repo.clone().or_else(|| {
                runs.iter()
                    .filter(|r| r.pr == run.pr && r.repo.is_some())
                    .min_by_key(|r| (r.started.as_second() - run.started.as_second()).abs())
                    .and_then(|r| r.repo.clone())
            })
        })
        .collect();
    for (run, repo) in runs.iter_mut().zip(claimed) {
        run.repo = repo;
    }
    runs
}

/// The PR a run reviews, as the lists tell PRs apart.
fn pr_of(run: &RunFolder) -> (Option<String>, i64) {
    (run.repo.clone(), run.pr)
}

/// What reading the reviews of run folders needs besides the folders: the findings schema, the runs a
/// live whooper-review still runs, and the heads Whooper polled.
struct Reader<'a> {
    state: &'a Path,
    schema: Value,
    running: HashMap<String, i64>,
    polled: Heads,
    requested: Requested,
    /// The last sync's entry for each PR it read.
    synced: HashMap<(String, i64), Object>,
    /// Each PR's branches as the last sync saved them, which it keeps while the PR has a run.
    branches: HashMap<(String, i64), Branches>,
    /// The round that runs now: None while none runs, Some(None) until its select chose its work,
    /// then the PRs it chose, which items/selected.jsonl lists.
    round_work: Option<Option<HashSet<(String, i64)>>>,
}

impl<'a> Reader<'a> {
    /// whooper-review takes the PR's lock before it makes the run folder, so the locks, read here after
    /// run_folders listed the runs, name every listed run whose review still runs.
    fn new(state: &'a Path) -> Result<Reader<'a>> {
        let last = crate::sync::last(state);
        let requested = requested_heads(state);
        let mut polled = polled_heads(state, &requested);
        let mut synced = HashMap::new();
        let when = last
            .as_ref()
            .and_then(|l| str_of(l, "ended_at"))
            .and_then(fsx::parse_time)
            .map_or(0.0, |t| t.as_second() as f64);
        for entry in last
            .as_ref()
            .and_then(|l| l.get("prs"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
        {
            let (Some(repo), Some(pr)) = (str_of(entry, "repo"), entry["pr"].as_i64()) else {
                continue;
            };
            let key = (repo.to_string(), pr);
            // The sync's head is one more head Whooper knows, dated by when the sync ended.
            if let Some(head) = str_of(entry, "head_sha")
                && polled.get(&key).is_none_or(|(w, _)| when >= *w)
            {
                polled.insert(key.clone(), (when, head.to_string()));
            }
            synced.insert(key, entry.clone());
        }
        let branches = last
            .as_ref()
            .and_then(|l| l.get("branches"))
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, b)| {
                let (repo, pr) = key.rsplit_once('#')?;
                let pr = pr.parse().ok()?;
                Some(((repo.to_string(), pr), branches_of(repo, pr, b)?))
            })
            .collect();
        let round_work = {
            let _held = lock::reading(state);
            lock::holder(&state.join("round.lock"), "whooper-round").map(|_| {
                fsx::read_json(&state.join("round.lock").join("round.json"))
                    .filter(|r| !r["selected"].is_null())
                    .map(|_| {
                        fsx::read_text(&state.join("items").join("selected.jsonl"))
                            .unwrap_or_default()
                            .lines()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                            .filter_map(|i| {
                                Some((i["repo"].as_str()?.to_string(), i["pr"].as_i64()?))
                            })
                            .collect()
                    })
            })
        };
        Ok(Reader {
            state,
            schema: findings_schema()?,
            running: running_runs(state),
            polled,
            requested,
            synced,
            branches,
            round_work,
        })
    }

    /// Sets each listed PR's "stack" to its place in its stack among the PRs listed with it, as
    /// request::list_stacks finds it, or null outside one. A PR's branches are those the last sync
    /// saved, else those whooper request read: the stack in run.json of the PR's run beside it, or in
    /// the recheck list's item a request queued.
    fn set_stacks(&self, listed: &mut [(&mut Object, Option<&Path>)]) {
        let key = |review: &Object| {
            Some((
                str_of(review, "repo")?.to_string(),
                review.get("pr")?.as_i64()?,
            ))
        };
        let wanted: HashSet<(String, i64)> = listed.iter().filter_map(|(r, _)| key(r)).collect();
        let mut known: HashMap<(String, i64), Branches> = wanted
            .iter()
            .filter_map(|k| Some((k.clone(), self.branches.get(k)?.clone())))
            .collect();
        for (review, run) in listed.iter() {
            let Some((repo, pr)) = key(review).filter(|k| !known.contains_key(k)) else {
                continue;
            };
            let mut at = Object::new();
            at.insert("repo".into(), json!(repo));
            at.insert("pr".into(), json!(pr));
            let items = [
                run.and_then(|run| read_object(&run.join("run.json"))),
                read_object(&crate::work::recheck_path(self.state, &at))
                    .filter(|i| str_of(i, "source") == Some("request")),
            ];
            for entry in items
                .iter()
                .flatten()
                .filter_map(|item| item.get("stack")?["prs"].as_array())
                .flatten()
            {
                let (Some(repo), Some(pr)) = (entry["repo"].as_str(), entry["pr"].as_i64()) else {
                    continue;
                };
                let k = (repo.to_string(), pr);
                if wanted.contains(&k)
                    && !known.contains_key(&k)
                    && let Some(b) = branches_of(repo, pr, entry)
                {
                    known.insert(k, b);
                }
            }
        }
        let mut prs: Vec<Branches> = known.into_values().collect();
        prs.sort_by(|a, b| (&a.repo, a.pr).cmp(&(&b.repo, b.pr)));
        let places = list_stacks(&prs);
        for (review, _) in listed.iter_mut() {
            let place = key(review)
                .and_then(|(repo, pr)| places.get(&Ref { repo, pr }).cloned())
                .unwrap_or(Value::Null);
            review.insert("stack".into(), place);
        }
    }

    /// When whooper-rerun queued another review of the run's PR, in Unix seconds, while that review
    /// has not started: the recheck list holds the PR, the record at the listed head still says
    /// retry, which whooper-rerun alone writes and a review's start replaces, and the list's file was
    /// written after the run started and after a round last left it waiting. A recheck-list item that
    /// whooper-review, whooper-submit, or a round wrote on its own leaves no retry record, so it is no
    /// rerun.
    fn rerun_queued(&self, run: &RunFolder, repo: &str, outcome: &str) -> Option<f64> {
        if outcome == "running" {
            return None;
        }
        let mut key = Object::new();
        key.insert("repo".into(), json!(repo));
        key.insert("pr".into(), json!(run.pr));
        let path = crate::work::recheck_path(self.state, &key);
        let listed = read_object(&path)?;
        let record = read_object(&crate::work::record_path(self.state, &listed))?;
        let at = written_at(&path)?;
        let left = written_at(&run.path.join("waiting.json")).unwrap_or(0.0);
        (str_of(&record, "status") == Some("retry")
            && at > run.started.as_second() as f64
            && at > left)
            .then_some(at)
    }

    /// Whether the round that runs now reviews repo's PR pr: its select has yet to read the recheck
    /// list, or chose the PR when it did.
    fn runs_now(&self, repo: &str, pr: i64) -> bool {
        match &self.round_work {
            Some(None) => true,
            Some(Some(chosen)) => chosen.contains(&(repo.to_string(), pr)),
            None => false,
        }
    }

    /// The reviews whooper request queued whose PR's lists show no review to carry them: a PR Whooper
    /// never reviewed, or whose newest review the user removed. Each is the recheck list's item while
    /// its record still says retry, which a review's start replaces, as {repo, pr, title, author,
    /// additions, deletions, changed_files, url, head_sha, queued_at, runs_now, stack, stack_words}, the
    /// PR's size as GitHub gave it when whooper request read it, None for a request queued before.
    fn requests(&self) -> Vec<Value> {
        let mut out = vec![];
        for path in fsx::entries(&self.state.join("rechecks"))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            let Some(item) = read_object(&path).filter(|i| str_of(i, "source") == Some("request"))
            else {
                continue;
            };
            let (Some(repo), Some(pr)) = (str_of(&item, "repo"), item["pr"].as_i64()) else {
                continue;
            };
            let record = read_object(&crate::work::record_path(self.state, &item));
            if record.as_ref().and_then(|r| str_of(r, "status")) != Some("retry") {
                continue;
            }
            if crate::work::newest_run(self.state, repo, pr)
                .is_some_and(|(run, _)| !run.join(REMOVED_BY_USER).exists())
            {
                continue;
            }
            let me = item["stack"]["prs"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["repo"] == repo && p["pr"] == pr)
                .cloned()
                .unwrap_or(Value::Null);
            out.push(json!({
                "repo": repo,
                "pr": pr,
                "title": me["title"],
                "author": me["author"],
                "additions": me["additions"],
                "deletions": me["deletions"],
                "changed_files": me["changed_files"],
                "url": format!("https://github.com/{repo}/pull/{pr}"),
                "head_sha": item["head_sha"],
                "queued_at": written_at(&path).map(|at| local_time(at as i64)),
                "runs_now": self.runs_now(repo, pr),
                "stack_words": crate::request::stack_words(&item),
            }));
        }
        out.sort_by(|a, b| {
            (a["repo"].as_str(), a["pr"].as_i64()).cmp(&(b["repo"].as_str(), b["pr"].as_i64()))
        });
        out
    }

    /// Whether a later round reviews the PR of a run that failed on its own, without a rerun, and at
    /// which head, as select decides: the next poll lists the PR again while a GitHub review request
    /// names the user (poll/github.json), and a review that fails puts its work item on the recheck list
    /// unless the list holds the PR, where it stays until a review at its head is done or fails
    /// MAX_FAILURES times, whatever brought the PR in, a Slack ask too. Either gets through while the
    /// record at its head has failed fewer than MAX_FAILURES times. held says select drops the PR's
    /// items anyway: the user skipped or removed the review, or GitHub merged or closed the PR, by the
    /// last sync or the fetch's look at the recheck list. The value is retry: next_round, head_sha, the
    /// head the next review takes, or the run's own when none comes, failures, how many reviews failed
    /// at that head, and max_failures. A record that still says running belongs to a review that ended
    /// without writing how, which select counts as one more failure. Not modeled: a recheck-list item at
    /// a new head waits for the next day once its PR had MAX_RECHECKS_PER_DAY reviews of other heads
    /// today.
    fn retry(&self, item: &Object, held: bool) -> Option<Value> {
        let key = (str_of(item, "repo")?.to_string(), item["pr"].as_i64()?);
        let queued_head = self.requested.heads.get(&key).cloned().or_else(|| {
            read_object(&crate::work::recheck_path(self.state, item))
                .as_ref()
                .and_then(|i| str_of(i, "head_sha"))
                .map(String::from)
        });
        let mut at = item.clone();
        if let Some(head) = &queued_head {
            at.insert("head_sha".into(), json!(head));
        }
        let record = read_object(&crate::work::record_path(self.state, &at)).unwrap_or_default();
        let status = str_of(&record, "status");
        let failures = record.get("failures").and_then(Value::as_i64).unwrap_or(0)
            + i64::from(status == Some("running"));
        let next_round =
            !held && queued_head.is_some() && status != Some("done") && failures < MAX_FAILURES;
        Some(json!({
            "next_round": next_round,
            "head_sha": at["head_sha"],
            "failures": failures,
            "max_failures": MAX_FAILURES,
        }))
    }

    /// The review in run as whooper-status lists it; superseded says a newer run of its PR started,
    /// after which it no longer needs the user.
    fn record(&self, run: &RunFolder, superseded: bool) -> Object {
        let review = read_review(&run.path, &self.running, &self.schema);
        let (title, author) = title_and_author(&run.path);
        let (additions, deletions, changed_files) = patch_size(&run.path);
        let repo = run.repo.clone();
        let head = review
            .item
            .as_ref()
            .and_then(|i| i.get("head_sha"))
            .filter(|h| h.is_string())
            .cloned()
            .unwrap_or(Value::Null);
        let ended = if review.outcome == "running" {
            None
        } else {
            fsx::modified(&run.path.join("failure.txt"))
                .or_else(|| fsx::modified(&run.path.join("findings.json")))
        };
        let f = review.findings.as_ref();
        let pr = run.pr;
        // What a sync wrote in the skip mark, such as merged; None for the user's own skip.
        let skip_reason = fsx::read_text(&run.path.join(SKIPPED_BY_USER))
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let synced = repo
            .as_ref()
            .and_then(|r| self.synced.get(&(r.clone(), pr)));
        // The last sync's count of commits since this run's head, for the run it read only.
        let new_commits = synced
            .filter(|e| e.get("run_id").and_then(Value::as_str) == Some(&fsx::name_of(&run.path)))
            .and_then(|e| e.get("new_commits"))
            .cloned()
            .unwrap_or(Value::Null);
        // Only a PR's newest run shows the rerun the recheck list holds for the PR.
        let rerun_at = repo
            .as_ref()
            .filter(|_| !superseded)
            .and_then(|r| self.rerun_queued(run, r, review.outcome));
        let runs_now = rerun_at.is_some() && repo.as_ref().is_some_and(|r| self.runs_now(r, pr));
        // The recheck list's item of a queued rerun: whether whooper request queued it, and where the PR
        // sits in its stack, and whether Review anyway asked for a full review.
        let request = repo.as_ref().filter(|_| rerun_at.is_some()).and_then(|r| {
            let mut key = Object::new();
            key.insert("repo".into(), json!(r));
            key.insert("pr".into(), json!(pr));
            read_object(&crate::work::recheck_path(self.state, &key))
        });
        let pr_state = synced
            .and_then(|e| e.get("state"))
            .cloned()
            .unwrap_or(Value::Null);
        let held = review.skipped
            || review.removed
            || matches!(pr_state.as_str(), Some("merged" | "closed"))
            || repo
                .as_ref()
                .is_some_and(|r| closed_on_github(self.state, r, pr));
        // Why the review agent declined to review the PR, which then waits on no one: the user reads
        // it in Not reviewed and may ask for the review anyway.
        let not_reviewed = f
            .filter(|f| f["status"] == "skipped")
            .map(|f| f["skip_reason"].clone());
        let needs_you = !superseded
            && rerun_at.is_none()
            && !matches!(review.outcome, "running" | "waiting")
            && review.posted.is_none()
            && !review.skipped
            && !review.removed
            && not_reviewed.is_none();
        json!({
            "run_id": fsx::name_of(&run.path),
            "repo": repo,
            "pr": pr,
            "title": title,
            "author": author,
            "additions": additions,
            "deletions": deletions,
            "changed_files": changed_files,
            "url": repo.as_ref().map(|r| format!("https://github.com/{r}/pull/{pr}")),
            "started_at": local_time(run.started.as_second()),
            "ended_at": ended,
            "outcome": review.outcome,
            "verdict": f.map(|f| f["approval"]["verdict"].clone()),
            "skipped": not_reviewed.is_some(),
            "not_reviewed_reason": not_reviewed.unwrap_or(Value::Null),
            "findings": f.map(|f| f["findings"].as_array().map_or(0, Vec::len)).unwrap_or(0),
            "safe_to_approve": review.safe,
            "submitted": review.posted.as_ref().map(|s| json!({"event": s["request"]["event"], "at": fsx::modified(&run.path.join("submit.json"))})),
            "needs_you": needs_you,
            "cause": review.cause,
            "head_sha": head,
            "pr_head_sha": repo.as_ref().map(|r| pr_head(self.state, &self.polled, r, pr)).unwrap_or(Value::Null),
            "skipped_by_user": review.skipped,
            "skip_reason": skip_reason,
            "removed_by_user": review.removed,
            "pr_state": pr_state,
            "new_commits": new_commits,
            "rebased": rebased(&run.path),
            "rerun_queued_at": rerun_at.map(|at| local_time(at as i64)),
            "rerun_runs_now": runs_now,
            "rerun_requested": request.as_ref().is_some_and(|l| str_of(l, "source") == Some("request")),
            "rerun_forced": request.as_ref().is_some_and(|l| l.get("force_full") == Some(&json!(true))),
            "stack_words": request
                .as_ref()
                .filter(|l| str_of(l, "source") == Some("request"))
                .and_then(crate::request::stack_words),
            "retry": review.item.as_ref().filter(|_| review.outcome == "failed").and_then(|i| self.retry(i, held)),
        })
        .as_object()
        .cloned()
        .unwrap()
    }
}

/// What rebased.json says when a no-op rebase carried the run's review forward to a newer head of its
/// PR: that head, the head the review read, the merge base at the new head, when, and which command,
/// select or sync, found it; else null.
fn rebased(run: &Path) -> Value {
    read_object(&run.join(crate::rebase::REBASED))
        .map(Value::Object)
        .unwrap_or(Value::Null)
}

/// The review runs that started at or after since, newest first. Each PR's newest run says where
/// its PR sits in a stack among the other PRs' newest runs, those the user removed apart from the
/// rest, as the page's two lists show them; an older run's stack is null.
pub fn read_reviews(state: &Path, since: Timestamp) -> Result<Vec<Object>> {
    let runs: Vec<RunFolder> = run_folders(state)
        .into_iter()
        .filter(|run| run.started >= since)
        .collect();
    let reader = Reader::new(state)?;
    let mut newer = HashSet::new();
    let mut reviews: Vec<(Object, bool)> = runs
        .iter()
        .map(|run| {
            let newest = newer.insert(pr_of(run));
            let mut review = reader.record(run, !newest);
            review.insert("stack".into(), Value::Null);
            (review, newest)
        })
        .collect();
    for removed in [false, true] {
        let mut listed: Vec<(&mut Object, Option<&Path>)> = reviews
            .iter_mut()
            .zip(&runs)
            .filter(|((r, newest), _)| *newest && (r["removed_by_user"] == true) == removed)
            .map(|((r, _), run)| (r, Some(run.path.as_path())))
            .collect();
        reader.set_stacks(&mut listed);
    }
    Ok(reviews.into_iter().map(|(r, _)| r).collect())
}

/// The groups of status format 2 whose reviews wait on the user: those prompting-time-plugin.json
/// marks needs_you, which tests/blackbox/commands.rs pins.
const NEEDS_YOU: [&str; 3] = ["ready", "look", "failed"];

/// The time whooper-reviews' --since names: an ISO 8601 time with its offset or Z, or a date alone,
/// which starts at midnight in the system's zone.
pub fn since_time(text: &str) -> Result<Timestamp> {
    if let Some(when) = fsx::parse_time(text) {
        return Ok(when);
    }
    // jiff reads the date out of any text that starts with one, such as a time without its offset,
    // so only a date alone names a day.
    match text
        .parse::<Date>()
        .ok()
        .filter(|_| text.len() == "2031-07-30".len())
        .and_then(|day| day.to_zoned(TimeZone::system()).ok())
    {
        Some(midnight) => Ok(midnight.timestamp()),
        None => fail!(
            "whooper-reviews: --since takes a time with its offset, such as 2031-07-30T00:00:00-07:00, or a date, such as 2031-07-30, not {text}"
        ),
    }
}

/// What whooper-reviews prints for Whooper's page: one review per PR, its newest run, when that run
/// started at or after since, or always without since, or when it started before since and waits on
/// the user, so that no window leaves one out; newest first. A PR's older runs are left out: they are
/// earlier attempts, which the review's page reaches from whooper-status's runs of its PR, and a run
/// that failed before a newer one succeeded no longer needs the user. Each has the fields whooper-status
/// gives its reviews and item, its status format 2 item, or null once the user removed it; unlike
/// whooper-status, it lists them all. It prints the whole window at once, about 1 KB a review, so
/// Prompting Time's 8 MiB output limit holds about 8,000; page the output if a window nears that.
pub fn list_reviews(state: &Path, since: Option<Timestamp>) -> Result<Value> {
    let runs = run_folders(state);
    let reader = Reader::new(state)?;
    let now = fsx::now();
    let mut newer = HashSet::new();
    let mut listed: Vec<(Object, &Path)> = Vec::new();
    for run in &runs {
        if !newer.insert(pr_of(run)) {
            continue;
        }
        let mut review = reader.record(run, false);
        let item = review_group(&review).map(|group| review_item(&review, group, &now));
        let in_window = since.is_none_or(|s| run.started >= s);
        let waits = item
            .as_ref()
            .is_some_and(|i| NEEDS_YOU.iter().any(|g| i["group"] == *g));
        if in_window || waits {
            review.insert("item".into(), item.unwrap_or(Value::Null));
            listed.push((review, &run.path));
        }
    }
    let mut requests: Vec<Object> = reader
        .requests()
        .into_iter()
        .filter_map(|r| r.as_object().cloned())
        .collect();
    // The stacks of each list apart: Reviews, with the queued requests, and Past reviews.
    let (mut current, mut past): (Vec<_>, Vec<_>) = listed
        .iter_mut()
        .map(|(review, run)| (review, Some(*run)))
        .partition(|(review, _)| !review["item"].is_null());
    current.extend(requests.iter_mut().map(|r| (r, None)));
    reader.set_stacks(&mut current);
    reader.set_stacks(&mut past);
    Ok(json!({
        "since": since.map(|s| local_time(s.as_second())),
        "reviews": listed.into_iter().map(|(r, _)| r).collect::<Vec<_>>(),
        "requests": requests,
    }))
}

/// What stops every review: while the newest review that ended or waits stopped at a cause whose
/// scope is all, that cause; since, when the first of the reviews just before it at the same cause
/// ended, or started for one that waits; and waiting, how many PRs' newest review waits, leaving out
/// those the user removed or skipped. None otherwise.
fn read_blocked(reviews: &[Object]) -> Value {
    let ended: Vec<&Object> = reviews
        .iter()
        .filter(|r| r["outcome"] != "running")
        .collect();
    let Some(cause) = ended
        .first()
        .map(|r| &r["cause"])
        .filter(|c| c["scope"] == "all")
    else {
        return Value::Null;
    };
    let mut first = ended[0];
    for review in &ended {
        if review["cause"].is_null() || review["cause"]["id"] != cause["id"] {
            break;
        }
        first = review;
    }
    let (mut newest, mut waiting) = (HashSet::new(), 0);
    for review in reviews {
        let key = (review["repo"].to_string(), review["pr"].to_string());
        if !newest.contains(&key)
            && review["outcome"] == "waiting"
            && review["removed_by_user"] == false
            && review["skipped_by_user"] == false
        {
            waiting += 1;
        }
        newest.insert(key);
    }
    let mut out = cause.as_object().cloned().unwrap_or_default();
    out.insert(
        "since".into(),
        if first["ended_at"].is_null() {
            first["started_at"].clone()
        } else {
            first["ended_at"].clone()
        },
    );
    out.insert("waiting".into(), json!(waiting));
    Value::Object(out)
}

fn zoned(iso: &str, now: &Zoned) -> Zoned {
    fsx::parse_time(iso)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(now.time_zone().clone())
}

/// A time of day as Prompting Time's rows show it, such as 3:45 PM.
fn clock(when: &Zoned) -> String {
    let hour = when.hour();
    format!(
        "{}:{:02} {}",
        if hour % 12 == 0 { 12 } else { hour % 12 },
        when.minute(),
        if hour < 12 { "AM" } else { "PM" }
    )
}

/// 3:12 PM today, Nov 24 this year, and Nov 24, 2025 before.
pub fn short_date(iso: &str, now: &Zoned) -> String {
    let when = zoned(iso, now);
    if when.date() == now.date() {
        return clock(&when);
    }
    let day = format!("{} {}", when.strftime("%b"), when.day());
    if when.year() != now.year() {
        format!("{day}, {}", when.year())
    } else {
        day
    }
}

/// 3:45 PM today, and Mon 10:00 AM on another day.
pub fn short_time(iso: &str, now: &Zoned) -> String {
    let when = zoned(iso, now);
    if when.date() == now.date() {
        clock(&when)
    } else {
        format!("{} {}", when.strftime("%a"), clock(&when))
    }
}

/// Whether whooper-rerun queued another review of the review's PR that has not started.
fn rerun_queued(review: &Object) -> bool {
    review
        .get("rerun_queued_at")
        .is_some_and(|at| !at.is_null())
}

/// The status group of a PR's newest review: None once the user removed it; done once the user
/// skipped it; reviewing while a rerun the user queued waits for its round, since the next review is
/// on its way as for one that waits, and the run it reruns no longer needs the user; not-reviewed
/// when the review agent declined to review the PR, until the user skips or submits it; ready or look
/// while it waits on the user's decision; done once the user is finished with it; reviewing while it
/// runs or waits without a cause that stops every review; waiting while it waits or failed at such a
/// cause; and failed when it failed at a cause of its own PR's.
fn review_group(review: &Object) -> Option<&'static str> {
    if review["removed_by_user"] == true {
        return None;
    }
    if review["skipped_by_user"] != true && rerun_queued(review) {
        return Some("reviewing");
    }
    let reviewed = review["outcome"] == "reviewed";
    if reviewed
        && review["skipped"] == true
        && review["submitted"].is_null()
        && review["skipped_by_user"] != true
    {
        return Some("not-reviewed");
    }
    let finished = !review["submitted"].is_null()
        || review["skipped_by_user"] == true
        || reviewed && review["needs_you"] == false;
    if reviewed && review["needs_you"] == true && !finished {
        return Some(if review["safe_to_approve"] == true {
            "ready"
        } else {
            "look"
        });
    }
    if finished {
        return Some("done");
    }
    if review["outcome"] == "running" {
        return Some("reviewing");
    }
    let blocking = review["cause"]["scope"] == "all";
    if review["outcome"] == "waiting" {
        return Some(if blocking { "waiting" } else { "reviewing" });
    }
    Some(if blocking { "waiting" } else { "failed" })
}

/// Whether whooper-fetch's look at the recheck list (poll/recheck-prs.json) found repo's PR pr merged
/// or closed, which select drops from the list.
fn closed_on_github(state: &Path, repo: &str, pr: i64) -> bool {
    let url = format!("https://github.com/{repo}/pull/{pr}");
    fsx::read_json(&state.join("poll").join("recheck-prs.json"))
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|prs| {
            prs.iter()
                .any(|p| p["url"] == url.as_str() && p["state"] != "OPEN")
        })
}

/// What a failed review's row says about trying it again, from its retry (see Reader::retry): that the
/// next round retries it, and how many of the reviews it allows at that head failed; that it failed
/// too often at its head; or that nothing retries it. Either of the last two points to Rerun review.
fn retry_words(review: &Object) -> Option<String> {
    let retry = review.get("retry")?.as_object()?;
    let failures = retry["failures"].as_i64().unwrap_or(0);
    let max = retry["max_failures"].as_i64().unwrap_or(MAX_FAILURES);
    Some(if retry["next_round"] == true {
        if retry["head_sha"] == review["head_sha"] {
            format!("retries next round ({failures} of {max})")
        } else {
            "retries next round at the new head".into()
        }
    } else if failures >= max {
        format!("failed {failures} times at this head · rerun to try again")
    } else {
        "won't retry on its own · rerun to try again".into()
    })
}

fn review_item(review: &Object, group: &str, now: &Zoned) -> Value {
    let (repo, pr, cause) = (review["repo"].as_str(), &review["pr"], &review["cause"]);
    let name = match repo {
        Some(r) => format!("{}#{pr}", r.rsplit('/').next().unwrap_or(r)),
        None => format!("#{pr}"),
    };
    let outcome = review["outcome"].as_str().unwrap_or_default();
    // A queued rerun's line replaces what the run it reruns says, such as why it failed, which
    // whooper-show still gives as the previous attempt.
    let rerun = group == "reviewing" && rerun_queued(review);
    let runs_now = review.get("rerun_runs_now") == Some(&json!(true));
    let standing = if rerun {
        // A review whooper request queued says Queued, and where it sits in its stack.
        let (word, stack) = if review.get("rerun_requested") == Some(&json!(true)) {
            ("Queued", review.get("stack_words").and_then(Value::as_str))
        } else if review.get("rerun_forced") == Some(&json!(true)) {
            ("Full review queued", None)
        } else {
            ("Rerun queued", None)
        };
        let when = if runs_now { "runs now" } else { "next round" };
        match stack {
            Some(stack) => format!("{word} · {when} · {stack}"),
            None => format!("{word} · {when}"),
        }
    } else if let Some(submitted) = review["submitted"].as_object() {
        let verb = if submitted["event"] == "APPROVE" {
            "approved"
        } else {
            "commented"
        };
        match submitted["at"].as_str() {
            Some(at) => format!("{verb} {}", short_date(at, now)),
            None => verb.to_string(),
        }
    } else if review["skipped_by_user"] == true {
        review
            .get("skip_reason")
            .and_then(Value::as_str)
            .unwrap_or("skipped")
            .into()
    } else if outcome == "running" {
        format!(
            "reviewing since {}",
            short_date(review["started_at"].as_str().unwrap_or_default(), now)
        )
    } else if outcome == "waiting" {
        if cause.is_null() {
            "waiting for the next round".into()
        } else {
            format!(
                "waiting · {}",
                cause["summary"].as_str().unwrap_or_default()
            )
        }
    } else if outcome == "failed" {
        // A review in Waiting failed at a cause that stops every review, which the line names alone.
        let why = cause["summary"].as_str().unwrap_or("review failed");
        match retry_words(review).filter(|_| group == "failed") {
            Some(retry) => format!("{why} · {retry}"),
            None => why.to_string(),
        }
    } else if group == "not-reviewed" {
        // One line: Whooper's reason, which the row cuts to fit.
        review
            .get("not_reviewed_reason")
            .and_then(Value::as_str)
            .map(|r| r.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "skipped by the review agent".into())
    } else if review["needs_you"] == false {
        "not submitted".into()
    } else {
        match review["findings"].as_i64().unwrap_or(0) {
            0 => "no findings".into(),
            1 => "1 finding".into(),
            n => format!("{n} findings"),
        }
    };
    let dot = if rerun {
        if runs_now { "running" } else { "idle" }
    } else if !review["submitted"].is_null() || review["skipped_by_user"] == true {
        "idle"
    } else {
        match outcome {
            "running" => "running",
            "waiting" => "idle",
            "failed" => "error",
            _ => match group {
                "ready" => "success",
                "look" => "attention",
                _ => "idle",
            },
        }
    };
    let running = outcome == "running";
    let mut actions = Vec::new();
    // Rerun review's action keeps its old name, retry: Prompting Time keeps the manifest it read
    // when it started, and drops a row action that manifest does not declare. whooper-rerun reads the
    // run's run.json, which a run that stopped before writing it lacks, as its missing head shows.
    // Review anyway queues the full review a Not reviewed row lacks, in place of a plain rerun.
    if !running && repo.is_some() && review["head_sha"].is_string() {
        actions.push(if group == "not-reviewed" {
            "review-anyway"
        } else {
            "retry"
        });
    }
    if review["submitted"].is_null() && review["skipped_by_user"] == false {
        actions.push("skip");
    }
    if !running {
        actions.push("remove");
    }
    let mut detail = vec![name];
    if let Some(author) = review["author"].as_str() {
        detail.push(format!("@{author}"));
    }
    detail.push(standing);
    // A rerun reviews the PR's head as it is now, so the commits since this review need no word.
    let carried = review
        .get("rebased")
        .and_then(|r| r["head_sha"].as_str())
        .is_some_and(|h| review.get("pr_head_sha").and_then(Value::as_str) == Some(h));
    if group != "done" && !rerun && carried {
        // A no-op rebase carried the review forward to the PR's newest head.
        let reviewed = review["ended_at"]
            .as_str()
            .or(review["started_at"].as_str())
            .unwrap_or_default();
        detail.push(format!(
            "rebased, no code change · review from {} still applies",
            short_time(reviewed, now)
        ));
    } else if group != "done"
        && !rerun
        && review.get("pr_state").and_then(Value::as_str) == Some("open")
        && review["head_sha"] != review["pr_head_sha"]
    {
        detail.push(match review.get("new_commits").and_then(Value::as_u64) {
            Some(1) => "1 new commit since review".into(),
            Some(n) if n > 0 => format!("{n} new commits since review"),
            _ => "new commits since review".into(),
        });
    }
    let title = match (review["title"].as_str(), repo) {
        (Some(t), _) => t.to_string(),
        (None, Some(r)) => format!("{r}#{pr}"),
        (None, None) => format!("PR #{pr}"),
    };
    let updated = review
        .get("rerun_queued_at")
        .filter(|_| rerun)
        .cloned()
        .or_else(|| review["submitted"]["at"].as_str().map(|s| json!(s)))
        .or_else(|| {
            if review["ended_at"].is_null() {
                None
            } else {
                Some(review["ended_at"].clone())
            }
        });
    json!({
        "id": review["run_id"],
        "group": group,
        "title": title,
        "detail": detail.join(" · "),
        "dot": dot,
        "project": null,
        "updated_at": updated.unwrap_or_else(|| review["started_at"].clone()),
        "route": format!("/reviews/{}", review["run_id"].as_str().unwrap_or_default()),
        "actions": actions,
    })
}

/// The fields of Prompting Time's status format 2: Whooper's agent row, the causes that stop every
/// review as blockers, and the newest review of each PR the user did not remove as items, at most 50,
/// those still current before the finished ones and each part newest first.
fn status_v2(status: &Object, now: &Zoned) -> Object {
    let (blocked, last, round) = (&status["blocked"], &status["last_round"], &status["round"]);
    let agent = if !blocked.is_null() {
        json!({"words": format!("Can't review · {}", blocked["summary"].as_str().unwrap_or_default()), "dot": "error"})
    } else if round["running"] == true {
        let prs: Vec<&str> = round["reviewing"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let words = match prs[..] {
            [] => "Polling now".into(),
            [pr] => format!("Reviewing {pr}"),
            _ => format!("Reviewing {} PRs", prs.len()),
        };
        json!({"words": words, "dot": "running"})
    } else if status["paused"] == true {
        json!({"words": "Paused", "dot": "idle"})
    } else {
        let upcoming = status["next_round"].as_str().map(|n| short_time(n, now));
        if last["result"] == "poll_failed" {
            let mut words = format!(
                "Poll failed {}",
                short_time(last["ended_at"].as_str().unwrap_or_default(), now)
            );
            if let Some(u) = &upcoming {
                words.push_str(&format!(" · next try {u}"));
            }
            json!({"words": words, "dot": "error"})
        } else {
            json!({"words": upcoming.map_or("Running".into(), |u| format!("Running · next poll {u}")), "dot": "idle"})
        }
    };
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for review in status["reviews"].as_array().into_iter().flatten() {
        let review = review.as_object().unwrap();
        if !seen.insert((review["repo"].to_string(), review["pr"].to_string())) {
            continue;
        }
        if let Some(group) = review_group(review) {
            items.push((review, review_item(review, group, now)));
        }
    }
    let mut causes: Vec<(String, String)> = Vec::new();
    if !blocked.is_null() {
        causes.push((
            blocked["id"].as_str().unwrap_or_default().into(),
            blocked["summary"].as_str().unwrap_or_default().into(),
        ));
    }
    for (review, item) in &items {
        if item["group"] == "waiting" && !review["cause"].is_null() {
            let id = review["cause"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if !causes.iter().any(|(c, _)| *c == id) {
                causes.push((
                    id,
                    review["cause"]["summary"]
                        .as_str()
                        .unwrap_or_default()
                        .into(),
                ));
            }
        }
    }
    let mut ordered: Vec<Value> = items.into_iter().map(|(_, item)| item).collect();
    let time = |item: &Value| {
        fsx::parse_time(item["updated_at"].as_str().unwrap_or_default())
            .unwrap_or(Timestamp::UNIX_EPOCH)
    };
    // Stable sorts keep equal keys in order, so each part stays newest first.
    ordered.sort_by_key(|item| std::cmp::Reverse(time(item)));
    ordered.sort_by_key(|item| item["group"] == "done");
    let truncated = ordered.len() > STATUS_ITEMS;
    ordered.truncate(STATUS_ITEMS);
    json!({
        "format": 2,
        "agent": agent,
        "blockers": causes.iter().map(|(id, title)| json!({"id": id, "title": title, "dot": "error", "route": format!("/causes/{id}"), "action": "round"})).collect::<Vec<_>>(),
        "items": ordered,
        "truncated": truncated,
    })
    .as_object()
    .cloned()
    .unwrap()
}

/// Whooper's status for whooper-status: whether whooper-run's round runs and what it reviews, whether
/// Whooper is paused, when the next scheduled round starts, how the last round ended, what blocks
/// every review, the reviews of the last 30 days, how many rounds started on each of the last 15 local
/// days by result, and beside them the same status in Prompting Time's status format 2.
pub fn read_status(state: &Path) -> Result<Value> {
    let read = |name: &str| fsx::read_text(&state.join(name));
    let (looping, current, record) = {
        let _held = lock::reading(state);
        let looping = lock::holder(&state.join("run.lock"), "whooper-run");
        let current = lock::holder(&state.join("round.lock"), "whooper-round");
        let record =
            current.and_then(|_| fsx::read_json(&state.join("round.lock").join("round.json")));
        (looping, current, record)
    };
    // whooper-run writes next-round before each wait and deletes it when the round is due.
    let next_round = looping
        .and_then(|_| read("next-round"))
        .and_then(|t| t.trim().parse::<i64>().ok());
    let last = read("last-round.json")
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object);
    let rounds: Vec<Value> = read("rounds.jsonl")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let now = fsx::now();
    let today = now.date();
    let days: Vec<Date> = (0..ROUND_DAYS)
        .rev()
        .map(|back| today.checked_sub(jiff::Span::new().days(back)).unwrap())
        .collect();
    let mut by_day: HashMap<Date, HashMap<String, i64>> =
        days.iter().map(|d| (*d, HashMap::new())).collect();
    for r in &rounds {
        if let Some(started) = r["started_at"].as_i64() {
            let day = Timestamp::from_second(started)
                .unwrap()
                .to_zoned(TimeZone::system())
                .date();
            if let Some(counts) = by_day.get_mut(&day) {
                *counts
                    .entry(r["result"].as_str().unwrap_or_default().to_string())
                    .or_default() += 1;
            }
        }
    }
    let reviews = read_reviews(
        state,
        now.timestamp() - jiff::SignedDuration::from_hours(24 * REVIEW_DAYS),
    )?;
    let local = |v: &Value| v.as_i64().map(local_time);
    let last_round = last.map(|mut l| {
        let started = local(&l["started_at"]);
        let ended = local(&l["ended_at"]);
        l["started_at"] = json!(started);
        l["ended_at"] = json!(ended);
        l
    });
    let mut status = json!({
        "paused": state.join("paused").exists(),
        "next_round": next_round.map(local_time),
        "round": {
            "running": current.is_some(),
            "started_at": record.as_ref().and_then(|r| local(&r["started_at"])),
            "reviewing": reviewing_now(record.as_ref()),
        },
        "last_round": last_round,
        "sync": {
            "last": crate::sync::last(state).map(|mut l| { l.remove("prs"); l.remove("branches"); Value::Object(l) }),
            "to_ask": crate::sync::to_ask(state),
        },
        "blocked": read_blocked(&reviews),
        "reviews": reviews,
        "rounds_by_day": days.iter().map(|day| {
            let mut entry = serde_json::Map::new();
            entry.insert("date".into(), json!(day.to_string()));
            for result in ROUND_RESULTS {
                entry.insert(result.into(), json!(by_day[day].get(result).copied().unwrap_or(0)));
            }
            Value::Object(entry)
        }).collect::<Vec<_>>(),
    })
    .as_object()
    .cloned()
    .unwrap();
    let v2 = status_v2(&status, &now);
    status.extend(v2);
    Ok(Value::Object(status))
}

/// The PRs the running round reviews now, from its round.json: a list, which a round from before
/// rounds ran reviews at once kept as one PR or null.
fn reviewing_now(record: Option<&Value>) -> Value {
    match record.map(|r| &r["reviewing"]) {
        Some(Value::Array(prs)) => json!(prs),
        Some(Value::String(pr)) => json!([pr]),
        _ => json!([]),
    }
}

/// Adds entry, a round that ended or one whooper-run skipped, to rounds.jsonl, the history
/// whooper-status counts by day: one JSON object a line, oldest first, each round that started on one
/// of the last 15 local days. The file is rewritten through a rename under the state folder's lock,
/// so of two rounds that end at once neither drops the other's line.
pub fn add_round(state: &Path, entry: &Value) -> Result<()> {
    let path = state.join("rounds.jsonl");
    let first_day = fsx::now()
        .date()
        .checked_sub(jiff::Span::new().days(ROUND_DAYS - 1))
        .unwrap();
    let _lock = fsx::folder_lock(state)?;
    let mut lines: Vec<String> = fsx::read_text(&path)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    lines.push(serde_json::to_string(entry)?);
    let kept: String = lines
        .into_iter()
        .filter(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v["started_at"].as_i64())
                .is_some_and(|s| {
                    Timestamp::from_second(s)
                        .unwrap()
                        .to_zoned(TimeZone::system())
                        .date()
                        >= first_day
                })
        })
        .map(|line| format!("{line}\n"))
        .collect();
    fsx::write_file(&path, &kept, false)?;
    Ok(())
}

/// whooper-show's co_change: a file outside the PR counts when it changed in at least 60% of the
/// commits of one of the PR's files in the 90 days before the review started, and in at least 3 of
/// them; at most 5 show.
const CO_CHANGE_DAYS: i64 = 90;

/// The log of the step a failed review stopped at that failure.json names, such as setup.log with
/// everything the setup script printed, as its path, or None when it names none the run has.
fn failure_log(run: &Path) -> Option<String> {
    let saved = read_object(&run.join("failure.json"))?;
    let name = str_of(&saved, "log")?;
    let fits = !name.is_empty() && !name.contains('/') && name != "." && name != "..";
    let path = run.join(name);
    (fits && path.is_file()).then(|| path.display().to_string())
}

/// One review run for Prompting Time's review screen, as whooper-show prints it.
/// rebased.json with lines: where each finding and added comment sits at the head a no-op rebase
/// carried the review to, by ID, {path, side, line}, or null for one whose line has no place there and
/// needs a new look; null for a run that does not carry forward.
fn rebased_at_head(run: &Path, findings: Option<&Value>, drafts: Option<&Value>) -> Value {
    let Value::Object(mut out) = rebased(run) else {
        return Value::Null;
    };
    let comments: Vec<Value> = findings
        .and_then(|f| f["findings"].as_array())
        .into_iter()
        .flatten()
        .chain(
            drafts
                .and_then(|d| d["comments"].as_array())
                .into_iter()
                .flatten(),
        )
        .cloned()
        .collect();
    let lines = crate::rebase::lines_at_head(run, &comments).unwrap_or_default();
    out.insert("lines".into(), Value::Object(lines));
    Value::Object(out)
}

pub fn show_review(state: &Path, run_id: &str) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    let Some((started, pr)) = parse_run_id(run_id).filter(|_| run.is_dir()) else {
        fail!(
            "whooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    };
    let schema = findings_schema()?;
    let review = read_review(&run, &running_runs(state), &schema);
    let (title, author) = title_and_author(&run);
    let text = |name: &str| fsx::read_text(&run.join(name));
    let patch = text("diff.patch");
    let ended = review.outcome != "running";
    let (overview, dropped) = if ended {
        diff::read_overview(&run, patch.as_deref().unwrap_or(""))
    } else {
        (None, None)
    };
    let item = review.item.clone();
    let repo = item
        .as_ref()
        .and_then(|i| str_of(i, "repo"))
        .map(String::from);
    let head = item
        .as_ref()
        .and_then(|i| str_of(i, "head_sha"))
        .map(String::from);
    let newest = repo.as_ref().and_then(|r| {
        pr_head(state, &polled_heads(state, &requested_heads(state)), r, pr)
            .as_str()
            .map(String::from)
    });
    let since = match (&head, &newest, &repo) {
        (Some(h), Some(n), _) if h == n => json!([]),
        (Some(h), Some(n), Some(r)) => {
            diff::clone_log(r, &["--first-parent", &format!("{h}..{n}")])
                .map_or(Value::Null, Value::Array)
        }
        _ => Value::Null,
    };
    let files = diff::diff_files(patch.as_deref().unwrap_or(""));
    let paths: HashSet<String> = files
        .iter()
        .flat_map(|f| [Some(f.path.clone()), f.old.clone()])
        .flatten()
        .collect();
    let merge_base = item
        .as_ref()
        .and_then(|i| str_of(i, "merge_base"))
        .map(String::from);
    let history = match (&repo, &merge_base) {
        (Some(r), Some(base)) if !paths.is_empty() => {
            let since = (started - jiff::SignedDuration::from_hours(24 * CO_CHANGE_DAYS))
                .to_zoned(TimeZone::UTC);
            diff::clone_log(
                r,
                &[
                    &format!("--since={}", fsx::iso(&since)),
                    "--no-merges",
                    base,
                ],
            )
        }
        _ => None,
    };
    let commits: Vec<HashSet<String>> = history
        .unwrap_or_default()
        .iter()
        .map(|c| {
            c["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str().map(String::from))
                .collect()
        })
        .collect();
    // Each finding says whether its line is in the diff, where GitHub takes an inline comment, so the
    // page can say why one it leaves out by default can't post.
    let findings = review.findings.clone().map(|mut result| {
        for f in result["findings"].as_array_mut().into_iter().flatten() {
            f["in_diff"] = json!(diff::finding_in_diff(&files, f));
        }
        result
    });
    let asks: Vec<Value> = crate::ask::ask_files(&run)
        .iter()
        .filter_map(|p| crate::ask::read_ask(p))
        .collect();
    let after = |name: &str| {
        if ended {
            read_object(&run.join(name))
                .map(Value::Object)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    };
    Ok(json!({
        "run_id": run_id,
        "run": item,
        "title": title,
        "author": author,
        "outcome": review.outcome,
        "findings": findings,
        "safe_to_approve": review.safe,
        "drafts": if review.findings.is_some() { submit::read_drafts(&run).ok() } else { None },
        "diff": patch,
        "failure": text("failure.txt"),
        "failure_log": failure_log(&run),
        "asks": asks,
        "submitted": review.posted,
        "cause": review.cause,
        "head_sha": head,
        "rebased": rebased_at_head(&run, findings.as_ref(), review.findings.as_ref().and_then(|_| submit::read_drafts(&run).ok()).as_ref()),
        "skipped_by_user": review.skipped,
        "removed_by_user": review.removed,
        "overview": if dropped.is_some() { Value::Null } else { overview.unwrap_or(Value::Null) },
        "commits_since_review": since,
        "co_change": diff::co_change(&commits, &paths),
        "connections": after("connections.json"),
        "test_gaps": after("test_gaps.json"),
        "examples": after("examples.json"),
        "places_patch": if ended { text("places.patch") } else { None },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cause(id: &str) -> Value {
        let (_, summary, scope) = CAUSES.iter().find(|(c, ..)| *c == id).unwrap();
        json!({"id": id, "summary": summary, "scope": scope})
    }

    #[test]
    fn a_setup_script_that_cannot_reach_docker_stops_every_review() {
        for output in [
            // OrbStack with a newer docker CLI, after a warning of the script's own.
            "! You are not logged in to FloxHub. Run 'flox auth login' to log in.\nfailed to connect to the docker API at unix:///Users/sam/.orbstack/run/docker.sock; check if the path is correct and if the daemon is running: dial unix /Users/sam/.orbstack/run/docker.sock: connect: no such file or directory\n",
            // Docker Desktop, from docker run, and colima.
            "docker: Cannot connect to the Docker daemon at unix:///Users/sam/.docker/run/docker.sock. Is the docker daemon running?\nRun 'docker run --help' for more information\n",
            "Cannot connect to the Docker daemon at unix:///Users/sam/.colima/default/docker.sock. Is the docker daemon running?\n",
        ] {
            assert_eq!(failure_cause("setup", output), cause("docker_unavailable"));
        }
        assert_eq!(cause("docker_unavailable")["scope"], "all");
    }

    #[test]
    fn any_other_setup_failure_stops_every_review_too() {
        for output in [
            "",
            "make: *** [migrate] Error 1\n",
            "docker: Error response from daemon: Conflict. The container name \"/whooper-postgres\" is already in use.\n",
        ] {
            assert_eq!(failure_cause("setup", output), cause("setup_failed"));
        }
        assert_eq!(cause("setup_failed")["scope"], "all");
    }

    #[test]
    fn a_fetch_github_refuses_for_want_of_a_login_stops_every_review() {
        for output in [
            // git with gh as its credential helper, signed out, and no terminal to ask on.
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled\n",
            "fatal: could not read Username for 'https://github.com': Device not configured\n",
            // git with a token GitHub no longer takes.
            "remote: Invalid username or token. Password authentication is not supported for Git operations.\nfatal: Authentication failed for 'https://github.com/example-org/example-repo.git/'\n",
            // gh itself.
            "To get started with GitHub CLI, please run:  gh auth login\nAlternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.\n",
            "HTTP 401: Bad credentials (https://api.github.com/graphql)\nTry authenticating with:  gh auth login\n",
        ] {
            assert_eq!(failure_cause("fetch", output), cause("gh_signed_out"));
        }
        assert_eq!(cause("gh_signed_out")["scope"], "all");
    }

    #[test]
    fn any_other_fetch_failure_is_unknown() {
        for output in [
            "fatal: couldn't find remote ref no-such-branch\n",
            "fatal: unable to access 'https://github.com/example-org/example-repo.git/': Could not resolve host: github.com\n",
        ] {
            assert_eq!(failure_cause("fetch", output), cause("unknown"));
        }
    }

    #[test]
    fn the_other_steps_name_their_cause_whatever_they_printed() {
        for (step, id, scope) in [
            ("clone", "repo_not_configured", "pr"),
            ("time-limit", "time_limit", "pr"),
            ("findings", "agent_no_findings", "pr"),
            ("prepare", "unknown", "pr"),
            ("review", "unknown", "pr"),
            ("interrupted", "unknown", "pr"),
            ("", "unknown", "pr"),
        ] {
            // Docker's and gh's messages count only for the steps that run them.
            let got = failure_cause(step, "Cannot connect to the Docker daemon. gh auth login");
            assert_eq!(got, cause(id), "{step}");
            assert_eq!(got["scope"], scope);
        }
    }

    #[test]
    fn each_cause_has_the_summary_and_scope_the_page_shows() {
        let all: Vec<Value> = CAUSES.iter().map(|(id, ..)| cause(id)).collect();
        assert_eq!(
            Value::Array(all),
            json!([
                {"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"},
                {"id": "setup_failed", "summary": "The repo's setup script failed", "scope": "all"},
                {"id": "gh_signed_out", "summary": "gh isn't signed in to GitHub", "scope": "all"},
                {"id": "repo_not_configured", "summary": "Whooper isn't set up for this repo", "scope": "pr"},
                {"id": "agent_no_findings", "summary": "The review agent left no usable findings", "scope": "pr"},
                {"id": "time_limit", "summary": "The review ran past its time limit", "scope": "pr"},
                {"id": "unknown", "summary": "The review stopped unexpectedly", "scope": "pr"},
            ])
        );
    }

    fn skipped(started: i64) -> Value {
        json!({"started_at": started, "ended_at": null, "result": "skipped", "selected": 0,
               "reason": "Whooper is paused"})
    }

    fn history(state: &Path) -> Vec<Value> {
        fs::read_to_string(state.join("rounds.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn the_round_history_keeps_the_rounds_of_the_last_15_days_oldest_first() {
        let state = tempfile::tempdir().unwrap();
        let now = Timestamp::now().as_second();
        let old = now - 20 * 86400;
        for n in 0..5 {
            add_round(state.path(), &skipped(old + 60 * n)).unwrap();
        }
        // Written through a rename, which leaves no temporary file behind.
        let names: Vec<String> = fsx::entries(state.path())
            .iter()
            .map(|p| fsx::name_of(p))
            .collect();
        assert_eq!(names, ["rounds.jsonl"]);
        for n in 0..3 {
            add_round(state.path(), &skipped(now + 60 * n)).unwrap();
        }
        let starts: Vec<Value> = history(state.path())
            .iter()
            .map(|r| r["started_at"].clone())
            .collect();
        assert_eq!(
            starts,
            (0..3).map(|n| json!(now + 60 * n)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn rounds_that_end_at_once_all_stay_in_the_history() {
        // whooper run adds a round it skips while a round run by hand ends.
        let state = tempfile::tempdir().unwrap();
        let now = Timestamp::now().as_second();
        let writers: Vec<_> = (0..8)
            .map(|n| {
                let state = state.path().to_path_buf();
                std::thread::spawn(move || add_round(&state, &skipped(now + n)).unwrap())
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let mut starts: Vec<i64> = history(state.path())
            .iter()
            .map(|r| r["started_at"].as_i64().unwrap())
            .collect();
        starts.sort();
        assert_eq!(starts, (0..8).map(|n| now + n).collect::<Vec<_>>());
    }

    fn v2_now() -> Zoned {
        "2031-07-30T15:00:00-07:00[America/Los_Angeles]"
            .parse()
            .unwrap()
    }

    /// A review that started minutes_ago before v2_now and ended a minute later, look_first, waiting for
    /// the user.
    fn v2_review(minutes_ago: i64, pr: i64, fields: Value) -> Value {
        let at = |m: i64| {
            v2_now()
                .checked_sub(jiff::Span::new().minutes(m))
                .unwrap()
                .strftime("%Y-%m-%dT%H:%M:%S%:z")
                .to_string()
        };
        let mut r = json!({"run_id": format!("run-{pr}-{minutes_ago}"), "repo": "example-org/example-repo", "pr": pr,
            "title": "T", "author": null, "url": null, "started_at": at(minutes_ago), "ended_at": at(minutes_ago - 1),
            "outcome": "reviewed", "verdict": "look_first", "skipped": false, "findings": 0, "safe_to_approve": false,
            "submitted": null, "needs_you": true, "cause": null, "head_sha": "h1", "pr_head_sha": null,
            "skipped_by_user": false, "removed_by_user": false});
        for (k, v) in fields.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    }

    fn v2(reviews: Vec<Value>, fields: Value) -> Object {
        let mut status = json!({"blocked": null, "last_round": null, "round": {"running": false, "reviewing": []},
            "paused": false, "next_round": null, "reviews": reviews});
        for (k, v) in fields.as_object().unwrap() {
            status[k] = v.clone();
        }
        status_v2(status.as_object().unwrap(), &v2_now())
    }

    fn with_fields(a: Value, b: Value) -> Value {
        let mut a = a;
        for (k, v) in b.as_object().unwrap() {
            a[k] = v.clone();
        }
        a
    }

    #[test]
    fn each_review_goes_in_the_group_prompting_time_placed_it_in_before_format_2() {
        let failed = json!({"outcome": "failed", "verdict": null});
        let running =
            json!({"outcome": "running", "verdict": null, "needs_you": false, "ended_at": null});
        let waiting = json!({"outcome": "waiting", "verdict": null, "needs_you": false});
        for (fields, group, dot) in [
            (json!({}), "look", "attention"),
            (
                json!({"safe_to_approve": true, "verdict": "approve_once_ci_passes"}),
                "ready",
                "success",
            ),
            // A review the user skipped is done, even one that failed.
            (
                json!({"skipped_by_user": true, "needs_you": false}),
                "done",
                "idle",
            ),
            (
                with_fields(
                    failed.clone(),
                    json!({"skipped_by_user": true, "needs_you": false}),
                ),
                "done",
                "idle",
            ),
            (
                with_fields(failed.clone(), json!({"cause": cause("time_limit")})),
                "failed",
                "error",
            ),
            // A failure at a cause that stops every review waits with the others it stopped, still red.
            (
                with_fields(
                    failed.clone(),
                    json!({"cause": cause("docker_unavailable")}),
                ),
                "waiting",
                "error",
            ),
            (
                with_fields(
                    waiting.clone(),
                    json!({"cause": cause("docker_unavailable")}),
                ),
                "waiting",
                "idle",
            ),
            (
                with_fields(waiting.clone(), json!({"cause": cause("unknown")})),
                "reviewing",
                "idle",
            ),
            (running.clone(), "reviewing", "running"),
            // A review the agent declined waits on no one, until the user skips or submits it.
            (
                json!({"skipped": true, "needs_you": false}),
                "not-reviewed",
                "idle",
            ),
            (
                json!({"skipped": true, "needs_you": false, "skipped_by_user": true}),
                "done",
                "idle",
            ),
            // skip stopped the review.
            (
                with_fields(running.clone(), json!({"skipped_by_user": true})),
                "done",
                "idle",
            ),
        ] {
            let status = v2(vec![v2_review(5, 12, fields.clone())], json!({}));
            let item = &status["items"][0];
            assert_eq!(
                (&item["group"], &item["dot"]),
                (&json!(group), &json!(dot)),
                "{fields}"
            );
        }
    }

    #[test]
    fn a_review_that_runs_offers_only_skip_which_stops_it() {
        let running =
            json!({"outcome": "running", "verdict": null, "needs_you": false, "ended_at": null});
        for (fields, actions) in [
            (running.clone(), json!(["skip"])),
            (json!({}), json!(["retry", "skip", "remove"])),
            // Review anyway takes Rerun's place for a review the agent declined.
            (
                json!({"skipped": true, "needs_you": false}),
                json!(["review-anyway", "skip", "remove"]),
            ),
            (
                json!({"skipped_by_user": true, "needs_you": false}),
                json!(["retry", "remove"]),
            ),
            (
                with_fields(running.clone(), json!({"skipped_by_user": true})),
                json!([]),
            ),
        ] {
            let status = v2(vec![v2_review(5, 12, fields.clone())], json!({}));
            assert_eq!(status["items"][0]["actions"], actions, "{fields}");
        }
        // A review the user removed is in no group.
        let removed = v2(
            vec![v2_review(
                5,
                12,
                json!({"removed_by_user": true, "needs_you": false}),
            )],
            json!({}),
        );
        assert_eq!(removed["items"], json!([]));
    }

    #[test]
    fn a_queued_rerun_moves_its_review_to_reviewing_and_says_when_it_runs() {
        let queued_at = "2031-07-30T14:58:00-07:00";
        let failed = json!({"outcome": "failed", "verdict": null, "author": "alice",
                            "cause": cause("setup_failed"), "rerun_queued_at": queued_at});
        for (fields, group, dot, detail) in [
            (
                with_fields(failed.clone(), json!({"rerun_runs_now": false})),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · next round",
            ),
            (
                with_fields(failed.clone(), json!({"rerun_runs_now": true})),
                "reviewing",
                "running",
                "example-repo#12 · @alice · Rerun queued · runs now",
            ),
            // The commits since the review need no word, since the rerun reviews them.
            (
                with_fields(
                    failed.clone(),
                    json!({"pr_state": "open", "pr_head_sha": "h2", "new_commits": 2}),
                ),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · next round",
            ),
            // Without a queued rerun it waits with the others the setup script stopped.
            (
                with_fields(failed.clone(), json!({"rerun_queued_at": null})),
                "waiting",
                "error",
                "example-repo#12 · @alice · The repo's setup script failed",
            ),
            // A skip after the rerun holds it back, so the review is done.
            (
                with_fields(failed.clone(), json!({"skipped_by_user": true})),
                "done",
                "idle",
                "example-repo#12 · @alice · skipped",
            ),
        ] {
            let status = v2(vec![v2_review(5, 12, fields.clone())], json!({}));
            let item = &status["items"][0];
            assert_eq!(
                (&item["group"], &item["dot"], &item["detail"]),
                (&json!(group), &json!(dot), &json!(detail)),
                "{fields}"
            );
        }
        let queued = v2(vec![v2_review(5, 12, failed.clone())], json!({}));
        assert_eq!(queued["items"][0]["updated_at"], json!(queued_at));
    }

    #[test]
    fn status_lists_the_current_items_before_the_finished_ones_and_at_most_50() {
        let done = v2_review(1, 1, json!({"skipped_by_user": true, "needs_you": false}));
        let current: Vec<Value> = (0..50)
            .map(|i| v2_review(10 + i, 100 + i, json!({})))
            .collect();
        let mut all = vec![done.clone()];
        all.extend(current.clone());
        let status = v2(all, json!({}));
        let ids: Vec<&Value> = status["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| &i["id"])
            .collect();
        let want: Vec<&Value> = current.iter().map(|r| &r["run_id"]).collect();
        assert_eq!(ids, want);
        assert_eq!(status["truncated"], true);
        let mut fewer = vec![done.clone()];
        fewer.extend(current[..49].iter().cloned());
        let status = v2(fewer, json!({}));
        assert_eq!(
            status["items"].as_array().unwrap().last().unwrap()["id"],
            done["run_id"]
        );
        assert_eq!(status["truncated"], false);
    }

    #[test]
    fn blockers_name_the_blocked_cause_then_each_other_one_a_newest_review_waits_at() {
        let blocked = with_fields(
            cause("gh_signed_out"),
            json!({"since": "2031-07-30T15:00:00-07:00", "waiting": 0}),
        );
        let reviews = vec![
            v2_review(
                5,
                1,
                json!({"outcome": "failed", "cause": cause("setup_failed")}),
            ),
            v2_review(
                6,
                2,
                json!({"outcome": "waiting", "needs_you": false, "cause": cause("setup_failed")}),
            ),
            // A failure of the PR's own stops no other review.
            v2_review(
                7,
                3,
                json!({"outcome": "failed", "cause": cause("time_limit")}),
            ),
        ];
        let status = v2(reviews, json!({ "blocked": blocked }));
        let got: Vec<Value> = status["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| json!([b["id"], b["title"], b["route"]]))
            .collect();
        assert_eq!(
            got,
            vec![
                json!([
                    "gh_signed_out",
                    "gh isn't signed in to GitHub",
                    "/causes/gh_signed_out"
                ]),
                json!([
                    "setup_failed",
                    "The repo's setup script failed",
                    "/causes/setup_failed"
                ]),
            ]
        );
    }

    #[test]
    fn the_agent_row_says_what_whooper_does_as_prompting_time_worded_it_before_format_2() {
        let (today, monday) = ("2031-07-30T15:45:00-07:00", "2031-07-28T10:00:00-07:00");
        let now = v2_now();
        assert_eq!(
            (short_time(today, &now), short_time(monday, &now)),
            ("3:45 PM".into(), "Mon 10:00 AM".into())
        );
        assert_eq!(
            (
                short_date(today, &now),
                short_date(monday, &now),
                short_date("2030-11-24T09:05:00-08:00", &now)
            ),
            ("3:45 PM".into(), "Jul 28".into(), "Nov 24, 2030".into())
        );
        let failed = json!({"started_at": monday, "ended_at": "2031-07-30T14:50:00-07:00", "result": "poll_failed",
            "selected": 0, "reviews": []});
        for (fields, agent) in [
            (json!({}), json!({"words": "Running", "dot": "idle"})),
            (
                json!({"next_round": today}),
                json!({"words": "Running · next poll 3:45 PM", "dot": "idle"}),
            ),
            (
                json!({"last_round": failed, "next_round": today}),
                json!({"words": "Poll failed 2:50 PM · next try 3:45 PM", "dot": "error"}),
            ),
            (
                json!({"paused": true, "next_round": today}),
                json!({"words": "Paused", "dot": "idle"}),
            ),
            (
                json!({"round": {"running": true, "reviewing": []}}),
                json!({"words": "Polling now", "dot": "running"}),
            ),
            (
                json!({"round": {"running": true, "reviewing": ["example-org/example-repo#12"]}, "paused": true}),
                json!({"words": "Reviewing example-org/example-repo#12", "dot": "running"}),
            ),
            (
                json!({"round": {"running": true, "reviewing": ["example-org/example-repo#12", "example-org/example-repo#13", "sample-org/plain-repo#4"]}}),
                json!({"words": "Reviewing 3 PRs", "dot": "running"}),
            ),
            (
                json!({"blocked": with_fields(cause("docker_unavailable"), json!({"since": today, "waiting": 2})),
                    "round": {"running": true, "reviewing": []}}),
                json!({"words": "Can't review · Docker isn't running", "dot": "error"}),
            ),
        ] {
            assert_eq!(v2(vec![], fields.clone())["agent"], agent, "{fields}");
        }
    }
}
