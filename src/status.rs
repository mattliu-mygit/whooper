//! What wooper-status, wooper-reviews, and wooper-show print: the round history, what blocks every
//! review, and with --reviews the reviews of the last 30 days; each PR's newest review since a time
//! and each older one that waits on the user; and one review in full, read from the state folder
//! without calling GitHub, Slack, or a model.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use eevee_chat::store::Window;
use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};
use regex::Regex;
use serde_json::{Value, json};

use crate::activity::Run;
use crate::cache;
use crate::diff;
use crate::fail;
use crate::fsx::{self, Object, Result, local_time, read_object, str_of};
use crate::lock;
use crate::request::{Branches, Ref, list_stacks};
use crate::submit;
use crate::work::MAX_FAILURES;

/// wooper-status lists the review runs that started in the last 30 days.
const REVIEW_DAYS: i64 = 30;
/// wooper-status counts the rounds that started on each of the last 15 local days, by result.
pub const ROUND_DAYS: i64 = 15;
const ROUND_RESULTS: [&str; 4] = ["done", "poll_failed", "interrupted", "skipped"];
/// Status format 2 lists at most this many items.
const STATUS_ITEMS: usize = 50;
/// The empty file wooper-stop leaves in the folder of a running review it stops, so the review says
/// the user stopped it; it fails as any review does, and later rounds retry it.
pub const STOPPED_BY_USER: &str = "stopped-by-user";
/// The empty file a review leaves in its lock folder once its findings and its PR's record are written,
/// while its teardown and cleanup go on (src/review.rs): every reader of what runs treats it as ended,
/// and a round starts its next review. The lock stays until the cleanup ends, so a sweep leaves the
/// review's files alone (src/clean.rs) and no new review of the PR starts meanwhile.
pub const FINISHING: &str = "finishing";
/// The file a running review's watchdog keeps its progress in (src/watch.rs).
pub const PROGRESS: &str = "progress.json";
/// The empty file wooper-remove leaves in the folder of a local review the user removed from their
/// lists. Local work has no PR, so no intent (crate::intent), which a PR's review gets instead.
pub const LOCAL_REMOVED: &str = "removed-by-user";
/// The file wooper-review leaves in the folder of a review it stopped because GitHub merged or closed
/// the PR before the review got its commits: {"state": "merged" or "closed"}. Its outcome is
/// not_reviewed.
pub const NOT_REVIEWED: &str = "not-reviewed.json";

/// What a review whose PR GitHub merged or closed before it started says, by the state NOT_REVIEWED
/// holds, such as "Merged before the review started · nothing to review".
pub fn nothing_to_review(run: &Path) -> Option<String> {
    let saved = read_object(&run.join(NOT_REVIEWED))?;
    let word = if str_of(&saved, "state") == Some("closed") {
        "Closed"
    } else {
        "Merged"
    };
    Some(format!(
        "{word} before the review started · nothing to review"
    ))
}

/// The UTC start time and the PR number in a review run's ID, such as 20310727T010246Z-12, or None
/// for a name that is not a run ID.
pub fn parse_run_id(run_id: &str) -> Option<(Timestamp, i64)> {
    static RUN_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]{8})T([0-9]{6})Z-([0-9]+)$").unwrap());
    let m = RUN_ID.captures(run_id)?;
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

/// The time a new run ID or local work item is named for: now, or the instant WOOPER_RUN_CLOCK gives
/// (such as 2031-07-27T01:02:46Z), which the black-box tests set so two runs started at once take
/// the same second, as they can at any time.
pub fn run_clock() -> Timestamp {
    std::env::var("WOOPER_RUN_CLOCK")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(Timestamp::now)
}

/// The suffix of a local review's run ID, <stamp>-local (wooper review-local-work).
pub const LOCAL_RUN: &str = "-local";

/// When the local review run_id started, for a run ID of the form <stamp>-local, which parse_run_id
/// refuses, so no PR's sync, follow-up, carried drafts, or re-review takes a local review for a PR's.
pub fn parse_local_run_id(run_id: &str) -> Option<Timestamp> {
    let stamp = run_id.strip_suffix(LOCAL_RUN)?;
    parse_run_id(&format!("{stamp}-0")).map(|(at, _)| at)
}

/// Whether run_id names a review run, of a PR or of local work.
pub fn is_run_id(run_id: &str) -> bool {
    parse_run_id(run_id).is_some() || parse_local_run_id(run_id).is_some()
}

/// The folder of the review run run_id under the state folder, for command, such as wooper-park:
/// refuses a run ID that names no run folder, so a path such as ../x reads nothing outside runs/.
pub fn run_dir(state: &Path, run_id: &str, command: &str) -> Result<PathBuf> {
    let run = state.join("runs").join(run_id);
    if !is_run_id(run_id) || !run.is_dir() {
        fail!(
            "{command}: no run {run_id} in {}",
            state.join("runs").display()
        );
    }
    Ok(run)
}

/// The IDs of the review runs a live wooper-review still runs, each with the process ID its lock
/// names: the PR's lock names the run in run_id, and its process runs wooper-review. A lock whose
/// process is gone, or now runs another program, is stale, and a review that wrote its findings and
/// only cleans up (FINISHING) has ended.
pub fn running_runs(state: &Path) -> HashMap<String, i64> {
    let held = held_locks(state);
    let live = lock::Processes::of(held.iter().map(|(pid, _)| *pid));
    running_of(held, &live)
}

/// Whether run_id's wooper-review still runs, its teardown and cleanup after its findings included.
fn review_lives(state: &Path, run_id: &str) -> bool {
    fsx::entries(&state.join("locks")).iter().any(|lock| {
        let named = fs::read_to_string(lock.join("run_id")).is_ok_and(|r| r.trim() == run_id);
        named
            && eevee_os::run_lock::pid_in(lock)
                .map(i64::from)
                .is_some_and(|pid| lock::Processes::of([pid]).runs(pid, "wooper-review"))
    })
}

/// Each PR lock's process ID with the run it names, read before ps is asked which of them live, but for
/// a review that only finishes (FINISHING).
fn held_locks(state: &Path) -> Vec<(i64, String)> {
    fsx::entries(&state.join("locks"))
        .iter()
        .filter(|lock| !lock.join(FINISHING).exists())
        .filter_map(|lock| {
            Some((
                eevee_os::run_lock::pid_in(lock).map(i64::from)?,
                fs::read_to_string(lock.join("run_id")).ok()?,
            ))
        })
        .collect()
}

/// The runs of the held locks whose process live says runs wooper-review, by run ID.
fn running_of(held: Vec<(i64, String)>, live: &lock::Processes) -> HashMap<String, i64> {
    held.into_iter()
        .filter(|(pid, _)| live.runs(*pid, "wooper-review"))
        .map(|(pid, run_id)| (run_id.trim().to_string(), pid))
        .collect()
}

/// What stops a review, by the cause's ID: a summary, and whether it stops every review ("all") or
/// only its PR's ("pr"). provider_full is no failure: a review on a provider with no room for it
/// waits for a later round, as does the rest of its round's queue (src/round.rs). no_github_login
/// stops no review that ran: wooper run polls only once the config has [user] github_login.
const CAUSES: [(&str, &str, &str); 12] = [
    ("docker_unavailable", "Docker isn't running", "all"),
    ("setup_failed", "The repo's setup script failed", "all"),
    ("gh_signed_out", "gh isn't signed in to GitHub", "all"),
    (
        "base_branch_gone",
        "The PR's base branch is gone from GitHub",
        "pr",
    ),
    (
        "commit_gone",
        "A commit of the PR is gone from GitHub",
        "pr",
    ),
    (
        "repo_not_configured",
        "Wooper isn't set up for this repo",
        "pr",
    ),
    (
        "agent_no_findings",
        "The review agent left no usable findings",
        "pr",
    ),
    ("time_limit", "The review ran past its time limit", "pr"),
    ("stopped_by_user", "You stopped the review", "pr"),
    ("unknown", "The review stopped unexpectedly", "pr"),
    ("provider_full", "The provider has no room", "pr"),
    (
        "no_github_login",
        "Set your GitHub login in Settings",
        "all",
    ),
];

/// The causes the settings give, which stop every review until Settings sets what they name, so their
/// blockers open Settings; a review that waited at one stops nothing once it is set.
const SETTINGS_CAUSES: [&str; 2] = ["no_github_login", "no_review_model"];

/// What the settings stop every review at, as causes: no_github_login without [user] github_login,
/// and no_review_model while the AI reviews run on has no review model.
pub fn unset(values: &Object) -> Vec<Value> {
    let login = (crate::config::github_login(values).is_empty()).then(|| cause("no_github_login"));
    let model = crate::config::review_model_missing(values).map(no_review_model);
    login.into_iter().chain(model).collect()
}

/// The cause no_review_model, naming agent, the AI reviews run on, which has no review model.
pub fn no_review_model(agent: crate::agent::Agent) -> Value {
    json!({"id": "no_review_model", "summary": format!("Choose a review model for {} in Settings", agent.label()), "scope": "all"})
}

/// CAUSES' cause id as {id, summary, scope}.
fn cause(id: &str) -> Value {
    let (_, summary, scope) = CAUSES.iter().find(|(c, ..)| *c == id).unwrap();
    json!({"id": id, "summary": summary, "scope": scope})
}

/// Why a review that waits on a provider with no room waits, as its row says: "held: the provider
/// has no room", as a held queue's rows say why the round holds them.
pub const NO_ROOM: &str = "the provider has no room";

/// What stopped a review, as {id, summary, scope}, from the step of wooper-review it stopped at and
/// that step's error output: the setup script's failure is docker_unavailable when it could not reach
/// Docker and setup_failed otherwise, and the fetch's is gh_signed_out when GitHub refused it for want
/// of a login, base_branch_gone when GitHub has no such branch as the base the review fetches by name,
/// and commit_gone when GitHub no longer has a commit it fetches, as after a force push; a stop the
/// user asked for (step stopped) is stopped_by_user, and a provider's quota (step quota) is
/// provider_full. Any other step, such as an interrupt, is unknown.
pub fn failure_cause(step: &str, output: &str) -> Value {
    static DOCKER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)Cannot connect to the Docker daemon|failed to connect to the docker API|Is the docker daemon running").unwrap()
    });
    static SIGNED_OUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)could not read Username for 'https://github\.com'|Invalid username or token|Authentication failed for 'https://github\.com/|gh auth login|Bad credentials",
        )
        .unwrap()
    });
    let (docker, signed_out) = (&*DOCKER, &*SIGNED_OUT);
    let id = match step {
        "setup" if docker.is_match(output) => "docker_unavailable",
        "setup" => "setup_failed",
        "fetch" if signed_out.is_match(output) => "gh_signed_out",
        "fetch" if output.contains("couldn't find remote ref") => "base_branch_gone",
        "fetch" if output.contains("not our ref") => "commit_gone",
        "clone" => "repo_not_configured",
        "time-limit" => "time_limit",
        "findings" => "agent_no_findings",
        "stopped" => "stopped_by_user",
        "quota" => "provider_full",
        _ => "unknown",
    };
    cause(id)
}

/// The cause wooper-review saved in failure.json as it stopped a failed review, or the one in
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

/// Ok when a review's findings.json, value, fits schema, and otherwise where it first breaks it, with
/// place naming the value. Its dropped, thread_replies, and carried lists are left out of the check:
/// submit::dropped_comments and submit::thread_replies check each item there on their own and skip one
/// that breaks the schema, and carried::finish moves a draft by line when its entry breaks it, so a bad
/// item never fails the run.
pub fn check_findings(
    value: &Value,
    schema: &Value,
    place: &str,
) -> std::result::Result<(), String> {
    crate::schema::check(&checked_part(value), schema, place)
}

/// Every place a review's findings.json, value, breaks schema, as check_findings words its first,
/// with the same lists left out; empty when it fits.
pub fn findings_problems(value: &Value, schema: &Value, place: &str) -> Vec<String> {
    crate::schema::problems(&checked_part(value), schema, place)
}

/// value without the lists check_findings leaves out.
fn checked_part(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(result) = value.as_object_mut() {
        result.remove("dropped");
        result.remove("thread_replies");
        result.remove("carried");
    }
    value
}

/// How the review in run went, as wooper-status and wooper-show report it.
pub struct Review {
    pub item: Option<Object>,
    pub outcome: &'static str,
    pub findings: Option<Value>,
    pub posted: Option<Object>,
    pub cause: Value,
    pub safe: bool,
}

/// Reads the review in the run folder: running while a live wooper-review runs it (running holds
/// those runs, running_runs); waiting for one wooper-round did not start; not_reviewed for one
/// wooper-review stopped because GitHub merged or closed the PR (NOT_REVIEWED); reviewed once it ended with
/// findings that fit the schema and without failure.txt; and failed otherwise. A file that is missing,
/// cut short, or does not fit reads as None, so a run folder Wooper cannot read gives a failed review
/// rather than an error. The posted review is submit.json once it says posted. It is safe to approve
/// once reviewed with nothing run_concerns argues against approving.
pub fn read_review(run: &Path, running: &HashMap<String, i64>, schema: &Value) -> Review {
    let (outcome, findings) = if running.contains_key(&fsx::name_of(run)) {
        ("running", None)
    } else if run.join("waiting.json").exists() {
        ("waiting", None)
    } else if run.join(NOT_REVIEWED).exists() {
        ("not_reviewed", None)
    } else {
        let result = fsx::read_json(&run.join("findings.json"))
            .filter(|r| r.is_object() && check_findings(r, schema, "findings.json").is_ok());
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
        safe,
    }
}

/// The run files a run's summary comes from: each one summarize reads, directly or through
/// read_review, title_and_author, patch_size, and rebased. Its saved copy is used only while these are
/// unchanged, so a file summarize starts to read must be added here.
const SUMMARY_FILES: &[&str] = &[
    "run.json",
    "findings.json",
    "failure.txt",
    "failure.json",
    "waiting.json",
    "submit.json",
    "drafts.json",
    "github.json",
    "diff.patch",
    "overview.json",
    "overview.invalid.json",
    NOT_REVIEWED,
    crate::rebase::REBASED,
    crate::follow_up::FILE,
    crate::carried::FILE,
];

/// The modification time of path in whole Unix seconds, or None when it cannot be read.
pub(crate) fn modified_unix(path: &Path) -> Option<u64> {
    Some(
        fs::metadata(path)
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

/// The version of what summarize saves, which the saved summaries keep across new builds
/// (cache::Index): bump it with any change that makes summarize, or what it calls, give another
/// value for the same files, or a summary saved before the change goes on serving.
/// tests::a_summary_is_what_summary_version_names pins one.
const SUMMARY_VERSION: u32 = 1;

/// The fields of run.json that the agents and the review read and no list does, which a summary
/// leaves out: the skills alone were half of 13 MB of summaries, which every list parsed. Of its
/// place a summary keeps the provider, and of its stack's PRs the branches (branches_of), which is all
/// the lists read of them.
const UNLISTED_ITEM: &[&str] = &[
    "skills",
    "skill_sources",
    "review_skills",
    "worktrees",
    "slack",
    "reason",
    "merge_base",
    "base_sha",
    "scope",
];

/// run.json without what no list reads (UNLISTED_ITEM), as a summary keeps it.
fn listed_item(mut item: Object) -> Object {
    item.retain(|key, _| !UNLISTED_ITEM.contains(&key.as_str()));
    if let Some(place) = item.get_mut("place").filter(|p| p.is_object()) {
        let provider = place["provider"].clone();
        *place = json!({ "provider": provider });
    }
    for entry in item
        .get_mut("stack")
        .and_then(|s| s.get_mut("prs"))
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(entry) = entry.as_object_mut() {
            entry.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "repo" | "pr" | "state" | "fork" | "base_ref" | "head_ref"
                )
            });
        }
    }
    item
}

/// What wooper status and wooper reviews read from a run folder's files, SUMMARY_FILES, for its
/// review: read_review's review as it reads with no review running, and the PR's title, author, and
/// size, with times in Unix seconds, so the saved summary holds nothing that depends on the time zone
/// or on what else runs. Its item is run.json as listed_item keeps it. Reader::record works out the
/// rest. A run is the same in every command, so its summary is saved (cache::Index) and worked out
/// again only once one of the files changes.
fn summarize(run: &Path, schema: &Value) -> Value {
    let review = read_review(run, &HashMap::new(), schema);
    let (title, author) = title_and_author(run);
    let (additions, deletions, changed_files) = patch_size(run);
    let f = review.findings.as_ref();
    let item = review.item.map(listed_item);
    json!({
        "item": item,
        "outcome": review.outcome,
        "verdict": f.map(|f| f["approval"]["verdict"].clone()),
        "verdict_reason": verdict_reason(run, f),
        "not_reviewed_reason": f.filter(|f| f["status"] == "skipped").map(|f| f["skip_reason"].clone()),
        "nothing_to_review": nothing_to_review(run),
        "findings": f.map(|f| f["findings"].as_array().map_or(0, Vec::len)).unwrap_or(0),
        "carried_drafts": crate::carried::still_apply(run),
        "safe": review.safe,
        "posted": review.posted.as_ref().map(|s| json!({"event": crate::review_decision::decision(s), "at": modified_unix(&run.join("submit.json"))})),
        "cause": review.cause,
        "title": title,
        "author": author,
        "additions": additions,
        "deletions": deletions,
        "changed_files": changed_files,
        "ended_at": modified_unix(&run.join("failure.txt")).or_else(|| modified_unix(&run.join("findings.json"))).or_else(|| modified_unix(&run.join(NOT_REVIEWED))),
        "rebased": rebased(run),
        "follow_up": follow_up_counts(run),
        "unposted": !unposted(run).is_null(),
    })
}

/// For a follow-up review, what follow_up::addressed counts of the comments and review messages of
/// every round it checks, as {addressed, total, wrong, message_open, earlier_open, resolved_unfixed}
/// (Addressed::to_json), or {} before its overview says; else null.
fn follow_up_counts(run: &Path) -> Value {
    if crate::follow_up::read(run).is_none() {
        return Value::Null;
    }
    crate::follow_up::addressed(run).map_or(json!({}), |a| a.to_json())
}

/// Why the review's verdict is what it is, as the review page's verdict banner says it: the reason in
/// the overview Wooper keeps (read_overview), else findings.json's approval reason; null without
/// findings.
fn verdict_reason(run: &Path, findings: Option<&Value>) -> Value {
    let Some(findings) = findings else {
        return Value::Null;
    };
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let kept = match diff::read_overview(run, &patch) {
        diff::Overview::Kept { overview, .. } => overview["verdict_reason"]
            .as_str()
            .filter(|r| !r.is_empty())
            .map(Value::from),
        _ => None,
    };
    kept.unwrap_or_else(|| findings["approval"]["reason"].clone())
}

/// The run summaries of the state folder (summarize), saved while their files are unchanged, while
/// SUMMARY_VERSION is, and while the findings schema they were checked against is.
fn summaries(state: &Path, schema: &Value) -> cache::Index {
    cache::Index::open(
        "runs",
        &state.join("runs"),
        |name| SUMMARY_FILES.contains(&name),
        &format!(
            "summary {SUMMARY_VERSION} schema {}",
            cache::hash(&schema.to_string())
        ),
    )
}

/// The PR's title and its author's login in the run's github.json, each None when missing.
pub fn title_and_author(run: &Path) -> (Value, Value) {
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

/// The head of each PR that Wooper's latest poll saw, in poll/github.json (requested) and the newest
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

/// The PR entries of a sync's last.json.
fn synced_entries(last: Option<&Object>) -> impl Iterator<Item = &Object> {
    last.and_then(|l| l.get("prs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

/// Adds to heads each PR's head as the last sync, or a later check of that one PR, read it: one more
/// head Wooper knows, dated by when the check read it (the entry's checked_at), else when the sync
/// ended.
fn note_synced(heads: &mut Heads, last: Option<&Object>) {
    let time = |text: Option<&str>| text.and_then(fsx::parse_time).map(|t| t.as_second() as f64);
    let ended = time(last.and_then(|l| str_of(l, "ended_at"))).unwrap_or(0.0);
    for entry in synced_entries(last) {
        if let (Some(repo), Some(pr), Some(head)) = (
            str_of(entry, "repo"),
            entry["pr"].as_i64(),
            str_of(entry, "head_sha"),
        ) {
            let when = time(str_of(entry, "checked_at")).unwrap_or(ended);
            let key = (repo.to_string(), pr);
            if heads.get(&key).is_none_or(|(w, _)| when >= *w) {
                heads.insert(key, (when, head.to_string()));
            }
        }
    }
}

/// The newest poll output, <state>/poll/<UTC start time>.json, whose names sort by time.
pub fn newest_poll(poll: &Path) -> Option<PathBuf> {
    static POLL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9].*Z\.json$").unwrap());
    fsx::entries(poll)
        .into_iter()
        .rfind(|p| POLL.is_match(&fsx::name_of(p)))
}

/// The newest head Wooper knows of repo's PR: of its polled head and the heads its records under
/// prs/ name (recorded_heads), the one Wooper learned last.
fn pr_head(polled: &Heads, recorded: &Value, repo: &str, pr: i64) -> Value {
    let mut known: Vec<(f64, String)> = polled
        .get(&(repo.to_string(), pr))
        .cloned()
        .into_iter()
        .collect();
    for entry in recorded.as_array().into_iter().flatten() {
        if let (Some(when), Some(head)) = (entry[0].as_i64(), entry[1].as_str()) {
            known.push((when as f64, head.to_string()));
        }
    }
    known
        .into_iter()
        .max_by(|a, b| a.partial_cmp(b).unwrap())
        .map(|(_, h)| json!(h))
        .unwrap_or(Value::Null)
}

/// The newest head Wooper knows of repo's PR pr, as wooper status gives it in pr_head_sha.
pub fn known_head(state: &Path, repo: &str, pr: i64) -> Option<String> {
    let mut heads = polled_heads(state, &requested_heads(state));
    note_synced(&mut heads, crate::sync::last(state).as_ref());
    pr_head(
        &heads,
        &recorded_heads(&records_folder(state, repo, pr)),
        repo,
        pr,
    )
    .as_str()
    .map(String::from)
}

/// The folder of repo's PR pr's records under prs/, which holds its intent too (crate::intent).
pub fn records_folder(state: &Path, repo: &str, pr: i64) -> PathBuf {
    state
        .join("prs")
        .join(format!("{}-{pr}", repo.replace('/', "-")))
}

/// The record files of a PR's folder under prs/, those recorded_heads reads.
fn is_record(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e == "json") && name != crate::intent::FILE
}

/// The version of what pr_files saves, which saved values keep across new builds (cache::Index);
/// bump it as SUMMARY_VERSION. tests::a_summary_is_what_summary_version_names pins one.
const PR_FILES_VERSION: u32 = 1;

/// The files of a PR's folder under prs/ that the lists read (pr_files): its records and its intent.
fn is_pr_file(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e == "json")
}

/// What the lists read of a PR's folder under prs/: {heads, its recorded_heads, and intent, the
/// intent's JSON (crate::intent) or null}.
fn pr_files(folder: &Path) -> Value {
    json!({
        "heads": recorded_heads(folder),
        "intent": fsx::read_json(&folder.join(crate::intent::FILE)),
    })
}

/// The heads a PR's records name, from their file names, each dated by the record's started_at in
/// Unix seconds, as [[seconds, head], ...]; a record without a start time names none.
fn recorded_heads(folder: &Path) -> Value {
    let mut heads = vec![];
    for path in fsx::entries(folder) {
        if !is_record(&fsx::name_of(&path)) {
            continue;
        }
        let record = read_object(&path).unwrap_or_default();
        if let Some(when) = str_of(&record, "started_at").and_then(fsx::parse_time) {
            let head = fsx::name_of(&path)
                .split('.')
                .next()
                .unwrap_or_default()
                .to_string();
            heads.push(json!([when.as_second(), head]));
        }
    }
    Value::Array(heads)
}

/// A review run's folder under runs/, with the UTC start time, the PR number its ID names, the repo
/// of its PR (see run_folders), and its summary (summarize).
struct RunFolder {
    path: PathBuf,
    started: Timestamp,
    pr: i64,
    repo: Option<String>,
    summary: Object,
}

/// A PR's branches from a sync's or a request's entry for it, which needs both branch names.
pub fn branches_of(repo: &str, pr: i64, entry: &Value) -> Option<Branches> {
    Some(Branches {
        repo: repo.to_string(),
        pr,
        state: entry["state"].as_str()?.to_lowercase(),
        fork: entry["fork"] == true,
        base_ref: entry["base_ref"].as_str()?.to_string(),
        head_ref: entry["head_ref"].as_str()?.to_string(),
    })
}

/// The run files only wooper reviews reads, for the stacks and the user's GitHub reviews
/// (list_files): reading them from every listed run took a third of a list's time.
const LIST_FILES: &[&str] = &["submit.json", crate::details::FILE, crate::stack::FILE];

/// The version of what list_files saves, which saved values keep across new builds (cache::Index);
/// bump it as SUMMARY_VERSION. tests::a_summary_is_what_summary_version_names pins one.
const LIST_FILES_VERSION: u32 = 1;

/// What wooper reviews reads of a run's LIST_FILES: {posted, the review submit.json says it posted,
/// with its response's submitted_at, state, and commit_id and its decision's changes, or null;
/// details, pr-details.json's reviewers, head_sha, and fetched_at, or null; stack, stack.json with
/// each PR's pr, state, fork, branches, title, draft, head_sha, and reviews, or null}.
fn list_files(run: &Path) -> Value {
    let posted = read_object(&run.join("submit.json"))
        .filter(|s| str_of(s, "status") == Some("posted"))
        .map(|s| {
            let r = s.get("response").unwrap_or(&Value::Null);
            json!({
                "response": {"submitted_at": r["submitted_at"], "state": r["state"], "commit_id": r["commit_id"]},
                crate::review_decision::CHANGES: s.get(crate::review_decision::CHANGES),
            })
        });
    let details = fsx::read_json(&run.join(crate::details::FILE)).map(|d| {
        json!({"reviewers": d["reviewers"], "head_sha": d["head_sha"], "fetched_at": d["fetched_at"]})
    });
    let stack = crate::stack::read(run).map(|mut stack| {
        for entry in stack["prs"].as_array_mut().into_iter().flatten() {
            if let Some(entry) = entry.as_object_mut() {
                entry.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "pr" | "state"
                            | "fork"
                            | "base_ref"
                            | "head_ref"
                            | "title"
                            | "draft"
                            | "head_sha"
                            | "reviews"
                    )
                });
            }
        }
        json!({"prs": stack["prs"], "cut": stack["cut"], "fetched_at": stack["fetched_at"]})
    });
    json!({"posted": posted, "details": details, "stack": stack})
}

/// The runs' list_files, saved while their files are unchanged and while LIST_FILES_VERSION is.
fn list_files_index(state: &Path) -> cache::Index {
    cache::Index::open(
        "lists",
        &state.join("runs"),
        |name| LIST_FILES.contains(&name),
        &format!("list files {LIST_FILES_VERSION}"),
    )
}

/// The open PRs of the stacks Wooper saved for some runs (stack.json, src/stack.rs), each once, as
/// the newest read of them has it: branches, which link them as set_stacks does the listed PRs; info,
/// each one's saved entry, for its title, draft, head, and reviews, with the read's fetched_at; and
/// cut, those of a read that stopped at 40 PRs.
/// A stack that links its PRs only by their descriptions, as ghstack's does, doesn't link here, since
/// list_stacks reads no descriptions; save its parent links in stack.json should such stacks show.
#[derive(Default)]
struct SavedStacks {
    branches: Vec<Branches>,
    info: HashMap<Ref, Value>,
    cut: HashSet<Ref>,
}

impl SavedStacks {
    /// The stacks saved in each of runs, for the repo of each, from their list_files in files.
    fn of<'a>(
        runs: impl IntoIterator<Item = &'a RunFolder>,
        files: &mut cache::Index,
    ) -> SavedStacks {
        let mut read: Vec<(String, Value)> = runs
            .into_iter()
            .filter_map(|run| {
                let repo = run.repo.clone()?;
                let name = fsx::name_of(&run.path);
                let stack = files.value(&name, || list_files(&run.path))["stack"].clone();
                stack.is_object().then_some((repo, stack))
            })
            .collect();
        // Newest read first, so a PR a later restack moved takes the branches GitHub gave last.
        read.sort_by(|a, b| b.1["fetched_at"].as_str().cmp(&a.1["fetched_at"].as_str()));
        let mut saved = SavedStacks::default();
        for (repo, stack) in &read {
            for entry in stack["prs"].as_array().into_iter().flatten() {
                let Some(pr) = entry["pr"].as_i64() else {
                    continue;
                };
                let r = Ref {
                    repo: repo.clone(),
                    pr,
                };
                if entry["state"] != "open" || saved.info.contains_key(&r) {
                    continue;
                }
                let Some(branches) = branches_of(repo, pr, entry) else {
                    continue;
                };
                if stack["cut"] == true {
                    saved.cut.insert(r.clone());
                }
                saved.branches.push(branches);
                // When the read was, which says how new its head and reviews are (github_review).
                let mut info = entry.clone();
                info["fetched_at"] = stack["fetched_at"].clone();
                saved.info.insert(r, info);
            }
        }
        saved
    }
}

/// A run folder under runs/ as its name and its saved summary tell it, before any of its files is
/// read (list_runs).
struct Listed {
    path: PathBuf,
    name: String,
    started: Timestamp,
    /// The PR number its ID names, 0 for local work.
    pr: i64,
    local: bool,
    repo: Option<String>,
    /// For local work, the branch and checkout its run.json names, which tell its reviews apart.
    branch: Value,
    checkout: Value,
    /// Whether it is its PR's newest run, or for local work its checkout's branch's.
    newest: bool,
}

impl Listed {
    /// The PR it reviews, or for local work its checkout and branch, as the lists tell reviews apart.
    fn reviewed(&self) -> (Option<String>, i64, Value, Value) {
        (
            self.repo.clone(),
            self.pr,
            self.branch.clone(),
            self.checkout.clone(),
        )
    }
}

/// Every review run folder under runs/, of PRs and of local work, newest first, from one listing of
/// runs/ and the saved summaries, reading no run's files: a run's repo, and a local review's branch and
/// checkout, come from its run.json, which the review writes as it starts and whose repo, branch, and
/// checkout no later write changes, so a saved summary that names them gives them. Only a run with no
/// saved summary, or one saved before its run.json named a repo, is summarized here. A PR's run that
/// stopped before it wrote run.json, as one interrupted while it fetched, takes the repo of the run of
/// the same PR number nearest in time that names one, so it counts as one more run of that PR rather
/// than of a PR of its own; with no such run its repo is None. Two repos with PRs of the same number,
/// each with runs, could claim such a run for the wrong one; tell them apart by the PR's lock or
/// record if that happens.
fn list_runs(state: &Path, summaries: &mut cache::Index, schema: &Value) -> Vec<Listed> {
    let base = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    summaries.keep(names.iter().cloned().collect());
    let mut runs: Vec<Listed> = names
        .into_iter()
        .rev()
        .filter_map(|name| {
            let (started, pr, local) = match parse_run_id(&name) {
                Some((started, pr)) => (started, pr, false),
                None => (parse_local_run_id(&name)?, 0, true),
            };
            let path = base.join(&name);
            let named = |item: &Value| item.get("repo").and_then(Value::as_str).is_some();
            let item = match summaries.saved(&name).map(|s| &s["item"]) {
                Some(item) if named(item) => item.clone(),
                _ => summaries.value(&name, || summarize(&path, schema))["item"].clone(),
            };
            Some(Listed {
                started,
                pr,
                local,
                repo: item["repo"].as_str().map(String::from),
                branch: item["local"]["branch"].clone(),
                checkout: item["local"]["path"].clone(),
                newest: false,
                path,
                name,
            })
        })
        .collect();
    let claimed: Vec<Option<String>> = runs
        .iter()
        .map(|run| {
            run.repo.clone().or_else(|| {
                runs.iter()
                    .filter(|r| !run.local && !r.local && r.pr == run.pr && r.repo.is_some())
                    .min_by_key(|r| (r.started.as_second() - run.started.as_second()).abs())
                    .and_then(|r| r.repo.clone())
            })
        })
        .collect();
    let mut seen = HashSet::new();
    for (run, repo) in runs.iter_mut().zip(claimed) {
        run.repo = repo;
        run.newest = seen.insert(run.reviewed());
    }
    runs
}

/// The run folders of listed that keep takes, newest first, each with its summary, which checks the
/// run's files (summarize, cache::Index); the PRs' runs first, then local work's.
fn run_folders(
    listed: &[Listed],
    summaries: &mut cache::Index,
    schema: &Value,
    keep: impl Fn(&Listed) -> bool,
) -> (Vec<RunFolder>, Vec<RunFolder>) {
    let (mut prs, mut local) = (vec![], vec![]);
    for run in listed.iter().filter(|r| keep(r)) {
        let summary = match summaries.value(&run.name, || summarize(&run.path, schema)) {
            Value::Object(summary) => summary,
            _ => Object::new(),
        };
        let folder = RunFolder {
            path: run.path.clone(),
            started: run.started,
            pr: run.pr,
            repo: run.repo.clone(),
            summary,
        };
        if run.local {
            local.push(folder);
        } else {
            prs.push(folder);
        }
    }
    (prs, local)
}

/// For run_id, a PR's run that stopped before it wrote run.json, the repo of the run of the same PR
/// number nearest in time whose run.json names one, as run_folders claims it; None without one.
fn nearest_repo(state: &Path, run_id: &str, pr: i64) -> Option<String> {
    let (started, _) = parse_run_id(run_id)?;
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter_map(|path| {
            let (at, number) = parse_run_id(&fsx::name_of(&path))?;
            let repo = read_object(&path.join("run.json"))
                .and_then(|r| str_of(&r, "repo").map(String::from))?;
            (number == pr).then(|| ((at.as_second() - started.as_second()).abs(), repo))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, repo)| repo)
}

/// The local reviews of runs, each the newest of its repo, checkout, and branch, newest first, as the
/// lists show them: a review's record without the PR's parts, with its local table, which puts it in
/// the lists' group of local work (crate::decide::section).
fn local_reviews(runs: &[RunFolder], reader: &Reader) -> Vec<Object> {
    let mut reviews = Vec::new();
    for run in runs {
        let local = run.summary["item"]
            .get("local")
            .cloned()
            .unwrap_or(json!({}));
        let mut review = reader.record(run, false);
        for key in ["pr", "url", "pr_head_sha", "retry", "next_review", "stack"] {
            review.insert(key.into(), Value::Null);
        }
        review.insert("needs_you".into(), json!(false));
        if review["title"].is_null() {
            review.insert(
                "title".into(),
                json!(format!(
                    "{} · local work",
                    local["branch"].as_str().unwrap_or("HEAD")
                )),
            );
        }
        review.insert("local".into(), local);
        reviews.push(review);
    }
    reviews
}

/// The PR a run reviews, as the lists tell PRs apart.
fn pr_of(run: &RunFolder) -> (Option<String>, i64) {
    (run.repo.clone(), run.pr)
}

/// What reading the reviews of run folders needs besides the folders and their summaries: the runs a
/// live wooper-review still runs, the locks' other holders, and the heads Wooper polled.
struct Reader<'a> {
    state: &'a Path,
    running: HashMap<String, i64>,
    polled: Heads,
    requested: Requested,
    /// The last sync's entry for each PR it read.
    synced: HashMap<(String, i64), Object>,
    /// Each PR's branches as the last sync saved them, which it keeps while the PR has a run.
    branches: HashMap<(String, i64), Branches>,
    /// The round that runs now: None while none runs, Some(None) until its select chose its work,
    /// then the work items it chose, as items/selected.jsonl lists them.
    round_work: Option<Option<Vec<Object>>>,
    /// The process of wooper-run while it runs.
    looping: Option<i64>,
    /// When wooper-run starts its next round, in Unix seconds, while it waits for it: it writes
    /// next-round before each wait and deletes it when the round is due.
    next_round: Option<i64>,
    /// The process of wooper-round while a round runs, and its round.json, None when unreadable.
    round_holder: Option<i64>,
    round: Option<Value>,
    /// The URLs of the PRs the fetch found merged or closed (closed_on_github).
    closed: HashSet<String>,
    /// Each PR's newest head (pr_head) once a run of it asked, since a PR has many runs.
    pr_heads: RefCell<HashMap<(String, i64), Value>>,
    /// What each PR's folder under prs/ gives (pr_files), saved while its files are unchanged.
    records: RefCell<cache::Index>,
    /// pr_files of each PR once a run of it asked.
    pr_folders: RefCell<HashMap<(String, i64), Value>>,
    /// The names of the files in rechecks/, so a PR the recheck list doesn't hold takes no read.
    rechecks: HashSet<String>,
    /// The reviews that start soon (Reader::queue), which read_runs sets once it has the runs.
    queue: Vec<Queued>,
}

/// A review that starts soon, as Reader::queue finds it: its work item, what its row calls it
/// (Reader::kind_word), how it starts (Reader::starts), and its PR's newest run's ID, title, and
/// author, when Wooper reviewed the PR before.
struct Queued {
    item: Object,
    /// Which round starts it: this-round, the running round's queue holds it; or next-round.
    when: &'static str,
    kind: &'static str,
    start: &'static str,
    ahead: usize,
    starts_at: Option<i64>,
    can_start: bool,
    /// Why the running round holds its queue (round.json's held).
    held: Option<String>,
    run_id: Option<String>,
    title: Value,
    author: Value,
}

impl Queued {
    fn is_of(&self, repo: &str, pr: i64) -> bool {
        self.item["repo"] == repo && self.item["pr"] == pr
    }

    /// What wooper status and wooper reviews give of it in queued: {repo, pr, kind, head_sha,
    /// title, author, url, reason, run_id, when, start, ahead, starts_at, words, can_start}. words is
    /// its row's line after the PR, "follow-up · 2 ahead" or
    /// "re-review · starts at 10:00"; can_start says wooper start <run_id> can start it now; when says
    /// which round starts it, which wooper queue move changes only to pull a later round's review into
    /// the running round (crate::queue_order::move_pr).
    fn to_json(&self) -> Value {
        let (repo, pr) = (&self.item["repo"], &self.item["pr"]);
        json!({
            "repo": repo,
            "pr": pr,
            "kind": self.kind,
            "head_sha": self.item.get("head_sha"),
            "title": self.title,
            "author": self.author,
            "url": format!("https://github.com/{}/pull/{pr}", repo.as_str().unwrap_or_default()),
            "reason": self.item.get("reason"),
            "run_id": self.run_id,
            "when": self.when,
            "start": self.start,
            "ahead": self.ahead,
            "starts_at": self.starts_at.map(local_time),
            "words": waiting_words(self.kind, false, self.start, self.ahead, self.starts_at, self.held.as_deref()),
            "can_start": self.can_start && self.run_id.is_some(),
        })
    }
}

impl<'a> Reader<'a> {
    /// wooper-review takes the PR's lock before it makes the run folder, so the locks, read here after
    /// run_folders listed the runs, name every listed run whose review still runs.
    fn new(state: &'a Path) -> Result<Reader<'a>> {
        let last = crate::sync::last(state);
        let requested = requested_heads(state);
        let mut polled = polled_heads(state, &requested);
        let mut synced = HashMap::new();
        for entry in synced_entries(last.as_ref()) {
            let (Some(repo), Some(pr)) = (str_of(entry, "repo"), entry["pr"].as_i64()) else {
                continue;
            };
            synced.insert((repo.to_string(), pr), entry.clone());
        }
        note_synced(&mut polled, last.as_ref());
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
        // The processes of run.lock, round.lock, and the PR locks go to one ps call. round.json and the
        // selection are read with the round lock's process ID, under the flock, and count once ps says
        // it runs a round.
        let (looping, round_pid, round, round_work) = {
            let _held = eevee_os::run_lock::reading(state);
            let looping = eevee_os::run_lock::pid_in(&state.join("run.lock")).map(i64::from);
            let pid = eevee_os::run_lock::pid_in(&state.join("round.lock")).map(i64::from);
            let round =
                pid.and_then(|_| fsx::read_json(&state.join("round.lock").join("round.json")));
            let work = round.as_ref().map(|record| {
                Some(record).filter(|r| !r["selected"].is_null()).map(|_| {
                    fsx::read_text(&state.join("items").join("selected.jsonl"))
                        .unwrap_or_default()
                        .lines()
                        .filter_map(|l| serde_json::from_str::<Object>(l).ok())
                        .collect::<Vec<Object>>()
                })
            });
            (looping, pid, round, work)
        };
        let held = held_locks(state);
        let live = lock::Processes::of(
            held.iter()
                .map(|(pid, _)| *pid)
                .chain(round_pid)
                .chain(looping),
        );
        let round_pid = round_pid.filter(|&p| live.runs(p, "wooper-round"));
        let round_work = round_work.filter(|_| round_pid.is_some());
        // The running round's queue in the order the user set (crate::queue_order), which the round
        // takes up within 200 ms of a move, so a status read right after the move agrees with it.
        let mut round = round;
        if let (Some(record), Some(Some(work))) = (round.as_mut(), &round_work) {
            let names: Vec<String> = record["queued"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(String::from))
                .collect();
            let asked = |name: &String| {
                work.iter()
                    .rev()
                    .find(|i| crate::round::pr_of(i) == *name)
                    .is_some_and(|i| crate::round::asked(state, i))
            };
            let order = crate::queue_order::read(state);
            let names = crate::queue_order::arrange(&order, names, |n| (n.clone(), asked(n)));
            record["queued"] = json!(names);
        }
        let looping = looping.filter(|&p| live.runs(p, "wooper-run"));
        let next_round = looping
            .and_then(|_| fsx::read_text(&state.join("next-round")))
            .and_then(|t| t.trim().parse::<i64>().ok());
        Ok(Reader {
            state,
            running: running_of(held, &live),
            polled,
            requested,
            synced,
            branches,
            round_work,
            looping,
            next_round,
            round_holder: round_pid,
            round: round_pid.and(round),
            closed: closed_on_github(state),
            pr_heads: RefCell::default(),
            records: RefCell::new(cache::Index::open(
                "prs",
                &state.join("prs"),
                is_pr_file,
                &format!("pr files {PR_FILES_VERSION}"),
            )),
            pr_folders: RefCell::default(),
            rechecks: fs::read_dir(state.join("rechecks"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            queue: vec![],
        })
    }

    /// What repo's PR pr's folder under prs/ gives (pr_files), read once a PR.
    fn pr_folder(&self, repo: &str, pr: i64) -> Value {
        self.pr_folders
            .borrow_mut()
            .entry((repo.to_string(), pr))
            .or_insert_with(|| {
                let folder = records_folder(self.state, repo, pr);
                let name = fsx::name_of(&folder);
                self.records.borrow_mut().value(&name, || pr_files(&folder))
            })
            .clone()
    }

    /// The newest head Wooper knows of repo's PR pr (see pr_head), read once a PR.
    fn pr_head(&self, repo: &str, pr: i64) -> Value {
        self.pr_heads
            .borrow_mut()
            .entry((repo.to_string(), pr))
            .or_insert_with(|| pr_head(&self.polled, &self.pr_folder(repo, pr)["heads"], repo, pr))
            .clone()
    }

    /// The hold of repo's PR pr at head (crate::decide::hold_at), from its saved intent.
    fn hold_at(&self, repo: &str, pr: i64, head: &str) -> crate::decide::Hold {
        let intent = crate::intent::Intent::of_json(&self.pr_folder(repo, pr)["intent"]);
        crate::decide::hold(intent.as_ref(), head)
    }

    /// The recheck list's item for item's PR (crate::work::recheck_path), None when it holds none.
    fn recheck(&self, item: &Object) -> Option<Object> {
        let path = crate::work::recheck_path(self.state, item);
        if !self.rechecks.contains(&fsx::name_of(&path)) {
            return None;
        }
        read_object(&path)
    }

    /// Sets each listed PR's "stack" to its place in its stack, as request::list_stacks finds it among
    /// the PRs listed with it and the PRs of the stacks Wooper saved (saved), or null outside one. A
    /// listed PR's branches are those the last sync saved, else those wooper request read: the stack
    /// in run.json of the PR's run beside it, or in the recheck list's item a request queued. A saved
    /// PR's are the last sync's too when it has a run, else its stack.json's. So a stack that
    /// stack.json knows whole keeps its positions and size from GitHub, though the list leaves some of
    /// its PRs out, and without stack.json a PR the list leaves out splits its stack, as before.
    ///
    /// Returns each listed stack's PRs, bottom first, by id: {prs: [{repo, pr, title, draft}], cut},
    /// title and draft from stack.json (null for a PR none saved), cut when a read that saved one of
    /// them stopped at 40 PRs.
    fn set_stacks(
        &self,
        listed: &mut [(&mut Object, Option<&Object>)],
        saved: &SavedStacks,
    ) -> Object {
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
                run.cloned(),
                self.recheck(&at)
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
        for b in &saved.branches {
            known
                .entry((b.repo.clone(), b.pr))
                .or_insert_with_key(|k| self.branches.get(k).unwrap_or(b).clone());
        }
        let mut prs: Vec<Branches> = known.into_values().collect();
        prs.sort_by(|a, b| (&a.repo, a.pr).cmp(&(&b.repo, b.pr)));
        let places = list_stacks(&prs);
        let mut shown = HashSet::new();
        for (review, _) in listed.iter_mut() {
            let place = key(review)
                .and_then(|(repo, pr)| places.get(&Ref { repo, pr }).cloned())
                .unwrap_or(Value::Null);
            if let Some(id) = place["id"].as_str() {
                shown.insert(id.to_string());
            }
            review.insert("stack".into(), place);
        }
        let mut members: HashMap<&str, Vec<(i64, &Ref)>> = HashMap::new();
        for (r, place) in &places {
            if let (Some(id), Some(at)) = (place["id"].as_str(), place["position"].as_i64())
                && shown.contains(id)
            {
                members.entry(id).or_default().push((at, r));
            }
        }
        let mut stacks = Object::new();
        for (id, mut refs) in members {
            refs.sort_by_key(|(at, _)| *at);
            let entries: Vec<Value> = refs
                .iter()
                .map(|(_, r)| {
                    let info = saved.info.get(*r);
                    json!({"repo": r.repo, "pr": r.pr,
                           "title": info.map_or(Value::Null, |i| i["title"].clone()),
                           "draft": info.map_or(Value::Null, |i| i["draft"].clone())})
                })
                .collect();
            let cut = refs.iter().any(|(_, r)| saved.cut.contains(*r));
            stacks.insert(id.to_string(), json!({"prs": entries, "cut": cut}));
        }
        stacks
    }

    /// When wooper-rerun queued another review of the run's PR, in Unix seconds, while that review
    /// has not started: the recheck list holds the PR, the record at the listed head still says
    /// retry, which wooper-rerun alone writes and a review's start replaces, and the list's file was
    /// written after the run started and after a round last left it waiting. A recheck-list item that
    /// wooper-review, wooper-submit, or a round wrote on its own leaves no retry record, so it is no
    /// rerun.
    fn rerun_queued(&self, run: &RunFolder, repo: &str, outcome: &str) -> Option<f64> {
        if outcome == "running" {
            return None;
        }
        let mut key = Object::new();
        key.insert("repo".into(), json!(repo));
        key.insert("pr".into(), json!(run.pr));
        let path = crate::work::recheck_path(self.state, &key);
        let listed = self.recheck(&key)?;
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
            Some(Some(chosen)) => chosen.iter().any(|i| i["repo"] == repo && i["pr"] == pr),
            None => false,
        }
    }

    /// How the review the user queued for repo's PR pr starts (crate::round::start_now): waits, with
    /// ahead, how many PRs come before it in the queue of the round that runs; paused while Wooper is
    /// paused; stopped while wooper run is not running; else starting, since wooper run, or the round
    /// it runs, starts it within moments.
    fn user_start(&self, repo: &str, pr: i64) -> (&'static str, usize) {
        match self.round_place(repo, pr) {
            Some(ahead) => ("waits", ahead),
            None if self.state.join("paused").exists() => ("paused", 0),
            None if self.looping.is_none() => ("stopped", 0),
            None => ("starting", 0),
        }
    }

    /// Why the running round holds its queue at fewer reviews than its limit (round::parallel_for), as
    /// round.json's held says, such as "the Mac is busy (load 29.5)".
    fn held(&self) -> Option<&str> {
        self.round.as_ref()?["held"].as_str()
    }

    /// Where the running round's queue holds repo's PR pr: how many PRs wait ahead of it, as
    /// round.json lists them.
    fn round_place(&self, repo: &str, pr: i64) -> Option<usize> {
        let name = format!("{repo}#{pr}");
        self.round
            .as_ref()
            .and_then(|r| r["queued"].as_array())
            .and_then(|prs| prs.iter().position(|p| *p == name))
    }

    /// How a review that waits to start, of work item item, starts: settles, until starts_at, while it
    /// waits for its PR to settle (crate::settle::until), which Start now skips; as user_start says
    /// once the user
    /// asked it to start now (crate::select::start_waits), the running round's queue holds it, or the
    /// running round has yet to select its work, which takes the recheck list's items; else paused,
    /// stopped while wooper run isn't running, or scheduled, at the next round's time when known.
    /// Returns that, how many wait ahead of it, the time, and whether wooper start can start it now:
    /// not once asked, nor while the round that runs starts it anyway.
    fn starts(&self, item: &Object) -> (&'static str, usize, Option<i64>, bool) {
        let (repo, pr) = (
            str_of(item, "repo").unwrap_or(""),
            item["pr"].as_i64().unwrap_or(0),
        );
        let asked = crate::select::start_waits(self.state, item);
        let round_takes =
            self.round_place(repo, pr).is_some() || matches!(self.round_work, Some(None));
        // Start now starts it without waiting for its PR to settle.
        if let Some(at) = crate::settle::until(self.state, item, jiff::Timestamp::now().as_second())
        {
            return ("settles", 0, Some(at), true);
        }
        let (start, ahead) = if asked || round_takes {
            self.user_start(repo, pr)
        } else if self.state.join("paused").exists() {
            ("paused", 0)
        } else if self.looping.is_none() {
            ("stopped", 0)
        } else {
            ("scheduled", 0)
        };
        let starts_at = self.next_round.filter(|_| start == "scheduled");
        (start, ahead, starts_at, !asked && !round_takes)
    }

    /// What a queued review's row calls it: a rerun, full review, or requested review while its record
    /// says retry, as wooper rerun, Review anyway, and wooper request write it; else a follow-up; a
    /// retry of the PR's newest run, at its head and kind, as after a review failed or waited; a
    /// re-review of a PR Wooper reviewed before; or a first review.
    fn kind_word(&self, item: &Object, newest: Option<&RunFolder>) -> &'static str {
        let record = read_object(&crate::work::record_path(self.state, item));
        if record.as_ref().and_then(|r| str_of(r, "status")) == Some("retry") {
            return if str_of(item, "source") == Some("request") {
                "requested review"
            } else if item.get("force_full") == Some(&json!(true)) {
                "full review"
            } else {
                "rerun"
            };
        }
        if str_of(item, "kind") == Some(crate::follow_up::KIND) {
            return "follow-up";
        }
        match newest.and_then(|run| run.summary["item"].as_object()) {
            Some(ran)
                if ran.get("head_sha") == item.get("head_sha")
                    && ran.get("kind") == item.get("kind") =>
            {
                "retry"
            }
            Some(_) => "re-review",
            None => "first review",
        }
    }

    /// The reviews that start soon, in the order they start, each PR once and none whose review runs
    /// now: first those the running round's queue holds, as round.json lists them, with their items
    /// from items/selected.jsonl; then the recheck list's items a round would select now
    /// (crate::select::preview_listed), in its order, such as the follow-ups and re-reviews a sync
    /// queued, failed reviews' retries, and the reruns the user asked for. Each part follows the order
    /// the user set (crate::queue_order).
    /// runs are the run folders, newest first. A poll's GitHub requests and Slack asks show once a
    /// round selects them.
    fn queue(&self, runs: &[RunFolder], repos: &crate::config::Reviewed) -> Vec<Queued> {
        let mut newest: HashMap<(String, i64), &RunFolder> = HashMap::new();
        for run in runs {
            if let Some(repo) = &run.repo {
                newest.entry((repo.clone(), run.pr)).or_insert(run);
            }
        }
        let reviewing: HashSet<String> = self
            .round
            .as_ref()
            .and_then(|r| r["reviewing"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(String::from))
            .collect();
        let mut from_round = vec![];
        if let (Some(Some(chosen)), Some(queued)) = (
            &self.round_work,
            self.round.as_ref().and_then(|r| r["queued"].as_array()),
        ) {
            for name in queued.iter().filter_map(Value::as_str) {
                let found = chosen
                    .iter()
                    .rev()
                    .find(|i| format!("{}#{}", str_of(i, "repo").unwrap_or(""), i["pr"]) == name)
                    // One the user took off the queue or held back, which the round has yet to drop,
                    // waits no more.
                    .filter(|i| crate::round::dropped(self.state, i).is_none());
                from_round.extend(found.map(|i| (i.clone(), "this-round")));
            }
        }
        let listed: Vec<(Object, &'static str)> = crate::select::preview_listed(self.state, repos)
            .map(|selection| {
                selection
                    .work
                    .into_iter()
                    .map(|i| (i, "next-round"))
                    .collect()
            })
            .unwrap_or_default();
        let mut out: Vec<Queued> = vec![];
        for (item, when) in from_round.into_iter().chain(listed) {
            let (Some(repo), Some(pr)) = (str_of(&item, "repo"), item["pr"].as_i64()) else {
                continue;
            };
            let run = newest.get(&(repo.to_string(), pr)).copied();
            let runs_now = reviewing.contains(&format!("{repo}#{pr}"))
                || run.is_some_and(|r| self.running.contains_key(&fsx::name_of(&r.path)));
            if runs_now || out.iter().any(|q| q.is_of(repo, pr)) {
                continue;
            }
            let (start, ahead, starts_at, can_start) = self.starts(&item);
            // A request for a PR Wooper never reviewed names it in the stack it read.
            let me = item
                .get("stack")
                .and_then(|s| s["prs"].as_array())
                .into_iter()
                .flatten()
                .find(|p| p["repo"] == repo && p["pr"] == pr);
            let field = |key: &str| match run {
                Some(r) => r.summary.get(key).cloned().unwrap_or(Value::Null),
                None => me.map(|p| p[key].clone()).unwrap_or(Value::Null),
            };
            out.push(Queued {
                when,
                kind: self.kind_word(&item, run),
                start,
                ahead,
                starts_at,
                can_start,
                held: self.held().map(String::from),
                run_id: run.map(|r| fsx::name_of(&r.path)),
                title: field("title"),
                author: field("author"),
                item,
            });
        }
        out
    }

    /// The review the recheck list holds for the PR of run, its newest, at a newer head or of another
    /// kind, such as a re-review or follow-up a sync queued, while no review of it started: the queue's
    /// entry for the PR (Reader::queue), so the row and the queue agree, when the list's file was
    /// written after run started and its record does not say retry, which a rerun's own line shows
    /// (rerun_queued). The value is {kind, re-review or follow-up, head_sha, start, ahead, starts_at,
    /// words, can_start}, from the entry (Reader::starts); words say so in the row's line, "re-review
    /// queued · starts at 10:00"; can_start says wooper start can start it now.
    fn next_review(
        &self,
        run: &RunFolder,
        repo: &str,
        item: Option<&Object>,
        outcome: &str,
    ) -> Option<Value> {
        if outcome == "running" {
            return None;
        }
        let queued = self.queue.iter().find(|q| q.is_of(repo, run.pr))?;
        let (listed, item) = (&queued.item, item?);
        if listed.get("head_sha") == item.get("head_sha") && listed.get("kind") == item.get("kind")
        {
            return None;
        }
        if written_at(&crate::work::recheck_path(self.state, listed))?
            <= run.started.as_second() as f64
        {
            return None;
        }
        let record = read_object(&crate::work::record_path(self.state, listed));
        if record.as_ref().and_then(|r| str_of(r, "status")) == Some("retry") {
            return None;
        }
        let (noun, _) = crate::round::noun(listed);
        let words = waiting_words(
            noun,
            true,
            queued.start,
            queued.ahead,
            queued.starts_at,
            self.held(),
        );
        Some(json!({
            "kind": noun,
            "head_sha": listed.get("head_sha"),
            "start": queued.start,
            "ahead": queued.ahead,
            "starts_at": queued.starts_at.map(local_time),
            "words": words,
            "can_start": queued.can_start,
        }))
    }

    /// The reviews wooper request queued whose PR's lists show no review to carry them: a PR Wooper
    /// never reviewed, or whose newest review the user removed, and which the user did not take off
    /// the list or mark done or removed at the request's head. Each is the recheck list's item while
    /// its record still says retry, which a review's start replaces, as {repo, pr, title, author,
    /// additions, deletions, changed_files, url, head_sha, queued_at, runs_now, start, ahead, words,
    /// stack, stack_words, group, actions}, the PR's size as GitHub gave it when wooper request read
    /// it, None for a request queued before; start and ahead say how it starts (user_start), and words
    /// say so as its row does, "Review starting…". group is reviewing, or parked while the user parked
    /// the PR, which no other row then shows: a parked one offers retry, and park --undo unparks it; one
    /// in Reviewing offers park and unqueue.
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
            let head = str_of(&item, "head_sha").unwrap_or_default();
            let parked = match crate::decide::hold_at(self.state, repo, pr, head) {
                crate::decide::Hold::None => false,
                crate::decide::Hold::Parked => true,
                _ => continue,
            };
            if crate::work::newest_run(self.state, repo, pr).is_some_and(|(run, _)| {
                crate::decide::hold_of_run(self.state, &run) != crate::decide::Hold::Removed
            }) {
                continue;
            }
            let (start, ahead) = self.user_start(repo, pr);
            let (group, actions, words) = if parked {
                ("parked", json!(["rerun"]), "parked".to_string())
            } else {
                let words = start_words("Review", start, ahead, self.held());
                ("reviewing", json!(["park", "unqueue"]), words)
            };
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
                "start": start,
                "ahead": ahead,
                "words": words,
                "stack_words": crate::request::stack_words(&item),
                "group": group,
                "actions": actions,
            }));
        }
        out.sort_by(|a, b| {
            (a["repo"].as_str(), a["pr"].as_i64()).cmp(&(b["repo"].as_str(), b["pr"].as_i64()))
        });
        out
    }

    /// Whether a later round reviews the PR of a run that failed on its own, without a rerun, and
    /// at which head, as select decides: the next poll lists the PR again while a GitHub review
    /// request names the user (poll/github.json), and a review that fails puts its work item on the
    /// recheck list unless the list holds the PR, where it stays until a review at its head is done
    /// or fails MAX_FAILURES times, whatever brought the PR in, a Slack ask too. Either gets
    /// through while the record at its head has failed fewer than MAX_FAILURES times. held says
    /// select drops the PR's items anyway: the user parked the PR, or marked the review done or removed
    /// it, or GitHub merged or closed the PR, by the last sync or the fetch's look at the recheck list.
    /// The value is retry: next_round, head_sha, the head the next review takes, or the run's own when
    /// none comes, failures, how many reviews failed at that head, and max_failures. A record that
    /// still says running belongs to a review that ended without writing how, which select counts as
    /// one more failure.
    fn retry(&self, item: &Object, held: bool) -> Option<Value> {
        // A local review has no PR, and no round retries it.
        let key = (
            str_of(item, "repo")?.to_string(),
            item.get("pr").and_then(Value::as_i64)?,
        );
        let queued_head = self.requested.heads.get(&key).cloned().or_else(|| {
            self.recheck(item)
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

    /// The review in run as wooper-status lists it; superseded says a newer run of its PR started,
    /// after which it no longer needs the user.
    fn record(&self, run: &RunFolder, superseded: bool) -> Object {
        let summary = &run.summary;
        // A review that runs now has, as read_review reads it, no findings, cause, or end yet.
        let running = self.running.contains_key(&fsx::name_of(&run.path));
        let ended_review = |key: &str| {
            if running {
                Value::Null
            } else {
                summary.get(key).cloned().unwrap_or(Value::Null)
            }
        };
        let outcome = if running {
            "running"
        } else {
            summary["outcome"].as_str().unwrap_or("failed")
        };
        let item = summary.get("item").and_then(Value::as_object);
        let posted = summary.get("posted").filter(|p| !p.is_null());
        let head = item
            .and_then(|i| i.get("head_sha"))
            .filter(|h| h.is_string())
            .cloned()
            .unwrap_or(Value::Null);
        // Local work has no PR, so no intent: its removal is a mark in its run folder.
        let local = item.is_some_and(|i| i.get("local").is_some_and(|l| !l.is_null()));
        // A run that stopped before it wrote run.json names no head, so its hold is the one at the
        // PR's newest known head, where wooper remove and done mark it (crate::work::ended_head),
        // or at "" when Wooper knows none.
        let hold = match &run.repo {
            Some(repo) if !local => {
                let at = match head.as_str() {
                    Some(head) => head.to_string(),
                    None => self
                        .pr_head(repo, run.pr)
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                };
                self.hold_at(repo, run.pr, &at)
            }
            _ => crate::decide::Hold::None,
        };
        let removed =
            hold == crate::decide::Hold::Removed || local && run.path.join(LOCAL_REMOVED).exists();
        let not_reviewed = ended_review("not_reviewed_reason");
        let repo = run.repo.clone();
        let pr = run.pr;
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
            .and_then(|r| self.rerun_queued(run, r, outcome));
        let runs_now = rerun_at.is_some() && repo.as_ref().is_some_and(|r| self.runs_now(r, pr));
        let start = repo
            .as_ref()
            .filter(|_| rerun_at.is_some())
            .map(|r| self.user_start(r, pr));
        // The recheck list's item of a queued rerun: whether wooper request queued it, and where the PR
        // sits in its stack, and whether Review anyway asked for a full review.
        let request = repo.as_ref().filter(|_| rerun_at.is_some()).and_then(|r| {
            let mut key = Object::new();
            key.insert("repo".into(), json!(r));
            key.insert("pr".into(), json!(pr));
            self.recheck(&key)
        });
        let pr_state = synced
            .and_then(|e| e.get("state"))
            .cloned()
            .unwrap_or(Value::Null);
        let closed = matches!(pr_state.as_str(), Some("merged" | "closed"));
        let held = hold != crate::decide::Hold::None
            || removed
            || closed
            || repo.as_ref().is_some_and(|r| {
                self.closed
                    .contains(&format!("https://github.com/{r}/pull/{pr}"))
            });
        // Why the review agent declined to review the PR, which then waits on no one: the user reads
        // it in Not reviewed and may ask for the review anyway.
        let needs_you = !superseded
            && rerun_at.is_none()
            && !matches!(outcome, "running" | "waiting" | "not_reviewed")
            && posted.is_none()
            && hold == crate::decide::Hold::None
            && !removed
            && !closed
            && not_reviewed.is_null();
        let local = |at: &Value| at.as_i64().map(local_time);
        // What a running review's watchdog says: its step, the command it waits on, its last
        // activity, and whether it stalled (src/watch.rs).
        let mut progress = if running {
            crate::watch::read(&run.path.join(PROGRESS))
        } else {
            Value::Null
        };
        // And the approvals its agent waits on (src/answer.rs).
        if running && progress.is_object() {
            let state = run
                .path
                .parent()
                .and_then(Path::parent)
                .unwrap_or(&run.path);
            progress["approvals"] = json!(crate::answer::waiting(state, &fsx::name_of(&run.path)));
        }
        let mut record = json!({
            "run_id": fsx::name_of(&run.path),
            "repo": repo,
            "pr": pr,
            "title": summary["title"],
            "author": summary["author"],
            "additions": summary["additions"],
            "deletions": summary["deletions"],
            "changed_files": summary["changed_files"],
            "url": repo.as_ref().map(|r| format!("https://github.com/{r}/pull/{pr}")),
            "started_at": local_time(run.started.as_second()),
            "ended_at": local(&ended_review("ended_at")),
            "outcome": outcome,
            "verdict": ended_review("verdict"),
            "verdict_reason": ended_review("verdict_reason"),
            "skipped": !not_reviewed.is_null(),
            "not_reviewed_reason": not_reviewed,
            "findings": ended_review("findings").as_u64().unwrap_or(0),
            // The drafts carried from earlier reviews that still apply, beside the new findings.
            "carried_drafts": ended_review("carried_drafts").as_u64().unwrap_or(0),
            "safe_to_approve": !running && summary["safe"] == true,
            "submitted": posted.map(|p| json!({"event": p["event"], "at": local(&p["at"])})),
            "needs_you": needs_you,
            "cause": ended_review("cause"),
            "head_sha": head,
            "pr_head_sha": repo.as_ref().map(|r| self.pr_head(r, pr)).unwrap_or(Value::Null),
            "hold": hold.to_json(),
            "removed_by_user": removed,
            "pr_state": pr_state,
            "new_commits": new_commits,
            "rebased": summary["rebased"],
            // A follow-up's counts of the comments it checks, {} until its overview says; else null.
            "follow_up": if item.and_then(|i| str_of(i, "kind")) == Some(crate::follow_up::KIND) {
                summary.get("follow_up").filter(|f| f.is_object()).cloned().unwrap_or(json!({}))
            } else {
                Value::Null
            },
            "rerun_queued_at": rerun_at.map(|at| local_time(at as i64)),
            "rerun_runs_now": runs_now,
            "rerun_requested": request.as_ref().is_some_and(|l| str_of(l, "source") == Some("request")),
            "rerun_forced": request.as_ref().is_some_and(|l| l.get("force_full") == Some(&json!(true))),
            "rerun_start": start.map(|(s, _)| s),
            "rerun_ahead": start.map(|(_, a)| a),
            "rerun_words": start.map(|(s, ahead)| {
                let word = if request.as_ref().is_some_and(|l| str_of(l, "source") == Some("request")) {
                    "Review"
                } else if request.as_ref().is_some_and(|l| l.get("force_full") == Some(&json!(true))) {
                    "Full review"
                } else {
                    "Rerun"
                };
                start_words(word, s, ahead, self.held())
            }),
            "stack_words": request
                .as_ref()
                .filter(|l| str_of(l, "source") == Some("request"))
                .and_then(crate::request::stack_words),
            "retry": item.filter(|_| outcome == "failed").and_then(|i| self.retry(i, held)),
            "next_review": repo
                .as_ref()
                .filter(|_| !superseded && rerun_at.is_none())
                .and_then(|r| self.next_review(run, r, item, outcome)),
        });
        // Past serde_json's json! limit of keys in one object; null but for a running review.
        record["progress"] = progress;
        // What a review of a PR GitHub merged or closed before the review started says.
        record["nothing_to_review"] = ended_review("nothing_to_review");
        record["provider"] = item
            .and_then(|i| i.get("place"))
            .and_then(|p| p["provider"].as_str())
            .map_or(Value::Null, Value::from);
        // Whether a submit pushed the review's fixes and then failed to post it (unposted), which
        // waits on the user to post it with wooper submit --post-only, or to record with
        // --posted-by-hand that they posted it.
        record["unposted"] = json!(ended_review("unposted") == true);
        record.as_object().cloned().unwrap()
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

/// The review runs a command reads, newest first, with the reader of their reviews.
struct Runs<'a> {
    /// The PRs' runs that the command keeps, each PR's newest among them, with their summaries.
    prs: Vec<RunFolder>,
    /// Local work's runs that the command keeps, with their summaries.
    local: Vec<RunFolder>,
    /// Every run under runs/, as list_runs lists them without reading their files.
    listed: Vec<Listed>,
    reader: Reader<'a>,
}

/// The review runs keep takes, and every PR's newest run, which the queue reads (Reader::queue),
/// each with its summary, and the reader of their reviews, made after list_runs listed them (see
/// Reader::new). The other runs' files go unread, which keeps a list of a few days from reading
/// 2,000 run folders. repos is the config's [repos], which decides what the queue holds.
fn read_runs<'a>(
    state: &'a Path,
    repos: &crate::config::Reviewed,
    keep: impl Fn(&Listed) -> bool,
) -> Result<Runs<'a>> {
    let schema = findings_schema()?;
    let mut summaries = summaries(state, &schema);
    let listed = list_runs(state, &mut summaries, &schema);
    let (prs, local) = run_folders(&listed, &mut summaries, &schema, |run| {
        (run.newest && !run.local) || keep(run)
    });
    drop(summaries);
    let mut reader = Reader::new(state)?;
    reader.queue = reader.queue(&prs, repos);
    Ok(Runs {
        prs,
        local,
        listed,
        reader,
    })
}

/// When the last REVIEW_DAYS started, which wooper status's reviews go back to.
fn review_days_ago() -> Timestamp {
    fsx::now().timestamp() - jiff::SignedDuration::from_hours(24 * REVIEW_DAYS)
}

/// The runs wooper status reads: those that started in the last REVIEW_DAYS, local work's newest of
/// each checkout's branch alone.
fn recent(since: Timestamp) -> impl Fn(&Listed) -> bool {
    move |run| run.started >= since && (run.newest || !run.local)
}

/// The reviews of the runs that started in the last REVIEW_DAYS, as wooper status reads them
/// (status_reviews), for wooper processes, which finds the stuck ones in them.
pub(crate) fn recent_reviews(state: &Path, repos: &crate::config::Reviewed) -> Result<Vec<Object>> {
    let since = review_days_ago();
    let runs = read_runs(state, repos, recent(since))?;
    Ok(status_reviews(&runs, since))
}

/// The reviews that wait to start, in the order they start: wooper status's queued, which wooper
/// queue move rearranges.
pub fn queued(
    state: &Path,
    repos: &crate::config::Reviewed,
) -> Result<Vec<crate::queue_order::Waiting>> {
    let runs = read_runs(state, repos, |_| false)?;
    Ok(runs
        .reader
        .queue
        .into_iter()
        .map(|q| crate::queue_order::Waiting {
            pr: crate::round::pr_of(&q.item),
            when: q.when,
            item: q.item,
        })
        .collect())
}

/// The reviews wooper status works out its blocked cause, stuck count, and format 2 items from, of
/// the runs that started at or after since, newest first, then local work's: each PR's newest run,
/// and of its older runs those wooper processes may call stuck, one that still runs or whose fixes
/// pushed while its post failed (processes::stuck), and those read_blocked reads, the newest runs
/// that ended, while they stopped at the cause the newest stopped at, and the one after them. A
/// record takes time for each run, and these are all that the status says anything of; an older
/// run's superseded record no longer needs the user.
fn status_reviews(runs: &Runs, since: Timestamp) -> Vec<Object> {
    let reader = &runs.reader;
    let running = |run: &RunFolder| reader.running.contains_key(&fsx::name_of(&run.path));
    // The cause read_blocked follows through the newest runs that ended, while one, and whether its
    // run of them ended.
    let mut chain: Option<Value> = None;
    let mut chain_open = true;
    let mut newer = HashSet::new();
    let mut reviews = vec![];
    for run in runs.prs.iter().filter(|run| run.started >= since) {
        let newest = newer.insert(pr_of(run));
        let mut follows = false;
        if chain_open && !running(run) {
            let cause = &run.summary["cause"];
            match &chain {
                None => {
                    chain = Some(cause["id"].clone());
                    follows = true;
                    chain_open = !cause.is_null();
                }
                Some(id) => {
                    follows = true;
                    chain_open = cause["id"] == *id;
                }
            }
        }
        if newest || follows || running(run) || run.summary["unposted"] == true {
            let mut review = reader.record(run, !newest);
            review.insert("stack".into(), Value::Null);
            reviews.push(review);
        }
    }
    reviews.extend(local_reviews(&runs.local, reader));
    reviews
}

/// The reviews of the runs that started at or after since, newest first, with each PR's newest run's
/// place in a stack among the other PRs' newest runs, those the user removed apart from the rest; an
/// older run's stack is null: what wooper status --reviews prints in reviews.
fn reviews_since(runs: &[RunFolder], reader: &Reader, since: Timestamp) -> Vec<Object> {
    let runs: Vec<&RunFolder> = runs.iter().filter(|run| run.started >= since).collect();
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
    let mut files = list_files_index(reader.state);
    let saved = SavedStacks::of(
        runs.iter()
            .zip(&reviews)
            .filter(|(_, (_, newest))| *newest)
            .map(|(run, _)| *run),
        &mut files,
    );
    for removed in [false, true] {
        let mut listed: Vec<(&mut Object, Option<&Object>)> = reviews
            .iter_mut()
            .zip(&runs)
            .filter(|((r, newest), _)| *newest && (r["removed_by_user"] == true) == removed)
            .map(|((r, _), run)| (r, run.summary["item"].as_object()))
            .collect();
        reader.set_stacks(&mut listed, &saved);
    }
    reviews.into_iter().map(|(r, _)| r).collect()
}

/// wooper show <run-id> --versions: every review of the run's PR, or for local work of its
/// checkout's branch, newest first, each as wooper status --reviews gives it, with its stack null:
/// the review page numbers a PR's reviews by them and reads the open review's hold, PR head, and
/// queued review from them, which change outside its run folder. A run of no PR or checkout Wooper
/// can tell is its own only version.
pub fn show_versions(state: &Path, repos: &crate::config::Reviewed, run_id: &str) -> Result<Value> {
    let run = run_dir(state, run_id, "wooper-show")?;
    let ran = read_object(&run.join("run.json")).unwrap_or_default();
    let (pr, local) = match parse_run_id(run_id) {
        Some((_, pr)) => (pr, false),
        None => (0, true),
    };
    let repo = str_of(&ran, "repo")
        .map(String::from)
        .or_else(|| (!local).then(|| nearest_repo(state, run_id, pr)).flatten());
    let local_of = |key: &str| ran.get("local").map_or(Value::Null, |l| l[key].clone());
    let key = (repo, pr, local_of("branch"), local_of("path"));
    let runs = read_runs(state, repos, |r| {
        r.name == run_id || (r.local == local && r.reviewed() == key)
    })?;
    let versions: Vec<Object> = if local {
        local_reviews(&runs.local, &runs.reader)
    } else {
        let mut newer = false;
        runs.prs
            .iter()
            .filter(|r| fsx::name_of(&r.path) == run_id || (r.repo == key.0 && r.pr == pr))
            .map(|r| {
                let mut review = runs.reader.record(r, newer);
                newer = true;
                review.insert("stack".into(), Value::Null);
                review
            })
            .collect()
    };
    Ok(json!({ "versions": versions }))
}

/// The groups of status format 2 whose reviews wait on the user: those prompting-time-plugin.json
/// marks needs_you, which tests/blackbox/commands.rs pins.
const NEEDS_YOU: [&str; 3] = ["ready", "look", "failed"];

/// The time wooper-reviews' --since names: an ISO 8601 time with its offset or Z, or a date alone,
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
            "wooper-reviews: --since takes a time with its offset, such as 2031-07-30T00:00:00-07:00, or a date, such as 2031-07-30, not {text}"
        ),
    }
}

/// Which of the page's lists wooper reviews prints (list_reviews).
pub enum Wanted<'a> {
    /// The Reviews tab's: every review it shows.
    Reviews,
    /// A page of the Past reviews tab's, the reviews the user removed, newest first: those that
    /// match query, at most limit, after cursor, the run_id the page before ended with.
    Past {
        query: &'a str,
        limit: usize,
        cursor: Option<&'a str>,
    },
}

/// How many rows a page of Past reviews holds when the page names none; --limit takes up to 500.
pub const PAST_LIMIT: usize = 50;

/// The list of the page's that holds a review for the span, which wooper reviews decides so the page
/// needs no review it doesn't show: Reviews, for a PR's newest review that started since the span's
/// start, or before it and still waits on the user; Past, for one the user removed that started
/// since; none for any other, as one before since that waits on no one.
#[derive(Clone, Copy, PartialEq)]
enum List {
    Reviews,
    Past,
}

impl List {
    fn of(removed: bool, in_window: bool, waits: bool) -> Option<List> {
        match (removed, in_window) {
            (true, true) => Some(List::Past),
            (true, false) => None,
            (false, _) => (in_window || waits).then_some(List::Reviews),
        }
    }

    fn name(list: Option<List>) -> Value {
        match list {
            Some(List::Reviews) => json!("reviews"),
            Some(List::Past) => json!("past"),
            None => Value::Null,
        }
    }
}

/// A PR's newest run, with its review as wooper reviews prints it and the list that holds it.
struct Newest<'a> {
    review: Object,
    run: &'a RunFolder,
    list: Option<List>,
}

/// Whether every word of query, ignoring case, is in what a user would search a review by: its
/// title, repo, PR number (#123 or 123, and widgets#123), author (@name), and branch, its PR's head
/// branch as the last sync read it, or local work's branch and folder.
fn matches_query(review: &Object, branch: Option<&str>, query: &str) -> bool {
    let repo = str_of(review, "repo").unwrap_or("");
    let pr = review.get("pr").and_then(Value::as_i64);
    let local = review.get("local").filter(|l| l.is_object());
    let haystack = [
        str_of(review, "title").map(String::from),
        Some(repo.to_string()),
        pr.map(|pr| format!("{}#{pr}", repo.rsplit('/').next().unwrap_or(""))),
        str_of(review, "author").map(|a| format!("@{a}")),
        branch.map(String::from),
        local.and_then(|l| l["branch"].as_str()).map(String::from),
        local.and_then(|l| l["path"].as_str()).map(String::from),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// What wooper-reviews prints for Wooper's page, the reviews one of its lists shows (List): one
/// review per PR, its newest run, or per local checkout and branch, newest first. A PR's older runs
/// are left out: they are earlier attempts, which the review's page reaches from wooper show
/// --versions, and a run that failed before a newer one succeeded no longer needs the user. Each has
/// the fields wooper status --reviews gives its reviews and item, its status format 2 item, or null
/// once the user removed it.
///
/// For Reviews, every review the Reviews tab holds (since is the span's start, or none for all time),
/// with removed, how many reviews of the span the user removed, which Past reviews holds; beside them
/// the queued requests and the reviews that start soon (queued, as wooper-status gives them). About
/// 1 KB a review, so Prompting Time's 8 MiB output limit holds about 8,000; page them if a span nears
/// that, as Past does.
///
/// For Past, one page of the reviews of the span the user removed that match query, newest first,
/// with next_cursor, the run_id to pass for the next page, null after the last, and total, how many
/// match.
///
/// Either gives the list's stacks, each PR with the user's own GitHub review of it (github,
/// github_review), and stack_reviews, the newest review of each PR of those stacks that the rows
/// leave out, each with the list that holds it ("reviews", "past", or null for neither, as one before
/// since that waits on no one), which the stack panel opens and counts. login is [user] github_login.
pub fn list_reviews(
    state: &Path,
    repos: &crate::config::Reviewed,
    login: &str,
    since: Option<Timestamp>,
    wanted: Wanted,
) -> Result<Value> {
    if let Wanted::Past {
        cursor: Some(cursor),
        ..
    } = wanted
        && !is_run_id(cursor)
    {
        fail!("wooper-reviews: --cursor takes the next_cursor a page printed, not {cursor}")
    }
    let Runs {
        prs: runs,
        local,
        listed: all,
        reader,
    } = read_runs(state, repos, |run| {
        run.newest && (!run.local || since.is_none_or(|s| run.started >= s))
    })?;
    let now = fsx::now();
    // Each PR's newest run with its review and the list that holds it, newest first.
    let mut seen = HashSet::new();
    let mut entries: Vec<Newest> = Vec::new();
    for run in &runs {
        if !seen.insert(pr_of(run)) {
            continue;
        }
        let mut review = reader.record(run, false);
        let item = crate::decide::section(&review).map(|group| review_item(&review, group, &now));
        let in_window = since.is_none_or(|s| run.started >= s);
        let waits = item
            .as_ref()
            .is_some_and(|i| NEEDS_YOU.iter().any(|g| i["group"] == *g));
        let list = List::of(item.is_none(), in_window, waits);
        review.insert("item".into(), item.unwrap_or(Value::Null));
        entries.push(Newest { review, run, list });
    }
    let locals: Vec<Object> = local_reviews(&local, &reader)
        .into_iter()
        .map(|mut review| {
            let item =
                crate::decide::section(&review).map(|group| review_item(&review, group, &now));
            review.insert("item".into(), item.unwrap_or(Value::Null));
            review.insert("stack".into(), Value::Null);
            review
        })
        .collect();
    let listed = |list: List| move |entry: &&Newest| entry.list == Some(list);
    // The stacks the reviews of either list saved, which each list's stacks take every PR of.
    let mut files = list_files_index(state);
    files.keep(all.iter().map(|run| run.name.clone()).collect());
    let saved = SavedStacks::of(
        entries.iter().filter(|e| e.list.is_some()).map(|e| e.run),
        &mut files,
    );
    let branch_of = |review: &Object| {
        let key = (
            str_of(review, "repo")?.to_string(),
            review.get("pr")?.as_i64()?,
        );
        reader.synced.get(&key)?.get("head_ref")?.as_str()
    };
    let mut out = json!({"since": since.map(|s| local_time(s.as_second()))});
    // The rows, the list's stacks, and the runs of the rows.
    let (rows, list, stacks, shown): (Vec<Object>, &str, Object, HashSet<String>) = match wanted {
        Wanted::Reviews => {
            let mut requests: Vec<Object> = reader
                .requests()
                .into_iter()
                .filter_map(|r| r.as_object().cloned())
                .collect();
            let mut rows: Vec<(Object, Option<&Object>)> = entries
                .iter()
                .filter(listed(List::Reviews))
                .map(|e| (e.review.clone(), e.run.summary["item"].as_object()))
                .collect();
            let mut current: Vec<(&mut Object, Option<&Object>)> = rows
                .iter_mut()
                .map(|(review, item)| (review, *item))
                .collect();
            current.extend(requests.iter_mut().map(|r| (r, None)));
            let stacks = reader.set_stacks(&mut current, &saved);
            let removed = entries.iter().filter(listed(List::Past)).count()
                + locals.iter().filter(|r| r["item"].is_null()).count();
            out["removed"] = json!(removed);
            out["requests"] = json!(requests);
            out["queued"] = json!(reader.queue.iter().map(Queued::to_json).collect::<Vec<_>>());
            let mut rows: Vec<Object> = rows.into_iter().map(|(r, _)| r).collect();
            rows.extend(locals.iter().filter(|r| !r["item"].is_null()).cloned());
            let shown = rows
                .iter()
                .filter_map(|r| str_of(r, "run_id").map(String::from))
                .collect();
            (rows, "reviews", stacks, shown)
        }
        Wanted::Past {
            query,
            limit,
            cursor,
        } => {
            // The removed reviews that match, newest first: a run's name starts with when it started.
            let mut found: Vec<(&Object, Option<&Object>)> = entries
                .iter()
                .filter(listed(List::Past))
                .map(|e| (&e.review, e.run.summary["item"].as_object()))
                .chain(
                    locals
                        .iter()
                        .filter(|r| r["item"].is_null())
                        .map(|r| (r, None)),
                )
                .filter(|(review, _)| matches_query(review, branch_of(review), query))
                .collect();
            found.sort_by(|a, b| str_of(b.0, "run_id").cmp(&str_of(a.0, "run_id")));
            out["query"] = json!(query);
            out["total"] = json!(found.len());
            let mut after = found.into_iter().filter(|(review, _)| {
                cursor.is_none_or(|c| str_of(review, "run_id").is_some_and(|id| id < c))
            });
            let mut page: Vec<(Object, Option<&Object>)> = after
                .by_ref()
                .take(limit)
                .map(|(review, item)| (review.clone(), item))
                .collect();
            out["next_cursor"] = match after.next() {
                Some(_) => json!(page.last().and_then(|(r, _)| str_of(r, "run_id"))),
                None => Value::Null,
            };
            let mut rows: Vec<(&mut Object, Option<&Object>)> = page
                .iter_mut()
                .map(|(review, item)| (review, *item))
                .collect();
            let stacks = reader.set_stacks(&mut rows, &saved);
            let rows: Vec<Object> = page.into_iter().map(|(r, _)| r).collect();
            let shown = rows
                .iter()
                .filter_map(|r| str_of(r, "run_id").map(String::from))
                .collect();
            (rows, "past", stacks, shown)
        }
    };
    // Each stack PR's user review on GitHub, and the newest review of each stack PR the rows leave
    // out, with the list that holds it, which the stack panel opens rather than calling the PR not
    // reviewed, and counts in the other list.
    let mut by_pr: HashMap<(Option<String>, i64), Vec<&Path>> = HashMap::new();
    for run in all.iter().filter(|run| !run.local) {
        by_pr
            .entry((run.repo.clone(), run.pr))
            .or_default()
            .push(&run.path);
    }
    let newest: HashMap<(Option<String>, i64), &Newest> = entries
        .iter()
        .map(|entry| (pr_of(entry.run), entry))
        .collect();
    let mut stacks = Value::Object(stacks);
    let mut github: HashMap<(String, i64), Value> = HashMap::new();
    let mut stack_reviews = vec![];
    let entries_of = stacks
        .as_object_mut()
        .into_iter()
        .flat_map(|s| s.values_mut())
        .filter_map(|stack| stack["prs"].as_array_mut())
        .flatten();
    for entry in entries_of {
        let (Some(repo), Some(pr)) = (
            entry["repo"].as_str().map(String::from),
            entry["pr"].as_i64(),
        ) else {
            continue;
        };
        let key = (repo, pr);
        if !github.contains_key(&key) {
            let pr_runs = by_pr
                .get(&(Some(key.0.clone()), pr))
                .map_or(&[][..], Vec::as_slice);
            let r = Ref {
                repo: key.0.clone(),
                pr,
            };
            let pr_files: Vec<Value> = pr_runs
                .iter()
                .map(|run| files.value(&fsx::name_of(run), || list_files(run)))
                .collect();
            let found = github_review(
                login,
                &pr_files,
                saved.info.get(&r),
                reader.synced.get(&key),
            );
            github.insert(key.clone(), found);
            if let Some(found) = newest
                .get(&(Some(key.0.clone()), pr))
                .filter(|e| str_of(&e.review, "run_id").is_none_or(|id| !shown.contains(id)))
            {
                let mut review = found.review.clone();
                review.insert("stack".into(), Value::Null);
                review.insert("list".into(), List::name(found.list));
                stack_reviews.push(review);
            }
        }
        entry["github"] = github[&key].clone();
    }
    out["reviews"] = json!(rows);
    out["stacks"] = json!({ list: stacks });
    out["stack_reviews"] = json!(stack_reviews);
    Ok(out)
}

/// The states of the user's own GitHub review that the stack panel names; a dismissed review is none.
const REVIEW_STATES: [&str; 3] = ["approved", "commented", "changes_requested"];

/// The user's own review of a PR on GitHub, as Wooper last read it, which the stack panel shows:
/// {state, commit, head_moved, new_commits}. state is approved, commented, or changes_requested;
/// commit, the head the review read, null when unknown; head_moved, whether the PR's head has moved
/// past that commit since; new_commits, how many commits came after it by the last sync, null when
/// unknown. Null when, as far as Wooper knows, the user has no such review of the PR.
///
/// Wooper learns of the review three ways, and the newest wins: each review the user posted with
/// wooper submit (submit.json's response, at GitHub's time); the reviewers in the pr-details.json of
/// the PR's newest run that has one, which the review and each sync read (src/details.rs); and the
/// reviews in the newest stack.json read of the PR (info), which every stack read gives
/// (request::reviews_of). A read without a review of the user's counts too, as after their review
/// was dismissed; a stack.json from before stacks saved reviews tells nothing, nor does a read
/// without login, [user] github_login. The PR's head is likewise the newest of what those reads and
/// the review itself saw. runs are the list_files of the PR's runs, newest first; synced, the last
/// sync's entry for the PR.
fn github_review(
    login: &str,
    runs: &[Value],
    info: Option<&Value>,
    synced: Option<&Object>,
) -> Value {
    let time = |v: &Value| v.as_str().and_then(fsx::parse_time);
    let mine = |list: &Value| {
        list.as_array()
            .into_iter()
            .flatten()
            .find(|r| r["login"] == login)
            .map(|r| {
                (
                    r["state"].as_str().unwrap_or_default().to_string(),
                    r["commit"].clone(),
                )
            })
    };
    let mut reviews: Vec<(Timestamp, Option<(String, Value)>)> = vec![];
    let mut heads: Vec<(Timestamp, String)> = vec![];
    // A follow-up that posted only replies has no response, since it posted no review.
    for run in runs {
        let posted = &run["posted"];
        if !posted.is_object() {
            continue;
        }
        let response = &posted["response"];
        if let (Some(at), Some(state)) =
            (time(&response["submitted_at"]), response["state"].as_str())
        {
            reviews.push((
                at,
                Some((state.to_lowercase(), response["commit_id"].clone())),
            ));
        }
        // Each change of the decision since (crate::review_decision): a dismissal leaves no review.
        let changes = posted.get(crate::review_decision::CHANGES);
        for change in changes.and_then(Value::as_array).into_iter().flatten() {
            let state = match change["to"].as_str() {
                Some("APPROVE") => "approved",
                Some("REQUEST_CHANGES") => "changes_requested",
                _ => "dismissed",
            };
            if let Some(at) = time(&change["at"]) {
                reviews.push((at, Some((state.into(), change["commit_id"].clone()))));
            }
        }
    }
    let reads = [
        runs.iter()
            .find_map(|run| Some(&run["details"]).filter(|d| d.is_object()))
            .map(|d| {
                (
                    d["reviewers"].clone(),
                    d["head_sha"].clone(),
                    d["fetched_at"].clone(),
                )
            }),
        info.map(|i| {
            (
                i.get("reviews").cloned().unwrap_or(Value::Null),
                i["head_sha"].clone(),
                i["fetched_at"].clone(),
            )
        }),
    ];
    for (list, head, at) in reads.into_iter().flatten() {
        let Some(at) = time(&at) else {
            continue;
        };
        if !login.is_empty() && list.is_array() {
            reviews.push((at, mine(&list)));
        }
        if let Some(head) = head.as_str() {
            heads.push((at, head.to_string()));
        }
    }
    reviews.sort_by_key(|(at, _)| *at);
    let Some((at, Some((state, mut commit)))) = reviews.last().cloned() else {
        return Value::Null;
    };
    if !REVIEW_STATES.contains(&state.as_str()) {
        return Value::Null;
    }
    // A read from before reads saved each review's commit takes it from the newest older one of the
    // same state, such as the approval wooper submit posted.
    if commit.is_null() {
        commit = reviews
            .iter()
            .rev()
            .filter_map(|(_, r)| r.as_ref())
            .find(|(s, c)| *s == state && c.is_string())
            .map_or(Value::Null, |(_, c)| c.clone());
    }
    // The review read its commit as the head, unless a read as new or newer saw another.
    let head = match heads.into_iter().max_by_key(|(at, _)| *at) {
        Some((read, head)) if read >= at => Some(head),
        _ => commit.as_str().map(String::from),
    };
    let head_moved = commit
        .as_str()
        .zip(head.as_deref())
        .is_some_and(|(c, h)| c != h);
    let new_commits = synced
        .filter(|e| head_moved && e.get("reviewed_head") == Some(&commit))
        .filter(|e| str_of(e, "head_sha") == head.as_deref())
        .and_then(|e| e.get("new_commits").cloned())
        .unwrap_or(Value::Null);
    json!({"state": state, "commit": commit, "head_moved": head_moved, "new_commits": new_commits})
}

/// What stops every review: the first of unset, the causes the settings give (unset), since null;
/// else, while the newest review that ended or waits stopped at another cause whose scope is all,
/// that cause, since when the first of the reviews just before it at the same cause ended, or
/// started for one that waits; and waiting, how many PRs' newest review waits, leaving out those the
/// user removed or parked. None otherwise.
fn read_blocked(reviews: &[Object], unset: &[Value]) -> Value {
    let ended: Vec<&Object> = reviews
        .iter()
        .filter(|r| r["outcome"] != "running")
        .collect();
    let settings = |c: &Value| SETTINGS_CAUSES.iter().any(|id| c["id"] == *id);
    let (stopped, since) = if let Some(first) = unset.first() {
        (first.clone(), Value::Null)
    } else if let Some(stopped) = ended
        .first()
        .map(|r| &r["cause"])
        .filter(|c| c["scope"] == "all" && !settings(c))
    {
        let mut first = ended[0];
        for review in &ended {
            if review["cause"].is_null() || review["cause"]["id"] != stopped["id"] {
                break;
            }
            first = review;
        }
        let since = if first["ended_at"].is_null() {
            &first["started_at"]
        } else {
            &first["ended_at"]
        };
        (stopped.clone(), since.clone())
    } else {
        return Value::Null;
    };
    let (mut newest, mut waiting) = (HashSet::new(), 0);
    for review in reviews {
        let key = (review["repo"].to_string(), review["pr"].to_string());
        if !newest.contains(&key)
            && review["outcome"] == "waiting"
            && review["removed_by_user"] == false
            && review.get("hold").is_none_or(Value::is_null)
        {
            waiting += 1;
        }
        newest.insert(key);
    }
    let mut out = stopped.as_object().cloned().unwrap_or_default();
    out.insert("since".into(), since);
    out.insert("waiting".into(), json!(waiting));
    Value::Object(out)
}

fn zoned(iso: &str, now: &Zoned) -> Zoned {
    fsx::parse_time(iso)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(now.time_zone().clone())
}

/// A time of day as Prompting Time's rows show it, such as 3:45 PM.
pub fn clock(when: &Zoned) -> String {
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

/// How a row words a review the user queued, from how it starts (Reader::user_start): "Rerun
/// starting…", "Rerun queued · 2 ahead", "Rerun queued · Wooper is paused", or "Rerun queued ·
/// Wooper isn't running", with word in place of Rerun; held as waiting_words says.
pub fn start_words(word: &str, start: &str, ahead: usize, held: Option<&str>) -> String {
    waiting_words(word, true, start, ahead, None, held)
}

/// How a row words a review that waits to start, named word, from how it starts (Reader::starts):
/// "re-review starting…" while it starts within moments; else word, with queued "re-review queued",
/// then how it starts, in few words so the row fits: "starts next" when it starts as the next running
/// review finishes, "2 ahead" behind 2 others, "Wooper is paused", "Wooper isn't running", "PR
/// active · starts after 3:47 PM" while it waits for its PR to settle (src/settle.rs), or "starts at
/// 10:00" for starts_at, or "starts next round" when that is unknown. A queued review's own row says "follow-up · starts at 10:00"; a review's row, for its PR's
/// next review, "re-review queued · starts at 10:00". One that waits in the running round's queue
/// while the round holds it, held, says why: "follow-up · starts next · held: the Mac is busy (load 29.5)".
fn waiting_words(
    word: &str,
    queued: bool,
    start: &str,
    ahead: usize,
    starts_at: Option<i64>,
    held: Option<&str>,
) -> String {
    let held = held.map_or_else(String::new, |why| format!(" · held: {why}"));
    let how = match start {
        "waits" if ahead > 0 => format!("{ahead} ahead{held}"),
        "waits" => format!("starts next{held}"),
        "paused" => "Wooper is paused".into(),
        "stopped" => "Wooper isn't running".into(),
        "settles" => format!(
            "PR active · starts after {}",
            starts_at.map_or_else(String::new, |at| short_time(&local_time(at), &fsx::now()))
        ),
        "scheduled" => match starts_at {
            Some(at) => format!("starts at {}", short_time(&local_time(at), &fsx::now())),
            None => "starts next round".into(),
        },
        _ => return format!("{word} starting…"),
    };
    format!("{word}{} · {how}", if queued { " queued" } else { "" })
}

/// The URLs of the PRs wooper-fetch's look at the recheck list (poll/recheck-prs.json) found merged or
/// closed, which select drops from the list.
fn closed_on_github(state: &Path) -> HashSet<String> {
    fsx::read_json(&state.join("poll").join("recheck-prs.json"))
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| p["state"] != "OPEN")
        .filter_map(|p| p["url"].as_str().map(String::from))
        .collect()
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
        format!("failed {failures} times at this head")
    } else {
        "won't retry on its own".into()
    })
}

fn review_item(review: &Object, group: &str, now: &Zoned) -> Value {
    if group == "local" {
        return local_item(review, now);
    }
    let (repo, pr, cause) = (review["repo"].as_str(), &review["pr"], &review["cause"]);
    let name = match repo {
        Some(r) => format!("{}#{pr}", r.rsplit('/').next().unwrap_or(r)),
        None => format!("#{pr}"),
    };
    let outcome = review["outcome"].as_str().unwrap_or_default();
    // A queued rerun's line replaces what the run it reruns says, such as why it failed, which
    // wooper-show still gives as the previous attempt.
    let rerun = group == "reviewing" && crate::decide::rerun_queued(review);
    let progress_words = (outcome == "running" && !rerun)
        .then(|| crate::watch::words(review.get("progress").unwrap_or(&Value::Null), now))
        .flatten();
    // A queued review that starts within moments shows as running.
    let runs_now = review.get("rerun_start") == Some(&json!("starting"))
        || review.get("rerun_start").is_none_or(Value::is_null)
            && review.get("rerun_runs_now") == Some(&json!(true));
    let standing = if rerun {
        // How the queued review starts, and for one wooper request queued, where it sits in its stack.
        let stack = review
            .get("stack_words")
            .and_then(Value::as_str)
            .filter(|_| review.get("rerun_requested") == Some(&json!(true)));
        let words = review
            .get("rerun_words")
            .and_then(Value::as_str)
            .unwrap_or("Rerun starting…");
        match stack {
            Some(stack) => format!("{words} · {stack}"),
            None => words.to_string(),
        }
    } else if let Some(submitted) = review["submitted"].as_object() {
        let verb = match submitted["event"].as_str() {
            Some("APPROVE") => "approved",
            Some("REQUEST_CHANGES") => "requested changes",
            Some("DISMISSED") => "withdrew approval",
            _ => "commented",
        };
        match submitted["at"].as_str() {
            Some(at) => format!("{verb} {}", short_date(at, now)),
            None => verb.to_string(),
        }
    } else if let Some(words) = review
        .get("nothing_to_review")
        .and_then(Value::as_str)
        .filter(|_| outcome == "not_reviewed")
    {
        words.to_string()
    } else if group == "parked" {
        "parked".into()
    } else if let Some(state) = review
        .get("pr_state")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "merged" | "closed") && outcome != "running")
    {
        state.into()
    } else if let Some(words) = &progress_words {
        words.clone()
    } else if outcome == "running" {
        format!(
            "reviewing since {}",
            short_date(review["started_at"].as_str().unwrap_or_default(), now)
        )
    } else if outcome == "waiting" {
        if cause.is_null() {
            "waiting for the next round".into()
        } else if cause["id"] == "provider_full" {
            // A review on a provider with no room, which waits for a later round.
            format!("held: {NO_ROOM}")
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
        // One line: Wooper's reason, which the row cuts to fit.
        review
            .get("not_reviewed_reason")
            .and_then(Value::as_str)
            .map(|r| r.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "skipped by the review agent".into())
    } else if review["needs_you"] == false {
        "not submitted".into()
    } else if review.get("unposted") == Some(&json!(true)) {
        // The page locks its Submit, so the row says why the review still waits.
        "fixes pushed, review not posted".into()
    } else {
        findings_words(
            review["findings"].as_u64().unwrap_or(0) as usize,
            review
                .get("carried_drafts")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
        )
    };
    let stalled = outcome == "running"
        && review
            .get("progress")
            .is_some_and(|p| p["stalled_since"].is_string());
    // Its agent waits on the user's approval (src/answer.rs).
    let asks_you = outcome == "running"
        && review
            .get("progress")
            .and_then(|p| p["approvals"].as_array())
            .is_some_and(|a| !a.is_empty());
    let dot = if rerun {
        if runs_now { "running" } else { "idle" }
    } else if !review["submitted"].is_null() || matches!(group, "parked" | "done") {
        "idle"
    } else {
        match outcome {
            "running" if stalled || asks_you => "attention",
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
    // when it started, and drops a row action that manifest does not declare. wooper-rerun reads the
    // run's run.json, or for a run that stopped before writing it, another run of its PR's, which also
    // gave it its repo (run_folders).
    // Review anyway queues the full review a Not reviewed row lacks, in place of a plain rerun.
    // A PR GitHub merged or closed before its review started has nothing to review or park.
    let nothing = outcome == "not_reviewed";
    if !running && !nothing && repo.is_some() {
        actions.push(if group == "not-reviewed" {
            "review-anyway"
        } else {
            "rerun"
        });
    }
    // A stalled review offers Stop, and Rerun review, which stops it first (work::rerun).
    if stalled {
        actions.extend(["stop", "rerun"]);
    }
    if review["submitted"].is_null() && group != "parked" && !nothing && repo.is_some() {
        actions.push("park");
    }
    // Mark done, for a review that ended and still waits on the user's decision, or that the user
    // parked; done moves it to Done at its head without posting it.
    let decides = matches!(
        group,
        "ready" | "look" | "failed" | "not-reviewed" | "parked"
    );
    if !running && decides && review["submitted"].is_null() && repo.is_some() {
        actions.push("done");
    }
    if !running {
        actions.push("remove");
    }
    // wooper start starts the re-review or follow-up the recheck list holds for the PR now.
    let next_review = review.get("next_review").unwrap_or(&Value::Null);
    if next_review["can_start"] == true {
        actions.push("start-now");
    }
    let mut detail = vec![name];
    if let Some(author) = review["author"].as_str() {
        detail.push(format!("@{author}"));
    }
    // A follow-up of the user's posted comments says so, with how many still wait on the author.
    if let Some(counts) = review.get("follow_up").filter(|c| c.is_object()) {
        let words = crate::follow_up::Addressed::from_json(counts).and_then(|a| a.row_words());
        detail.push(match words {
            Some(words) => format!("follow-up · {words}"),
            None => "follow-up".into(),
        });
    }
    detail.push(standing);
    // A rerun reviews the PR's head as it is now, so the commits since this review need no word.
    let carried = review
        .get("rebased")
        .and_then(|r| r["head_sha"].as_str())
        .is_some_and(|h| review.get("pr_head_sha").and_then(Value::as_str) == Some(h));
    if group != "done" && !rerun && carried {
        // A rebase carried the review forward to the PR's newest head: with no code change, or with
        // the base's edits beside hunks no finding or comment is on (crate::rebase).
        let beside = review["rebased"]["beside"].as_array().map_or(0, Vec::len);
        detail.push(if beside == 0 {
            "rebased, no code change".into()
        } else {
            format!(
                "rebased, the base changed code beside {}",
                fsx::plural(beside, "hunk", "hunks")
            )
        });
    } else if group != "done"
        && !rerun
        // A queued re-review is of the new commits, so its words say enough.
        && next_review["kind"] != "re-review"
        && review.get("pr_state").and_then(Value::as_str) == Some("open")
        && review["head_sha"] != review["pr_head_sha"]
    {
        detail.push(match review.get("new_commits").and_then(Value::as_u64) {
            Some(1) => "1 new commit since review".into(),
            Some(n) if n > 0 => format!("{n} new commits since review"),
            _ => "new commits since review".into(),
        });
    }
    // The re-review or follow-up the recheck list holds for the PR, and when it starts.
    if let Some(words) = next_review["words"].as_str().filter(|_| !rerun) {
        detail.push(words.to_string());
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
    let mut item = json!({
        "id": review["run_id"],
        "group": group,
        "title": title,
        "detail": detail.join(" · "),
        "dot": dot,
        "project": null,
        "updated_at": updated.unwrap_or_else(|| review["started_at"].clone()),
        "route": format!("/reviews/{}", review["run_id"].as_str().unwrap_or_default()),
        "actions": actions,
    });
    // The part of detail a running review's progress gave, which the page replaces with words that
    // change by the second (src/watch.rs); Prompting Time ignores it.
    if let Some(words) = progress_words {
        item["progress_words"] = json!(words);
    }
    item
}

/// What a review's row says of its comments: "no findings", "1 finding", "3 findings"; or, for a
/// review that carried drafts from earlier reviews that still apply, those beside the new findings,
/// "0 new findings · 8 drafts still apply", so a re-review that found nothing new doesn't read as one
/// with nothing to post.
pub fn findings_words(findings: usize, carried: usize) -> String {
    if carried == 0 {
        return match findings {
            0 => "no findings".into(),
            n => fsx::plural(n, "finding", "findings"),
        };
    }
    format!(
        "{} · {}",
        fsx::plural(findings, "new finding", "new findings"),
        drafts_apply(carried)
    )
}

/// "1 draft still applies", "8 drafts still apply".
pub fn drafts_apply(carried: usize) -> String {
    match carried {
        1 => "1 draft still applies".into(),
        n => format!("{n} drafts still apply"),
    }
}

/// A local review's row in the group of local work: its branch, its repo and checkout, and how it went,
/// with Remove once it ends, as a PR review's row has, and no other action, since the rest, such as
/// Rerun review, act on a PR; wooper review-local-work reviews local work again.
fn local_item(review: &Object, now: &Zoned) -> Value {
    let outcome = review["outcome"].as_str().unwrap_or_default();
    let findings = review["findings"].as_u64().unwrap_or(0);
    let repo = review["repo"]
        .as_str()
        .map(|r| r.rsplit('/').next().unwrap_or(r));
    let mut detail = vec![repo.unwrap_or("local work").to_string()];
    if review.get("local").is_some_and(|l| l["snapshot"] == true) {
        detail.push("uncommitted changes".into());
    }
    // A follow-up of an earlier local review says so, with how many of the earlier findings are still
    // open, as a PR's follow-up row does.
    if let Some(counts) = review.get("follow_up").filter(|c| c.is_object()) {
        let words = crate::follow_up::Addressed::from_json(counts).and_then(|a| a.row_words());
        detail.push(match words {
            Some(words) => format!("follow-up · {words}"),
            None => "follow-up".into(),
        });
    }
    let progress = (outcome == "running")
        .then(|| crate::watch::words(review.get("progress").unwrap_or(&Value::Null), now))
        .flatten();
    detail.push(match outcome {
        "running" => progress.clone().unwrap_or_else(|| "Reviewing…".into()),
        "failed" => "Review failed".into(),
        _ => {
            let verdict = match review["verdict"].as_str() {
                Some("approve_once_ci_passes") => "looks ready",
                Some("look_first") => "needs a look",
                _ => "reviewed",
            };
            format!(
                "{verdict} · {}",
                fsx::plural(findings as usize, "comment", "comments")
            )
        }
    });
    let dot = match (outcome, review["verdict"].as_str()) {
        ("running", _) => "running",
        ("failed", _) => "error",
        (_, Some("look_first")) => "attention",
        (_, Some("approve_once_ci_passes")) => "success",
        _ => "idle",
    };
    let id = review["run_id"].as_str().unwrap_or_default();
    let mut item = json!({
        "id": id,
        "group": "local",
        "title": review["title"],
        "detail": detail.join(" · "),
        "dot": dot,
        "project": null,
        "updated_at": if review["ended_at"].is_null() { review["started_at"].clone() } else { review["ended_at"].clone() },
        "route": format!("/reviews/{id}"),
        "actions": if outcome == "running" { json!([]) } else { json!(["remove"]) },
    });
    if let Some(words) = progress {
        item["progress_words"] = json!(words);
    }
    item
}

/// The newest review of each PR, or of each branch of local work, among reviews, newest first, that
/// waits or failed at a cause, leaving out one the user removed, posted, parked, or marked done: the
/// reviews the Causes tab lists under the cause that holds them back.
fn cause_reviews(reviews: &[Object]) -> Vec<Value> {
    let mut seen = HashSet::new();
    reviews
        .iter()
        .filter(|review| {
            let local = review
                .get("local")
                .map(|l| format!("{} {}", l["branch"], l["path"]));
            seen.insert((review["repo"].to_string(), review["pr"].to_string(), local))
                && review["removed_by_user"] != true
                && review["submitted"].is_null()
                && review.get("hold").is_none_or(Value::is_null)
                && matches!(review["outcome"].as_str(), Some("waiting" | "failed"))
                && !review["cause"].is_null()
        })
        .map(|review| Value::Object(review.clone()))
        .collect()
}

/// The fields of Prompting Time's status format 2: Wooper's agent row, the causes that stop every
/// review as blockers, unset's first, and the newest review of each PR the user did not remove as
/// items, at most 50, those still current before the finished ones and each part newest first.
fn status_v2(status: &Object, reviews: &[Object], unset: &[Value], now: &Zoned) -> Object {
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
    for review in reviews {
        // A local review is told apart by its branch and checkout, as it has no PR.
        let local = review
            .get("local")
            .map(|l| format!("{} {}", l["branch"], l["path"]));
        if !seen.insert((review["repo"].to_string(), review["pr"].to_string(), local)) {
            continue;
        }
        if let Some(group) = crate::decide::section(review) {
            items.push((review, review_item(review, group, now)));
        }
    }
    let mut causes: Vec<(String, String)> = Vec::new();
    for c in unset
        .iter()
        .chain([blocked].into_iter().filter(|b| !b.is_null()))
    {
        let id = c["id"].as_str().unwrap_or_default();
        if !causes.iter().any(|(had, _)| had == id) {
            causes.push((id.into(), c["summary"].as_str().unwrap_or_default().into()));
        }
    }
    for (review, item) in &items {
        if item["group"] == "waiting"
            && !review["cause"].is_null()
            && !SETTINGS_CAUSES
                .iter()
                .any(|id| review["cause"]["id"] == *id)
        {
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
    ordered.sort_by_key(|item| matches!(item["group"].as_str(), Some("parked" | "done")));
    let truncated = ordered.len() > STATUS_ITEMS;
    ordered.truncate(STATUS_ITEMS);
    json!({
        "format": 2,
        "agent": agent,
        "blockers": causes.iter().map(|(id, title)| {
            // Settings fixes what the settings lack, which check doesn't.
            let (route, action) = if SETTINGS_CAUSES.contains(&id.as_str()) {
                ("/settings".to_string(), Value::Null)
            } else {
                (format!("/causes/{id}"), json!("check"))
            };
            json!({"id": id, "title": title, "dot": "error", "route": route, "action": action})
        }).collect::<Vec<_>>(),
        "items": ordered,
        "truncated": truncated,
    })
    .as_object()
    .cloned()
    .unwrap()
}

/// Wooper's status for wooper-status: whether wooper-run's round runs and what it reviews, whether
/// Wooper is paused, when the next scheduled round starts, the reviews that start soon (queued, see
/// Reader::queue), how the last round ended, what blocks every review (unset first, the causes the
/// settings give), the reviews a cause holds back (cause_reviews), the home folder, how many rounds
/// started on each of the last 15 local days by result, and beside them the same status in Prompting
/// Time's status format 2; with all_reviews, wooper status --reviews, the reviews of the last 30
/// days too.
pub fn read_status(
    state: &Path,
    repos: &crate::config::Reviewed,
    unset: &[Value],
    all_reviews: bool,
) -> Result<Value> {
    let read = |name: &str| fsx::read_text(&state.join(name));
    let since = review_days_ago();
    let runs = read_runs(state, repos, recent(since))?;
    let reader = &runs.reader;
    let (next_round, current, record) =
        (reader.next_round, reader.round_holder, reader.round.clone());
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
    // The sync reads each PR's newest run, which read_runs keeps, whenever it started.
    // A review whose summary says it posted nothing, or posted an approval, can't follow its removal.
    let posted: HashMap<&Path, bool> = runs
        .prs
        .iter()
        .map(|run| {
            let posted = &run.summary["posted"];
            (
                run.path.as_path(),
                posted.is_object() && posted["event"] != "APPROVE",
            )
        })
        .collect();
    let hold = |repo: &str, pr: i64, head: &str| reader.hold_at(repo, pr, head);
    let may_follow = |run: &Path| posted.get(run).copied().unwrap_or(true);
    let to_ask = crate::sync::to_ask(
        state,
        &crate::sync::Holds {
            hold: &hold,
            may_follow: &may_follow,
        },
        runs.prs
            .iter()
            .map(|run| (run.path.clone(), run.summary["item"].as_object().cloned())),
    );
    let reviews = status_reviews(&runs, since);
    let stuck = crate::processes::stuck_count(state, &reviews);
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
            // How far the round got: sync, fetch, poll, start, or reviews once it started the reviews
            // that may start now (src/round.rs); null for a round from before steps.
            "step": record.as_ref().map_or(Value::Null, |r| r["step"].clone()),
            "reviewing": reviewing_now(record.as_ref()),
        },
        "queued": reader.queue.iter().map(Queued::to_json).collect::<Vec<_>>(),
        "last_round": last_round,
        "sync": {
            "last": crate::sync::last(state).map(|mut l| { l.remove("prs"); l.remove("branches"); Value::Object(l) }),
            "to_ask": to_ask,
        },
        "blocked": read_blocked(&reviews, unset),
        // Teardown scripts that failed or ran over their limit (src/cleanups.rs), which the page's
        // Processes tab lists with Clean up, from wooper processes.
        "cleanups": crate::cleanups::list(state),
        // How many items the Processes tab lists as stuck (wooper processes), the sidebar's count.
        "stuck": stuck,
        // The reviews a cause holds back, which the Causes tab lists (cause_reviews).
        "cause_reviews": cause_reviews(&reviews),
        // The home folder, which the page shows as ~ at the start of local work's checkout path, as
        // in ~/code/widgets; null when HOME is unset or empty.
        "home": std::env::var("HOME").ok().filter(|home| !home.is_empty()),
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
    let v2 = status_v2(&status, &reviews, unset, &now);
    status.extend(v2);
    // Every review of the last REVIEW_DAYS for a terminal or a test that asks with --reviews, which
    // the page doesn't: it was 2.4 of the status's 3 MB, read again on every change of files.
    if all_reviews {
        let mut all = reviews_since(&runs.prs, reader, since);
        all.extend(local_reviews(&runs.local, reader));
        status.insert(
            "reviews".into(),
            Value::Array(all.into_iter().map(Value::Object).collect()),
        );
    }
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

/// Adds entry, a round that ended or one wooper-run skipped, to rounds.jsonl, the history
/// wooper-status counts by day: one JSON object a line, oldest first, each round that started on one
/// of the last 15 local days. The file is rewritten through a rename under the state folder's lock,
/// so of two rounds that end at once neither drops the other's line.
pub fn add_round(state: &Path, entry: &Value) -> Result<()> {
    let path = state.join("rounds.jsonl");
    let first_day = fsx::now()
        .date()
        .checked_sub(jiff::Span::new().days(ROUND_DAYS - 1))
        .unwrap();
    let _lock = crate::lock::folder(state)?;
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
    eevee_os::fs::write_atomic(&path, kept.as_bytes(), 0o600)?;
    Ok(())
}

/// wooper-show's co_change: a file outside the PR counts when it changed in at least 60% of the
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

/// One review run for Prompting Time's review screen, as wooper-show prints it.
/// rebased.json with lines: where each finding, left-out candidate, and added comment sits at the head a no-op rebase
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
            findings
                .and_then(|f| f["dropped"].as_array())
                .into_iter()
                .flatten(),
        )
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

/// The files that changed together with paths, the review's files, in the CO_CHANGE_DAYS before the
/// review started, from repo's history at merge_base in its clone (diff::co_change). A commit's history
/// is fixed once its full hash names it, so the answer is saved (cache::get) under the hash, the
/// history's start, and paths, which reading 90 days of history again would take most of wooper
/// show's time for. A git that fails, as for a commit the clone lacks yet, gives no files and saves
/// nothing, since a later fetch may bring the commit.
fn co_change_at(
    repo: Option<&str>,
    merge_base: Option<&str>,
    started: Timestamp,
    paths: &HashSet<String>,
) -> Value {
    let (Some(repo), Some(base)) = (repo, merge_base) else {
        return diff::co_change(&[], paths);
    };
    if paths.is_empty() {
        return diff::co_change(&[], paths);
    }
    let since = fsx::iso(
        &(started - jiff::SignedDuration::from_hours(24 * CO_CHANGE_DAYS)).to_zoned(TimeZone::UTC),
    );
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort();
    let key = json!([repo, base, since, sorted]).to_string();
    let fixed = matches!(base.len(), 40 | 64) && base.bytes().all(|b| b.is_ascii_hexdigit());
    if fixed && let Some(saved) = cache::get("co-change", &key) {
        return saved;
    }
    let Some(history) = diff::clone_log(repo, &[&format!("--since={since}"), "--no-merges", base])
    else {
        return diff::co_change(&[], paths);
    };
    let commits: Vec<HashSet<String>> = history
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
    let value = diff::co_change(&commits, paths);
    if fixed {
        cache::put("co-change", &key, &value);
    }
    value
}

/// The most bytes of a file wooper show --file reads. The page asks for a screenful of lines at a
/// time, and git hands over the whole file, so a larger file, such as generated data, is refused.
const MAX_SHOWN_FILE: usize = 4 << 20;

/// wooper show <run-id> --file <path>: lines of a file the review's diff changes, at the PR's head
/// commit, or with base at the merge base, for the page's Show more lines around a change. It reads
/// them from the git objects of the repo's clone, which outlive the review's checkouts, so a review
/// whose commits a later fetch or gc kept still shows them. path must be one of diff.patch's files,
/// named as at that side (a renamed file's old path at base), which also keeps a path such as
/// ../../etc/passwd from reading anything else. lines is "<first>-<last>", inclusive and counted from
/// 1, such as "40-59", and past the file's end it prints what the file has; without it, every line.
/// Prints the path, side, commit, the first and last line printed, the file's line count (total), and
/// the lines, without their line endings.
pub fn show_lines(
    state: &Path,
    run_id: &str,
    path: &str,
    base: bool,
    lines: Option<&str>,
) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    if !is_run_id(run_id) || !run.is_dir() {
        fail!(
            "wooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    }
    let (first, last) = match lines {
        None => (1, usize::MAX),
        Some(text) => match text
            .split_once('-')
            .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
        {
            Some((a, b)) if a >= 1 && b >= a => (a, b),
            _ => fail!("wooper-show: --lines takes <first>-<last>, such as 40-59, not {text}"),
        },
    };
    let side = if base { "base" } else { "head" };
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let changed = diff::diff_files(&patch).iter().any(|f| {
        if base {
            f.old.as_deref() == Some(path)
        } else {
            f.path == path
        }
    });
    if !changed {
        fail!("wooper-show: {path} is not a file the review's diff changes, at its {side}")
    }
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let repo = str_of(&item, "repo");
    let commit = str_of(&item, if base { "merge_base" } else { "head_sha" });
    let (Some(repo), Some(commit)) = (repo, commit) else {
        fail!("wooper-show: can't load more lines: the review saved no {side} commit")
    };
    let short = &commit[..commit.len().min(12)];
    if diff::read_clone_bytes(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_none()
    {
        fail!(
            "wooper-show: can't load more lines: commit {short} is not in the local copy of {repo}"
        )
    }
    // The blob's name comes from the commit's trees, which a blob-less clone has, so a path missing
    // from the commit and a file whose contents the clone lacks say different things.
    let Some(blob) = diff::read_clone_bytes(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{commit}:{path}"),
        ],
    )
    .map(|out| String::from_utf8_lossy(&out).trim().to_string()) else {
        fail!("wooper-show: {path} is not in commit {short}")
    };
    let size = diff::read_clone_bytes(repo, &["cat-file", "-s", &blob])
        .and_then(|out| String::from_utf8_lossy(&out).trim().parse::<usize>().ok());
    match size {
        None => fail!(
            "wooper-show: can't load more lines: {path} at {short} is not in the local copy of {repo}"
        ),
        Some(size) if size > MAX_SHOWN_FILE => {
            fail!(
                "wooper-show: {path} at {short} has {size} bytes, more than the {MAX_SHOWN_FILE} it shows"
            )
        }
        Some(_) => {}
    }
    let Some(bytes) = diff::read_clone_bytes(repo, &["cat-file", "blob", &blob]) else {
        fail!(
            "wooper-show: can't load more lines: {path} at {short} is not in the local copy of {repo}"
        )
    };
    // git's own test for a binary file: a NUL byte in its first 8,000.
    if bytes[..bytes.len().min(8000)].contains(&0) {
        fail!("wooper-show: {path} at {short} is a binary file")
    }
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text
        .strip_suffix('\n')
        .unwrap_or(&text)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let total = if text.is_empty() { 0 } else { all.len() };
    let end = last.min(total);
    let shown: &[&str] = if first <= end {
        &all[first - 1..end]
    } else {
        &[]
    };
    Ok(json!({
        "path": path,
        "side": side,
        "commit": commit,
        "start": first,
        "end": end.max(first - 1),
        "total": total,
        "lines": shown,
    }))
}

/// The chats of one review run, as wooper show --asks lists them, for the page to read many times a
/// second while an answer streams in, without the rest of the review, which takes a second to read:
/// each chat's `window` of items, and with `only`, that chat alone, which must be one of the run's.
/// With `next_choice`, what a new Ask conversation about it starts with, [jobs] ask's AI in the
/// config's values at its ask_model until the user chose for the review (ask_chat::next_choice),
/// and `ask_models`, each AI's ask model (ask_chat::ask_models).
pub fn show_asks(
    state: &Path,
    run_id: &str,
    window: &Window,
    only: Option<&str>,
    values: &Object,
) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    if !is_run_id(run_id) || !run.is_dir() {
        fail!(
            "wooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    }
    let chats = crate::ask_chat::show(state, &run, window, only, values);
    if let Some(id) = only
        && chats.is_empty()
    {
        fail!("wooper-show: run {run_id} has no chat {id}")
    }
    // What a new Ask conversation about the review starts with (ask-choose without --chat).
    Ok(json!({
        "run_id": run_id,
        "chats": chats,
        "next_choice": crate::ask_chat::next_choice(&run, values),
        "ask_models": crate::ask_chat::ask_models(values),
    }))
}

/// The size of diff.patch above which wooper show leaves it out and lists its files (diff_listing),
/// whose parts the page reads in calls of about this size (show_diff_parts): the biggest reviews'
/// diffs were 2.1 MB of a 3.2 MB show, and Prompting Time drops a command's output over 8 MiB.
pub const DIFF_INLINE_MAX: usize = 256 * 1024;

/// The most bytes of diff.patch one part holds: a file's diff bigger than this, such as a
/// regenerated lockfile's, goes in pieces of at most this size, cut at line ends, so one --diff part
/// stays under Prompting Time's 8 MiB limit on output even when JSON's escapes make it 6 times longer.
/// The biggest file's diff seen was 0.9 MB.
const DIFF_PART_MAX: usize = 1024 * 1024;

/// The parts of a patch too big to print whole, in its order: each file's diff, from its diff --git
/// line to the next one's, in pieces of at most DIFF_PART_MAX bytes (diff::pieces), each with the
/// file's whole diff, of which only the first piece counts the file's lines.
fn diff_parts(patch: &str) -> Vec<(&str, &str, bool)> {
    diff::file_parts(patch)
        .into_iter()
        .flat_map(|file| {
            diff::pieces(file, DIFF_PART_MAX)
                .into_iter()
                .enumerate()
                .map(move |(n, piece)| (piece, file, n == 0))
        })
        .collect()
}

/// The parts of a patch too big to print whole, each by its index in the patch, as wooper show lists
/// them: its file's path, and its path at the merge base, its size in bytes, and the lines the file
/// adds and removes, on a file's first part, 0 on the rest of a file cut in pieces; null for a patch
/// printed whole, one at most DIFF_INLINE_MAX or one that doesn't start with a file's diff --git
/// line, which diff_parts couldn't split back together.
fn diff_listing(patch: &str) -> Value {
    if patch.len() <= DIFF_INLINE_MAX || !patch.starts_with("diff --git ") {
        return Value::Null;
    }
    let mut file = None;
    let files: Vec<Value> = diff_parts(patch)
        .into_iter()
        .enumerate()
        .map(|(index, (part, whole, first))| {
            if first {
                file = diff::diff_files(whole).into_iter().next();
            }
            let counted = |n: usize| if first { n } else { 0 };
            json!({
                "index": index,
                "path": file.as_ref().map(|f| f.path.clone()),
                "old_path": file.as_ref().and_then(|f| f.old.clone()),
                "bytes": part.len(),
                "additions": file.as_ref().map_or(0, |f| counted(f.added.len())),
                "deletions": file.as_ref().map_or(0, |f| counted(f.removed.len())),
            })
        })
        .collect();
    Value::Array(files)
}

/// What tells one diff.patch from a later one, so the page keeps the parts it read only while it is
/// the same: cache::stamp of the file, or null without one.
fn diff_stamp(run: &Path) -> Value {
    fs::metadata(run.join("diff.patch")).map_or(Value::Null, |meta| cache::stamp(&meta))
}

/// wooper show <run-id> --diff <parts>: the parts of the run's diff.patch whose indices parts names,
/// such as 0-3,7, as diff_parts cuts them, in the order of the patch, with the stamp of the
/// diff.patch they come from (diff_stamp). Concatenated in order, all the parts are the patch.
pub fn show_diff_parts(state: &Path, run_id: &str, parts: &str) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    if !is_run_id(run_id) || !run.is_dir() {
        fail!(
            "wooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    }
    let mut wanted = std::collections::BTreeSet::new();
    for piece in parts.split(',').filter(|p| !p.is_empty()) {
        let bad = || {
            fsx::Exit::new(
                1,
                format!(
                    "wooper-show: --diff takes part numbers and ranges such as 0-3,7, not {piece}"
                ),
            )
        };
        let (first, last) = piece.split_once('-').unwrap_or((piece, piece));
        let (first, last): (usize, usize) = (
            first.parse().map_err(|_| bad())?,
            last.parse().map_err(|_| bad())?,
        );
        if last < first {
            return Err(bad());
        }
        wanted.extend(first..=last);
    }
    // The stamp before the read, so a patch rewritten while it is read gives parts no later stamp keeps.
    let stamp = diff_stamp(&run);
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let all = diff_parts(&patch);
    if let Some(&past) = wanted.iter().find(|&&n| n >= all.len()) {
        fail!(
            "wooper-show: the diff of {run_id} has {} parts, so no part {past}",
            all.len()
        )
    }
    let parts: Vec<Value> = wanted
        .into_iter()
        .map(|index| json!({"index": index, "text": all[index].0}))
        .collect();
    Ok(json!({"run_id": run_id, "diff_stamp": stamp, "parts": parts}))
}

/// The steps of one review run and setup.log's last lines, as wooper show lists them, for the page
/// to read each time activity.jsonl or setup.log changes while the review runs, and for its Steps
/// view of a review that ended.
pub fn show_activity(state: &Path, run_id: &str) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    if !is_run_id(run_id) || !run.is_dir() {
        fail!(
            "wooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    }
    let review = if review_lives(state, run_id) {
        Run::Lives
    } else if matches!(
        read_review(&run, &HashMap::new(), &findings_schema()?).outcome,
        "reviewed" | "not_reviewed"
    ) {
        Run::Ended
    } else {
        Run::Failed
    };
    Ok(json!({
        "run_id": run_id,
        "activity": crate::activity::steps(&run, review),
        "setup_tail": crate::activity::setup_tail(&run),
    }))
}

/// The review's draft comments that sit on a line, as since::impact reads them: findings.json's
/// findings and the left-out candidates wooper show keeps but those the user discarded, then the
/// comments the user added, each with its ID, path, side, and line.
pub fn line_drafts(findings: Option<&Value>, drafts: Option<&Value>) -> Vec<Value> {
    let discarded: Vec<&Value> = drafts
        .and_then(|d| d["discarded"].as_array())
        .into_iter()
        .flatten()
        .collect();
    let list = |v: Option<&Value>, key: &str| -> Vec<Value> {
        v.and_then(|v| v[key].as_array())
            .cloned()
            .unwrap_or_default()
    };
    list(findings, "findings")
        .into_iter()
        .chain(
            list(findings, "dropped")
                .into_iter()
                .filter(|d| !discarded.contains(&&d["id"])),
        )
        .chain(list(drafts, "comments"))
        .filter(|d| d["line"].is_i64())
        .collect()
}

/// A submit that pushed its fixes and then failed to post the review, from submit.json, which stays
/// saying posting so no second submit pushes them again: the pushed fixes, as submit.json's fixes, and
/// GitHub's answer, error, null from a Wooper before it saved one. null for any other run.
pub(crate) fn unposted(run: &Path) -> Value {
    match read_object(&run.join("submit.json")) {
        Some(s)
            if str_of(&s, "status") == Some("posting")
                && s.get("fixes").is_some_and(|f| !f.is_null()) =>
        {
            json!({"fixes": s["fixes"], "error": s.get("error").cloned().unwrap_or(Value::Null)})
        }
        _ => Value::Null,
    }
}

/// wooper-show: the review in run_id's folder, as the review page reads it. login, [user]
/// github_login, is the login Wooper posts as, which own_pr compares with the PR's author;
/// values, the config's, say what a new Ask conversation starts on until the user chose
/// (next_choice) and each AI's ask model (ask_models), as show --asks prints them.
pub fn show_review(state: &Path, run_id: &str, login: &str, values: &Object) -> Result<Value> {
    let run = state.join("runs").join(run_id);
    let Some((started, pr)) = parse_run_id(run_id)
        .or_else(|| parse_local_run_id(run_id).map(|at| (at, 0)))
        .filter(|_| run.is_dir())
    else {
        fail!(
            "wooper-show: no run {run_id} in {}",
            state.join("runs").display()
        )
    };
    let schema = findings_schema()?;
    let review = read_review(&run, &running_runs(state), &schema);
    let (title, author) = title_and_author(&run);
    let text = |name: &str| fsx::read_text(&run.join(name));
    let patch = text("diff.patch");
    let ended = review.outcome != "running";
    // The overview without the parts Wooper left out, and what it left out or trimmed; or why it
    // dropped all of it.
    let (overview, problems, dropped) =
        match ended.then(|| diff::read_overview(&run, patch.as_deref().unwrap_or(""))) {
            Some(diff::Overview::Kept { overview, problems }) => (overview, problems, Value::Null),
            Some(diff::Overview::Dropped { reason, .. }) => (Value::Null, vec![], json!(reason)),
            _ => (Value::Null, vec![], Value::Null),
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
    // The PR's newest head as wooper-status gives it, the last sync's among the heads Wooper knows.
    let newest = repo.as_ref().and_then(|r| known_head(state, r, pr));
    let since = match (&head, &newest, &repo) {
        (Some(h), Some(n), _) if h == n => json!([]),
        (Some(h), Some(n), Some(r)) => {
            diff::clone_log(r, &["--first-parent", &format!("{h}..{n}")])
                .map_or(Value::Null, Value::Array)
        }
        _ => Value::Null,
    };
    let files = diff::diff_files(patch.as_deref().unwrap_or(""));
    let diff_files = diff_listing(patch.as_deref().unwrap_or(""));
    let paths: HashSet<String> = files
        .iter()
        .flat_map(|f| [Some(f.path.clone()), f.old.clone()])
        .flatten()
        .collect();
    let merge_base = item
        .as_ref()
        .and_then(|i| str_of(i, "merge_base"))
        .map(String::from);
    // Each finding and left-out candidate says whether its line is in the diff, where GitHub takes an
    // inline comment, so the page can say why one it leaves out by default can't post. The dropped list
    // holds only the candidates Wooper keeps, and dropped_problems says why it skipped each other.
    let mut dropped_problems = Vec::new();
    let findings = review.findings.clone().map(|mut result| {
        for f in result["findings"].as_array_mut().into_iter().flatten() {
            f["in_diff"] = json!(diff::finding_in_diff(&files, f));
        }
        if result.get("dropped").is_some() {
            let (mut kept, problems) = submit::dropped_comments(&result);
            for d in &mut kept {
                d["in_diff"] = json!(diff::finding_in_diff(&files, d));
            }
            result["dropped"] = Value::Array(kept);
            dropped_problems = problems;
        }
        // The replies the review drafted in the user's threads, and a follow-up's retractions, as
        // submit::thread_replies keeps them.
        if result.get("thread_replies").is_some() || crate::follow_up::read(&run).is_some() {
            let (kept, problems) = submit::thread_replies(&run, &result);
            result["thread_replies"] = Value::Array(kept);
            dropped_problems.extend(problems);
        }
        // The entries of the run's carried that Wooper moved drafts by line instead of; carried.json
        // holds why.
        dropped_problems.extend(crate::carried::problems(&run));
        result
    });
    let drafts = review
        .findings
        .as_ref()
        .and_then(|_| submit::read_drafts(&run).ok());
    // What the commits since the review change of it, by since.json at the PR's newest head.
    let since_impact = crate::since::impact(
        &run,
        head.as_deref(),
        newest.as_deref(),
        &files,
        &overview,
        &line_drafts(findings.as_ref(), drafts.as_ref()),
    );
    // The PR tab's description: the body as the last read of the PR's details found it, else as the
    // review's github.json holds it.
    let mut details = read_object(&run.join(crate::details::FILE));
    let saved_body = details.as_mut().and_then(|d| d.remove("body"));
    let description = saved_body
        .or_else(|| {
            read_object(&run.join("github.json"))
                .and_then(|g| g.get("pr").map(|pr| pr["body"].clone()))
        })
        .filter(Value::is_string)
        .unwrap_or(Value::Null);
    // The same description as GitHub draws it, when Wooper saved that for this body.
    let (description_html, description_images) =
        crate::description::saved(&run, &description).unwrap_or((Value::Null, json!([])));
    let after = |name: &str| {
        if ended {
            read_object(&run.join(name))
                .map(Value::Object)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    };
    // Local work has no PR, so no intent: its removal is a mark in its run folder.
    let local = item
        .as_ref()
        .is_some_and(|i| i.get("local").is_some_and(|l| !l.is_null()));
    // A run that stopped before it wrote run.json names no repo or head: as wooper status reads its
    // hold, its repo is that of the PR's run nearest in time that names one (run_folders), and its
    // head the PR's newest known head, or "" (crate::work::ended_head).
    let hold = match repo.clone().or_else(|| nearest_repo(state, run_id, pr)) {
        Some(r) if !local => {
            let at = head
                .clone()
                .or_else(|| known_head(state, &r, pr))
                .unwrap_or_default();
            crate::decide::hold_at(state, &r, pr, &at)
        }
        _ => crate::decide::Hold::None,
    };
    let removed = hold == crate::decide::Hold::Removed || local && run.join(LOCAL_REMOVED).exists();
    let mut shown = json!({
        "run_id": run_id,
        "run": item,
        "title": title,
        "author": author,
        "outcome": review.outcome,
        "nothing_to_review": nothing_to_review(&run),
        "findings": findings,
        "safe_to_approve": review.safe,
        "drafts": drafts,
        // A big diff is left out and its files listed, whose parts the page reads with --diff.
        "diff": if diff_files.is_null() { json!(patch) } else { Value::Null },
        "diff_files": diff_files,
        "diff_stamp": diff_stamp(&run),
        "failure": text("failure.txt"),
        "failure_log": failure_log(&run),
        "submitted": review.posted,
        "cause": review.cause,
        "head_sha": head,
        "rebased": rebased_at_head(&run, findings.as_ref(), drafts.as_ref()),
        "hold": hold.to_json(),
        "removed_by_user": removed,
        "overview": overview,
        "overview_problems": problems,
        "overview_dropped": dropped,
        "dropped_problems": dropped_problems,
        "stack": crate::stack::read(&run),
        // For a follow-up, the comments it checks with their links and replies (follow-up.json).
        "follow_up": crate::follow_up::read(&run),
        "commits_since_review": since,
        "since_impact": since_impact,
        "co_change": co_change_at(repo.as_deref(), merge_base.as_deref(), started, &paths),
        "connections": after("connections.json"),
        "test_gaps": after("test_gaps.json"),
        "examples": after("examples.json"),
        "places_patch": if ended { text("places.patch") } else { None },
        // A review with several sessions: which found each comment, the disputes and their checks, and
        // each other session's overview, examples, and places for the page's switch (src/sessions.rs).
        "sessions": if ended { crate::sessions::read(&run) } else { Value::Null },
        // The explanations of changed functions the page asked for (wooper explain-code), oldest first.
        "code_explains": crate::code_explain::records(&run),
        "description": description,
        "description_html": description_html,
        "description_images": description_images,
        "pr_details": details,
    });
    // Past serde_json's json! limit of keys in one object: the agents' captures of what the change
    // does, with Wooper's red boxes (src/capture.rs).
    shown["captures"] = crate::capture::read_all(&run);
    // Whether the user wrote the PR, whose approval GitHub refuses, so the page offers only Comment.
    shown["own_pr"] = json!(submit::own_pr(&run, login));
    shown["unposted"] = unposted(&run);
    // The fixes made for the review's comments, with their patches (src/fixes.rs).
    shown["fixes"] = crate::fixes::read_all(&run);
    // The review's chats, each its newest items, as show --asks prints them; the page reads older
    // items of a long one with show --asks --chat <id> --before <seq>.
    shown["chats"] = json!(crate::ask_chat::show(
        state,
        &run,
        &Window::newest(eevee_chat::store::WINDOW_DEFAULT),
        None,
        values
    ));
    // What a new Ask conversation about the review starts with, as show --asks says.
    shown["next_choice"] = json!(crate::ask_chat::next_choice(&run, values));
    shown["ask_models"] = json!(crate::ask_chat::ask_models(values));
    // The review's steps and their lines, and setup.log's last lines (src/activity.rs), while it runs
    // or once it failed, whose cards list them; a review that ended well leaves them to show
    // --activity, which the page reads only as its Steps view opens.
    if !matches!(review.outcome, "reviewed" | "not_reviewed") {
        let lives = review_lives(state, run_id);
        shown["activity"] =
            crate::activity::steps(&run, if lives { Run::Lives } else { Run::Failed });
        shown["setup_tail"] = json!(crate::activity::setup_tail(&run));
    }
    Ok(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run folder's summary, with the times that come from its files' modification times left out:
    /// a change here means summaries saved before it no longer hold what summarize gives, so bump
    /// SUMMARY_VERSION along with this pin, or the saved ones go on serving after an update.
    #[test]
    fn a_summary_is_what_summary_version_names() {
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs").join("20310727T010246Z-12");
        fs::create_dir_all(&run).unwrap();
        let write =
            |name: &str, value: Value| fs::write(run.join(name), value.to_string()).unwrap();
        write(
            "run.json",
            json!({"repo": "example-org/example-repo", "pr": 12, "head_sha": "h1", "base_ref": "main",
                "skills": ["a"], "merge_base": "m", "place": {"provider": "p", "sandbox": "s"}}),
        );
        write(
            "findings.json",
            json!({"status": "reviewed", "skip_reason": "", "findings": [],
                "approval": {"verdict": "approve_once_ci_passes", "reason": "Ran the tests."}}),
        );
        write(
            "github.json",
            json!({"pr": {"title": "Return 422", "author": "alice"}}),
        );
        fs::write(
            run.join("diff.patch"),
            "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -1 +1 @@\n-a\n+b\n",
        )
        .unwrap();
        let schema = findings_schema().unwrap();
        let mut summary = summarize(&run, &schema);
        summary["ended_at"] = Value::Null;
        assert_eq!(SUMMARY_VERSION, 1);
        assert_eq!(
            summary,
            json!({"item": {"repo": "example-org/example-repo", "pr": 12, "head_sha": "h1",
                    "base_ref": "main", "place": {"provider": "p"}},
                "outcome": "reviewed", "verdict": "approve_once_ci_passes",
                "verdict_reason": "Ran the tests.", "not_reviewed_reason": null,
                "nothing_to_review": null, "findings": 0, "carried_drafts": 0, "safe": true,
                "posted": null, "cause": null, "title": "Return 422", "author": "alice",
                "additions": 1, "deletions": 1, "changed_files": 1, "ended_at": null,
                "rebased": null, "follow_up": null, "unposted": false}),
            "{summary}"
        );
        // And the fields the run above leaves null, each from a run of its own, and what list_files and
        // pr_files save, pinned by a hash of what they give: a change here needs SUMMARY_VERSION,
        // LIST_FILES_VERSION, or PR_FILES_VERSION bumped, whichever's values changed, and the hash
        // updated.
        let variant = |name: &str, files: &[(&str, Value)]| {
            let folder = state.path().join("runs").join(name);
            fs::create_dir_all(&folder).unwrap();
            for entry in fs::read_dir(&run).unwrap().flatten() {
                fs::copy(entry.path(), folder.join(entry.file_name())).unwrap();
            }
            for (file, value) in files {
                fs::write(folder.join(file), value.to_string()).unwrap();
            }
            folder
        };
        let submit = |status: &str| {
            json!({"status": status, "request": {"event": "COMMENT", "body": "b", "comments": []},
                "response": {"id": 7, "submitted_at": "2031-07-27T10:00:00Z", "state": "COMMENTED",
                    "commit_id": "h1"},
                "fixes": if status == "posting" { json!({"head": "h2"}) } else { Value::Null },
                "error": "HTTP 422"})
        };
        let runs = [
            variant(
                "20310727T010247Z-12",
                &[
                    ("failure.txt", json!("the review ran past its limit")),
                    (
                        "failure.json",
                        json!({"id": "time_limit", "summary": "The review ran past its time limit", "scope": "pr"}),
                    ),
                ],
            ),
            variant(
                "20310727T010248Z-12",
                &[(NOT_REVIEWED, json!({"state": "closed"}))],
            ),
            variant("20310727T010249Z-12", &[("submit.json", submit("posted"))]),
            variant("20310727T010250Z-12", &[("submit.json", submit("posting"))]),
            variant(
                "20310727T010251Z-12",
                &[(crate::rebase::REBASED, json!({"head_sha": "h3"}))],
            ),
            // A follow-up whose overview judged its comments: the counts, and the overview's verdict
            // reason.
            variant(
                "20310727T010252Z-12",
                &[
                    (
                        crate::follow_up::FILE,
                        json!({"items": [{"id": "r1-c1", "round": 1, "kind": "comment"},
                    {"id": "r1-c2", "round": 1, "kind": "comment"}]}),
                    ),
                    (
                        "overview.json",
                        json!({"verdict_reason": "From the overview", "places": [], "layers": [],
                    "flow": null, "checked": [], "not_checked": [], "follow_up": {"summary": "s", "comments": [
                        {"id": "r1-c1", "summary": "s", "status": "fixed", "evidence": "e", "problem": "p"},
                        {"id": "r1-c2", "summary": "s", "status": "fixed_incorrectly", "evidence": "e", "problem": "p"}]}}),
                    ),
                ],
            ),
            // A review the agent declined.
            variant(
                "20310727T010255Z-12",
                &[(
                    "findings.json",
                    json!({"status": "skipped", "skip_reason": "Not small or mechanical.", "findings": [],
                    "approval": {"verdict": "look_first", "reason": "r"}}),
                )],
            ),
            // A draft carried in from an earlier review, included.
            variant(
                "20310727T010254Z-12",
                &[
                    (crate::carried::FILE, json!({})),
                    (
                        "drafts.json",
                        json!({"event": "COMMENT", "message": "", "comments": [{"id": "c1", "carried": {"from": "r"}}],
                    "findings": {"c1": {"included": true}}}),
                    ),
                ],
            ),
            variant(
                "20310727T010253Z-12",
                &[
                    ("submit.json", submit("posted")),
                    (
                        crate::details::FILE,
                        json!({"reviewers": [{"login": "sam", "state": "APPROVED"}], "head_sha": "h1", "fetched_at": "2031-07-27T11:00:00Z", "labels": ["x"]}),
                    ),
                    (
                        crate::stack::FILE,
                        json!({"fetched_at": "2031-07-27T11:00:00Z", "cut": false, "prs": [
                    {"repo": "example-org/example-repo", "pr": 12, "state": "open", "fork": false, "base_ref": "main",
                        "head_ref": "a", "title": "T", "draft": false, "head_sha": "h1", "reviews": [], "body": "x"}]}),
                    ),
                ],
            ),
        ];
        let mut summaries: Vec<Value> = runs
            .iter()
            .map(|folder| {
                let mut summary = summarize(folder, &schema);
                summary["ended_at"] = Value::Null;
                if summary["posted"].is_object() {
                    summary["posted"]["at"] = Value::Null;
                }
                json!([summary, list_files(folder)])
            })
            .collect();
        let prs = state.path().join("prs").join("example-org-example-repo-12");
        fs::create_dir_all(&prs).unwrap();
        fs::write(
            prs.join("h1.json"),
            json!({"started_at": "2031-07-27T10:00:00Z"}).to_string(),
        )
        .unwrap();
        fs::write(
            prs.join(crate::intent::FILE),
            json!({"state": "parked", "at": 1_900_000_100}).to_string(),
        )
        .unwrap();
        summaries.push(pr_files(&prs));
        let given = Value::Array(summaries).to_string();
        assert_eq!(
            (
                SUMMARY_VERSION,
                LIST_FILES_VERSION,
                PR_FILES_VERSION,
                cache::hash(&given)
            ),
            (
                1,
                1,
                1,
                "c198d9e91ad67f30abf65357e857bb1505952cd8b91f460bb55a7172e62392cd".to_string()
            ),
            "{given}"
        );
    }

    #[test]
    fn a_review_that_wrote_its_findings_and_only_cleans_up_no_longer_counts_as_running() {
        let state = tempfile::tempdir().unwrap();
        for (lock, run, finishing) in [("a-1", "run-1", false), ("a-2", "run-2", true)] {
            let folder = state.path().join("locks").join(lock);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("pid"), "123\n").unwrap();
            fs::write(folder.join("run_id"), run).unwrap();
            if finishing {
                fs::write(folder.join(FINISHING), "").unwrap();
            }
        }
        assert_eq!(held_locks(state.path()), [(123, "run-1".to_string())]);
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
            "docker: Error response from daemon: Conflict. The container name \"/wooper-postgres\" is already in use.\n",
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
    fn a_fetch_of_a_branch_or_commit_github_no_longer_has_names_what_is_gone() {
        assert_eq!(
            failure_cause(
                "fetch",
                "fatal: couldn't find remote ref feature/ledger-overview\n"
            ),
            cause("base_branch_gone")
        );
        assert_eq!(
            failure_cause(
                "fetch",
                "fatal: remote error: upload-pack: not our ref 2717784056394487c522fdabf31e2a5d4141ce73\n"
            ),
            cause("commit_gone")
        );
        assert_eq!(cause("base_branch_gone")["scope"], "pr");
    }

    #[test]
    fn any_other_fetch_failure_is_unknown() {
        let output = "fatal: unable to access 'https://github.com/example-org/example-repo.git/': Could not resolve host: github.com\n";
        assert_eq!(failure_cause("fetch", output), cause("unknown"));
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
                {"id": "base_branch_gone", "summary": "The PR's base branch is gone from GitHub", "scope": "pr"},
                {"id": "commit_gone", "summary": "A commit of the PR is gone from GitHub", "scope": "pr"},
                {"id": "repo_not_configured", "summary": "Wooper isn't set up for this repo", "scope": "pr"},
                {"id": "agent_no_findings", "summary": "The review agent left no usable findings", "scope": "pr"},
                {"id": "time_limit", "summary": "The review ran past its time limit", "scope": "pr"},
                {"id": "stopped_by_user", "summary": "You stopped the review", "scope": "pr"},
                {"id": "unknown", "summary": "The review stopped unexpectedly", "scope": "pr"},
                {"id": "provider_full", "summary": "The provider has no room", "scope": "pr"},
                {"id": "no_github_login", "summary": "Set your GitHub login in Settings", "scope": "all"},
            ])
        );
    }

    fn skipped(started: i64) -> Value {
        json!({"started_at": started, "ended_at": null, "result": "skipped", "selected": 0,
               "reason": "Wooper is paused"})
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
        // wooper run adds a round it skips while a round run by hand ends.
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
            "hold": null, "removed_by_user": false});
        for (k, v) in fields.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    }

    fn v2(reviews: Vec<Value>, fields: Value) -> Object {
        let mut status = json!({"blocked": null, "last_round": null, "round": {"running": false, "reviewing": []},
            "paused": false, "next_round": null});
        for (k, v) in fields.as_object().unwrap() {
            status[k] = v.clone();
        }
        let reviews: Vec<Object> = reviews
            .into_iter()
            .map(|r| r.as_object().unwrap().clone())
            .collect();
        status_v2(status.as_object().unwrap(), &reviews, &[], &v2_now())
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
            // A review of a PR the user parked is parked, even one that failed.
            (
                json!({"hold": "parked", "needs_you": false}),
                "parked",
                "idle",
            ),
            (
                with_fields(
                    failed.clone(),
                    json!({"hold": "parked", "needs_you": false}),
                ),
                "parked",
                "idle",
            ),
            // A review of a PR GitHub merged is done, even one that failed.
            (
                with_fields(
                    failed.clone(),
                    json!({"pr_state": "merged", "needs_you": false}),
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
            // A review the agent declined waits on no one, until the user parks or submits it.
            (
                json!({"skipped": true, "needs_you": false}),
                "not-reviewed",
                "idle",
            ),
            (
                json!({"skipped": true, "needs_you": false, "hold": "parked"}),
                "parked",
                "idle",
            ),
            // park stopped the review.
            (
                with_fields(running.clone(), json!({"hold": "parked"})),
                "parked",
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
    fn a_review_that_runs_offers_only_park_which_stops_it() {
        let running =
            json!({"outcome": "running", "verdict": null, "needs_you": false, "ended_at": null});
        for (fields, actions) in [
            (running.clone(), json!(["park"])),
            (json!({}), json!(["rerun", "park", "done", "remove"])),
            // Review anyway takes Rerun's place for a review the agent declined.
            (
                json!({"skipped": true, "needs_you": false}),
                json!(["review-anyway", "park", "done", "remove"]),
            ),
            (
                json!({"hold": "parked", "needs_you": false}),
                json!(["rerun", "done", "remove"]),
            ),
            // Done, it has no Mark done.
            (
                json!({"hold": "done", "needs_you": false}),
                json!(["rerun", "park", "remove"]),
            ),
            (
                with_fields(running.clone(), json!({"hold": "parked"})),
                json!([]),
            ),
            (
                json!({"submitted": {"event": "COMMENT", "at": "x"}, "needs_you": false}),
                json!(["rerun", "remove"]),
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
        let starts = |start: &str, ahead: usize| {
            json!({"rerun_start": start, "rerun_ahead": ahead,
                   "rerun_words": start_words("Rerun", start, ahead, None)})
        };
        for (fields, group, dot, detail) in [
            (
                with_fields(failed.clone(), starts("starting", 0)),
                "reviewing",
                "running",
                "example-repo#12 · @alice · Rerun starting…",
            ),
            (
                with_fields(failed.clone(), starts("waits", 2)),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · 2 ahead",
            ),
            (
                with_fields(failed.clone(), starts("waits", 0)),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · starts next",
            ),
            (
                with_fields(failed.clone(), starts("paused", 0)),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · Wooper is paused",
            ),
            (
                with_fields(failed.clone(), starts("stopped", 0)),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · Wooper isn't running",
            ),
            // The commits since the review need no word, since the rerun reviews them.
            (
                with_fields(
                    failed.clone(),
                    with_fields(
                        starts("paused", 0),
                        json!({"pr_state": "open", "pr_head_sha": "h2", "new_commits": 2}),
                    ),
                ),
                "reviewing",
                "idle",
                "example-repo#12 · @alice · Rerun queued · Wooper is paused",
            ),
            // Without a queued rerun it waits with the others the setup script stopped.
            (
                with_fields(failed.clone(), json!({"rerun_queued_at": null})),
                "waiting",
                "error",
                "example-repo#12 · @alice · The repo's setup script failed",
            ),
            // A park after the rerun holds it back.
            (
                with_fields(failed.clone(), json!({"hold": "parked"})),
                "parked",
                "idle",
                "example-repo#12 · @alice · parked",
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
        let done = v2_review(1, 1, json!({"hold": "parked", "needs_you": false}));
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
    fn the_settings_stop_every_review_without_a_login_or_the_review_ais_model() {
        let values = |v: Value| v.as_object().unwrap().clone();
        let model = |ai: &str| json!({"id": "no_review_model", "summary": format!("Choose a review model for {ai} in Settings"), "scope": "all"});
        assert_eq!(
            unset(&values(json!({}))),
            [cause("no_github_login"), model("Claude Code")]
        );
        let login = json!({"user": {"github_login": "sam-example"}});
        assert_eq!(
            unset(&values(with_fields(login.clone(), json!({"ai": "devin"})))),
            [model("Devin")]
        );
        // The AI reviews run on is the one that needs it; Codex runs on its own default.
        let devin_has = json!({"ai": "devin", "agents": {"devin": {"review_model": "m"}}});
        assert!(unset(&values(with_fields(login.clone(), devin_has))).is_empty());
        let codex = json!({"jobs": {"review": "codex"}, "agents": {"claude": {}}});
        assert!(unset(&values(with_fields(login, codex))).is_empty());
    }

    #[test]
    fn blockers_list_what_the_settings_lack_first_opening_settings_and_drop_what_they_no_longer_lack()
     {
        let model = no_review_model(crate::agent::Agent::Claude);
        let waited = |fields: Value| {
            vec![v2_review(
                5,
                1,
                with_fields(json!({"outcome": "waiting", "needs_you": false}), fields),
            )]
        };
        let unset = [cause("no_github_login"), model.clone()];
        let status = json!({"blocked": with_fields(unset[0].clone(), json!({"since": null, "waiting": 1})),
            "last_round": null, "round": {"running": false, "reviewing": []}, "paused": false,
            "next_round": null});
        let reviews: Vec<Object> = waited(json!({"cause": model}))
            .into_iter()
            .map(|r| r.as_object().unwrap().clone())
            .collect();
        let status = status_v2(status.as_object().unwrap(), &reviews, &unset, &v2_now());
        let got: Vec<Value> = status["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| json!([b["id"], b["title"], b["route"], b["action"]]))
            .collect();
        assert_eq!(
            got,
            [
                json!([
                    "no_github_login",
                    "Set your GitHub login in Settings",
                    "/settings",
                    null
                ]),
                json!([
                    "no_review_model",
                    "Choose a review model for Claude Code in Settings",
                    "/settings",
                    null
                ]),
            ]
        );
        // Once Settings set it, the review that waited at it blocks nothing.
        let reviews: Vec<Object> = waited(json!({"cause": model}))
            .into_iter()
            .map(|r| r.as_object().unwrap().clone())
            .collect();
        assert_eq!(read_blocked(&reviews, &[]), Value::Null);
        assert_eq!(
            v2(waited(json!({"cause": model})), json!({}))["blockers"],
            json!([])
        );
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
    fn the_agent_row_says_what_wooper_does_as_prompting_time_worded_it_before_format_2() {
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
