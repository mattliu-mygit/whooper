//! whooper review: reviews one work item with a run of the agent the config's [jobs] review names, and
//! prints the run's directory, <state>/runs/<run-id>/, as soon as it makes it:
//!
//!   whooper review <work-item.json> [--as-of <ISO 8601 time with a zone>]
//!
//! The PR's repo must have a table in the config. Before the run starts, the review fetches with the
//! user's login everything the run reads: the head and merge-base commits, checked out as the worktrees
//! head/ and base/ of a checkout folder the review holds alone and later reviews reuse
//! (src/checkouts.rs), which run.json records as worktrees, and the PR's conversation as github.json,
//! which with --as-of holds only what people could read before that time, for replaying a past review,
//! and for the page the PR's labels, branches, reviewers, and CI checks as they are now
//! (src/details.rs).
//! The diff between the two commits stays as diff.patch, a plain patch whatever the user's git config
//! says. Then the repo's setup script, if the config names one, prepares anything else the run
//! needs, the connections step starts beside the rest, and the test-gaps step, beside the run, saves
//! test_gaps.json, which the run reads once it is there (start_test_gaps). The
//! setup and teardown scripts, the steps, and the run get only the agents' read-only GitHub token, or
//! none, never the user's login (agent::github::seal), and the run's agent denies the Slack writes. Its
//! findings.json must fit schemas/findings.json, but for its dropped list, whose candidates that don't
//! fit are skipped one by one (submit::dropped_comments), and a run that passes [review] timeout_minutes is
//! stopped. Once the run ends: its overview is checked (overview.json, or overview.invalid.json with
//! why when Whooper drops all of it), the review waits for the connections step, and the examples and mutation steps run. Whatever
//! each step finds, and even if it fails, the review goes on as it would without its file.
//! When an earlier review of the PR holds drafts the user changed and did not submit, the review
//! carries them in: the prompt lists them, and once the run ends their text, placed where the agent's
//! findings.json says or moved by line, starts the new review's drafts (src/carried.rs).
//! A review that ends with findings that fit marks its <state>/prs record done, or stale when the PR's
//! head moved during the review, which also puts the PR on the recheck list.
//!
//! While it runs, the review holds the PR's lock, <state>/locks/<owner>-<repo>-<pr>/, with its process
//! ID in pid, the run ID in run_id, and in work/ the files it makes for itself, such as the list of
//! changed files the setup and teardown scripts get. A review whose fetch, preparation, or setup
//! fails while GitHub says the PR is merged or closed ends as not reviewed (NOT_REVIEWED), with no
//! failure, and exits 0. On exit, any other run that did not finish first counts as
//! a failure in its record and leaves why as failure.txt, with the cause in failure.json, and its work
//! item goes on the recheck list unless the list holds the PR or the user skipped the review, so later
//! rounds retry it until a review at its head is done or has failed 3 times there; one whose provider
//! had no room (env_place::QUOTA) counts no failure and waits instead, with waiting.json; then the
//! repo's teardown script runs (the run directory keeps what the setup and teardown scripts print as
//! setup.log and teardown.log), the worktrees are put back as committed for the next review, and the
//! lock, with work/, goes away. A review killed before then, as when its round stops and the review has
//! not ended 4 seconds later, leaves its lock, which the next review of the PR takes over and deletes;
//! its checkout folder, which the next review to take it cleans; and its tmp/ and other scratch folders
//! and refs, which the next round, or whooper run as it starts, removes (src/clean.rs).
//!
//! While it runs, a watchdog (src/watch.rs) keeps progress.json in the run directory: the step the
//! review is at, the command that step waits on, and its last activity. A step with no activity for
//! [review] stall_minutes is marked stalled, with one notification; an agent that stalled waiting on
//! the model, or whose CLI gave up on the connection, starts again from its prompt once the Mac is
//! online, at most twice, within the review's time limit. whooper stop stops a review, which then
//! fails as stopped by the user and is not retried on its own.
//!
//! With [review] sessions above 1, the agent runs that many sessions at once, each in its own folder of
//! the run directory and its own checkout folder, with the setup script run for each, and their findings
//! merge in code, a check session settling each disputed one (src/sessions.rs); the review is still one
//! of the reviews a round runs at once.
//!
//! Reviews of different PRs run side by side, as whooper round runs up to [review] local_parallel at
//! once, or provider_parallel on a provider: each has its own run directory, checkout folder, lock,
//! and environment for its setup script. They take turns at the repo's clone for the fetch and
//! checkouts and for cleaning them, and at most LANGUAGE_SERVERS run the connections step at a time.

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::activity::{Activity, Follow};
use crate::config::{self, Whooper};
use crate::fsx::{self, Exit, Object, Result, read_object, str_of};
use crate::proc::{self, Ended};
use crate::status::{NOT_REVIEWED, PROGRESS, STOPPED_BY_USER, failure_cause};
use crate::work::{list_failed, mark_new_commits, write_record};
use crate::{agent, checkouts, lock, prompt};
use eevee_os::signals;
use eevee_os::spawn::Spawn;

pub mod env_place;
pub mod env_step;
pub mod go_lock;

/// The steps whose names the steps that run the PR's code run under, which on a provider run in
/// environments of their own (src/review/env_step.rs), as the connections step does.
const PR_CODE_STEPS: [&str; 3] = ["test-gaps", "mutation", "examples"];
/// How long the agent on a provider waits for the test-gaps step beside it to hold the sandbox's
/// Go lock (env_step::hold_go) before it starts anyway.
const GO_LOCK_WAIT: Duration = Duration::from_secs(30);

/// How many reviews run the connections step, with its language servers, at once.
const LANGUAGE_SERVERS: usize = 2;

/// How many of a failed setup script's last lines of output failure.txt and failure.json keep.
const TAIL_LINES: usize = 20;

/// run.json's seconds from the review's ask (crate::work::ASKED_AT) to its start.
pub const WAIT_SECONDS: &str = "wait_seconds";

/// run.json's record of the environment file the review wrote for its repo (src/env_init.rs): the
/// note its page shows, and the file.
pub const GENERATED: &str = "environment_generated";

/// How long a review that is done waits for the clone's lock to clean its worktrees before it cleans
/// them without it. A review's fetch and checkouts hold the lock for seconds to a minute or two.
const CLEANUP_LOCK_WAIT: Duration = Duration::from_secs(5 * 60);

/// How long the run that decides which nearby comments of the sessions are the same may take
/// (judge_near_pairs): one short answer on a cheap model.
const JUDGE_LIMIT: Duration = Duration::from_secs(3 * 60);

/// How long a check of a disputed finding runs at most (check_dispute). The checks run in the sessions'
/// worktrees, one a session at once (examples_and_checks); when reviews often have more disputes than
/// sessions, give the extra checks checkout folders of their own.
const CHECK_LIMIT: Duration = Duration::from_secs(10 * 60);

/// The last n lines of text, without the blank lines it ends with.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The file in a failed review's run directory that keeps everything whooper-review printed on its
/// error output, which whooper-round saves once the review ended (keep_error_output).
pub const ERROR_LOG: &str = "whooper-review.log";

/// Saves err, all a failed review printed on its error output, as ERROR_LOG in run, and when the
/// review's failure.json names no log of its own, as for a command that failed without a reason of
/// its own, points failure.json and failure.txt at it with its last TAIL_LINES lines, as for a failed
/// setup script, so the review's page shows them.
pub fn keep_error_output(run: &Path, err: &str) {
    let log = run.join(ERROR_LOG);
    if err.trim().is_empty() || !run.is_dir() || fs::write(&log, err).is_err() {
        return;
    }
    let Some(mut cause) = read_object(&run.join("failure.json")) else {
        return;
    };
    if cause.contains_key("log") {
        return;
    }
    let lines = tail(err, TAIL_LINES);
    cause.insert("log".into(), json!(ERROR_LOG));
    cause.insert("detail".into(), json!(lines));
    let _ = eevee_os::fs::write_atomic(
        &run.join("failure.json"),
        Value::Object(cause).to_string().as_bytes(),
        0o600,
    );
    if let Some(reason) = fsx::read_text(&run.join("failure.txt")) {
        let _ = fs::write(
            run.join("failure.txt"),
            format!(
                "{}\n\nThe last lines of {}, which holds all it printed:\n{lines}\n",
                reason.trim_end(),
                log.display()
            ),
        );
    }
}

/// What failure.txt says when the review stops at a command that failed, without its own reason.
const UNEXPECTED: &str =
    "the review stopped at an unexpected error; see whooper-review's error output";

/// Why the fetch of the PR's commits failed, from what git printed, for failure.txt: base, the branch
/// or commit the review diffs against, is gone from GitHub, as after its PR merged and GitHub deleted
/// the branch; a commit the review fetches is gone, as after a force push; or git's own reason.
fn fetch_failure(printed: &str, base: &str) -> String {
    if printed.contains("couldn't find remote ref") {
        format!(
            "GitHub has no branch {base} any more, the PR's base, so the review couldn't fetch it; the PR may have merged, or its base branch was deleted"
        )
    } else if printed.contains("not our ref") {
        "GitHub no longer has a commit the review fetches, as after a force push".into()
    } else {
        "the fetch of the PR's commits from GitHub failed".into()
    }
}

/// The run's temporary folder, in the run directory, which the run and the steps get as TMPDIR.
fn scratch(run: &Path) -> (String, String) {
    ("TMPDIR".into(), run.join("tmp").display().to_string())
}

/// This process's error output, for a child's output.
pub fn to_stderr() -> Stdio {
    std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::inherit())
}

/// The arguments that print diff.patch, a plain patch as git's defaults print it whatever the user's
/// git config says: no external diff tool, textconv filter, or color; a/ and b/ before the paths and a
/// submodule's commit lines; hunks of 3 unchanged lines around each change and a new one wherever more
/// than 6 separate two changes, by myers with the indent heuristic, and a blank context line printed
/// with its leading space; renames among at most 1,000 files but not copies, and no order file; quoted
/// unusual paths, each file up to 512 MiB compared as text, and only the repo's .gitattributes; each
/// changed submodule shown; and object names of 12 digits. It runs in the head worktree, so git applies
/// the .gitattributes it finds there.
pub const PLAIN_DIFF: [&str; 24] = [
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "core.quotePath=true",
    "-c",
    "core.bigFileThreshold=512m",
    "-c",
    "core.attributesFile=/dev/null",
    "-c",
    "diff.ignoreSubmodules=none",
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
    "--unified=3",
    "--inter-hunk-context=0",
    "--diff-algorithm=myers",
    "--indent-heuristic",
    "--find-renames",
    "-l1000",
    "-O/dev/null",
];

/// A git command in folder.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(folder);
    command
}

/// Runs command, with its error output passed on, and returns what it printed, or the unexpected
/// failure with its exit code.
fn checked(command: &mut Command) -> Result<String> {
    command.stdin(Stdio::null()).stderr(to_stderr());
    let out = command.output_locked()?;
    proc::check()?;
    if !out.status.success() {
        return Err(Exit::new(proc::code(out.status), ""));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The files the PR changes, one path a line, as the setup and teardown scripts get them in
/// WHOOPER_CHANGED: git diff --name-only between merge_base and head in core, the repo's clone, with
/// those of diff.patch's settings that change which files git lists.
pub fn changed_files(core: &Path, merge_base: &str, head: &str) -> Result<String> {
    checked(
        git(core)
            .args([
                "-c",
                "core.quotePath=true",
                "-c",
                "diff.ignoreSubmodules=none",
                "diff",
                "--name-only",
                "--find-renames",
                "-l1000",
                "-O/dev/null",
            ])
            .args([merge_base, head]),
    )
}

/// A content hash of every skill folder's files by relative path and content, so a finding traces to the
/// skill text behind it. The same files give the same value wherever they sit.
pub fn skill_hashes(skills: &Path) -> Result<Object> {
    use sha2::{Digest, Sha256};
    fn walk(folder: &Path, top: &Path, hash: &mut Sha256) -> std::io::Result<()> {
        let mut files = vec![];
        let mut folders = vec![];
        for entry in fsx::entries(folder) {
            let meta = fs::symlink_metadata(&entry)?;
            if meta.is_dir() {
                folders.push(entry);
            } else if meta.file_type().is_symlink() && entry.is_dir() {
                // os.walk lists a link to a folder among the folders and does not follow it.
            } else {
                files.push(entry);
            }
        }
        for file in files {
            let relative = file
                .strip_prefix(top)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            hash.update(relative.as_bytes());
            hash.update(b"\0");
            hash.update(hex(&Sha256::digest(fs::read(&file)?)).as_bytes());
        }
        for sub in folders {
            walk(&sub, top, hash)?;
        }
        Ok(())
    }
    let mut hashes = Object::new();
    for skill in fsx::entries(skills) {
        if !skill.is_dir() {
            continue;
        }
        let mut hash = Sha256::new();
        walk(&skill, &skill, &mut hash)?;
        hashes.insert(fsx::name_of(&skill), json!(hex(&hash.finalize())));
    }
    Ok(hashes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn author_login(actor: &Value) -> Value {
    match actor["login"].as_str() {
        Some(login) if actor.is_object() => json!(login),
        _ => json!("ghost"),
    }
}

/// A review run's github.json: the PR's text, its submitted reviews with their comments, and its
/// conversation comments. With as_of, a replay sees only what people could read before that time:
/// reviews submitted before it, comments created and last edited before it, and the body as it read
/// then. A review's comments go with their review, because GitHub dates a comment from when it was
/// drafted in a pending review. GitHub keeps no title history, so the title is today's.
pub fn conversation(pr: &Value, as_of: Option<&str>) -> std::result::Result<Value, String> {
    let cutoff = as_of.and_then(fsx::parse_time);
    let readable = |time: &Value| match (cutoff, time.as_str().and_then(fsx::parse_time)) {
        (None, _) => true,
        (Some(cut), Some(t)) => t < cut,
        (Some(_), None) => false,
    };
    let nodes = crate::poll::nodes;
    let mut body = pr["body"].clone();
    if cutoff.is_some() && pr["userContentEdits"]["totalCount"].as_u64().unwrap_or(0) > 0 {
        let versions: Vec<Value> = nodes(&pr["userContentEdits"])?
            .into_iter()
            .filter(|v| readable(&v["editedAt"]))
            .collect();
        body = versions
            .iter()
            .max_by_key(|v| v["editedAt"].as_str().and_then(fsx::parse_time))
            .map(|v| v["diff"].clone())
            .unwrap_or(Value::Null);
    }
    let mut reviews = vec![];
    for r in nodes(&pr["reviews"])? {
        if r["state"] == "PENDING" || !readable(&r["submittedAt"]) {
            continue;
        }
        let mut comments = vec![];
        for c in nodes(&r["comments"])? {
            let edited = if c["lastEditedAt"].is_null() {
                &c["createdAt"]
            } else {
                &c["lastEditedAt"]
            };
            if !readable(edited) {
                continue;
            }
            comments.push(json!({
                "id": c["databaseId"],
                "url": c["url"],
                "reply_to": if c["replyTo"].is_null() { Value::Null } else { c["replyTo"]["databaseId"].clone() },
                "author": author_login(&c["author"]),
                "created_at": c["createdAt"],
                "path": c["path"],
                "line": c["originalLine"],
                "start_line": c["originalStartLine"],
                "commit": c["originalCommit"]["oid"],
                "diff_hunk": c["diffHunk"],
                "body": c["body"],
            }));
        }
        reviews.push(json!({
            "id": r["databaseId"],
            "author": author_login(&r["author"]),
            "state": r["state"],
            "submitted_at": r["submittedAt"],
            "commit": r["commit"]["oid"],
            "body": r["body"],
            "comments": comments,
        }));
    }
    let mut comments = vec![];
    for c in nodes(&pr["comments"])? {
        let edited = if c["lastEditedAt"].is_null() {
            &c["createdAt"]
        } else {
            &c["lastEditedAt"]
        };
        if readable(edited) {
            // A bot's comment says so (bot), so a follow-up can leave it out of the replies it checks.
            comments.push(json!({"id": c["databaseId"], "url": c["url"], "author": author_login(&c["author"]),
                                 "bot": c["author"]["__typename"] == "Bot", "created_at": c["createdAt"], "body": c["body"]}));
        }
    }
    // Whether each review thread is resolved on GitHub, and outdated, by its first comment's ID: today's
    // state even in a replay, since GitHub keeps no history of it. A follow-up shows it with each of
    // the user's comments, and its node ID, which whooper submit resolves a retracted comment's thread
    // by. The first 100 threads; one past them reads as unknown.
    let threads: Vec<Value> = pr["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let first = t["comments"]["nodes"][0]["databaseId"].as_i64()?;
            Some(
                json!({"comment": first, "resolved": t["isResolved"], "outdated": t["isOutdated"], "id": t["id"]}),
            )
        })
        .collect();
    Ok(json!({
        "pr": {"url": pr["url"], "number": pr["number"], "title": pr["title"], "author": author_login(&pr["author"]), "body": body},
        "as_of": match cutoff {
            Some(t) => json!(python_iso(as_of.unwrap(), t)),
            None => Value::Null,
        },
        "reviews": reviews,
        "comments": comments,
        "threads": threads,
    }))
}

/// as_of as Python's isoformat writes the time it parsed: with its own offset, and +00:00 for Z.
fn python_iso(text: &str, _: jiff::Timestamp) -> String {
    if let Some(stripped) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return format!("{stripped}+00:00");
    }
    text.to_string()
}

/// Moves an overview the run wrote inside findings.json, which the schema has no room for, to
/// overview.json, unless the run wrote that file too, and then moves an overview.json that Whooper
/// drops whole, as one that cannot be read, is not JSON, or lacks a top-level field, aside to
/// overview.invalid.json, with why there and on the error output (diff::check_overview). An overview
/// Whooper keeps stays as the run wrote it; each read leaves out or trims its bad parts again.
fn check_overview(run: &Path) -> Result<()> {
    let path = run.join("findings.json");
    if let Some(mut findings) = read_object(&path)
        && let Some(stray) = findings.remove("overview")
    {
        // findings.json keeps the time the run wrote it, which whooper status gives as the review's end.
        let written = fs::metadata(&path)?.modified()?;
        eevee_os::fs::write_atomic(
            &path,
            fsx::pretty(&Value::Object(findings)).as_bytes(),
            0o600,
        )?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(written)?;
        match eevee_os::fs::write_new(
            &run.join("overview.json"),
            fsx::pretty(&stray).as_bytes(),
            0o600,
        ) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => eprintln!(
                "whooper-review: discarded the overview in the run's findings.json, since the run also wrote overview.json"
            ),
            Err(e) => return Err(e.into()),
            Ok(()) => eprintln!(
                "whooper-review: moved the overview in the run's findings.json to overview.json"
            ),
        }
    }
    if !run.join("overview.json").exists() {
        return Ok(());
    }
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    match crate::diff::read_overview(run, &patch) {
        crate::diff::Overview::Dropped { reason, written } => {
            eevee_os::fs::write_atomic(
                &run.join("overview.invalid.json"),
                fsx::pretty(&json!({"reason": reason, "overview": written})).as_bytes(),
                0o600,
            )?;
            fs::remove_file(run.join("overview.json"))?;
            eprintln!("whooper-review: dropped the run's overview: {reason}");
        }
        crate::diff::Overview::Kept { problems, .. } if !problems.is_empty() => eprintln!(
            "whooper-review: kept the run's overview but left out or trimmed {}, which whooper show lists as overview_problems",
            fsx::plural(problems.len(), "part", "parts")
        ),
        _ => {}
    }
    Ok(())
}

/// Saves places.patch beside a kept overview.json: the diff of the files its places name, with 6
/// unchanged lines around each change where diff.patch has 3, so the page can show each place's lines
/// with 3 lines around them after the worktrees go. Every line of a hunk of diff.patch is within 3
/// lines of a change, so each place's lines, which lie inside one such hunk, and the 3 around them
/// are inside this diff's hunks.
fn save_places_patch(run: &Path, head: &Path, merge_base: &str, head_sha: &str) -> Result<()> {
    let Some(overview) = read_object(&run.join("overview.json")) else {
        return Ok(());
    };
    let paths: std::collections::HashSet<String> = overview
        .get("places")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|place| place["path"].as_str().map(String::from))
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    let patch = checked(git(head).args(PLAIN_DIFF).args([
        "--unified=6",
        "--abbrev=12",
        merge_base,
        head_sha,
    ]))?;
    fs::write(
        run.join("places.patch"),
        crate::diff::files_named(&patch, &paths),
    )?;
    Ok(())
}

/// Reads KEY=value lines a setup script appended to WHOOPER_SETUP_ENV, as a shell's source would set
/// them: a value in single or double quotes loses its quotes.
fn setup_env(text: &str) -> Vec<(String, String)> {
    let mut vars = vec![];
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let unquoted = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        vars.push((key.trim().to_string(), unquoted.to_string()));
    }
    vars
}

/// The review's progress, which its cleanup reads.
struct Review {
    whooper: Whooper,
    item: Object,
    item_path: PathBuf,
    repo: config::Repo,
    run_id: String,
    run: PathBuf,
    /// The PR's lock folder, <state>/locks/<repo>-<pr>, and the lock itself while the review holds
    /// it (eevee_os::run_lock), which goes as the review ends.
    lock: PathBuf,
    held: Option<eevee_os::run_lock::RunLock>,
    /// The lock's work/ folder, which holds the files the review makes for itself.
    work: PathBuf,
    /// Whether the run directory exists, so a stop saves its reason there.
    has_run: bool,
    /// The step the review is at, for failure.json's cause, and the file holding its error output.
    step: String,
    step_log: Option<PathBuf>,
    /// For a failed setup script, its log's file name in the run directory and the log's last lines,
    /// which failure.txt and failure.json keep.
    failure_detail: Option<(String, String)>,
    /// The environment of the setup and teardown scripts, the steps, and the run, once set.
    env: Vec<(String, String)>,
    /// The connections step while it runs beside the test-gaps step and the run.
    beside: Option<Beside>,
    /// The test-gaps step while it runs beside the run (start_test_gaps), and the flag that tells it
    /// the agent ended, after which it puts its file in no agent's run directory.
    gaps: Option<(Beside, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// The checkout folder the review holds, once it took one (src/checkouts.rs).
    slot: Option<checkouts::Slot>,
    /// The user's drafts from the PR's previous review that the review carries in (src/carried.rs).
    carry: Option<crate::carried::Carry>,
    /// The watchdog, once the run directory exists, which keeps progress.json (src/watch.rs).
    watch: Option<crate::watch::Watch>,
    /// The writer of the review's steps and their lines, activity.jsonl, once the run directory
    /// exists (src/activity.rs).
    activity: Option<std::sync::Arc<Activity>>,
    /// What the review's own look at GitHub after a failed fetch found of the PR's state: merged or
    /// closed, or None while open or when the look failed; unset until it looks (look_again).
    looked: Option<Option<String>>,
    /// The checkout folders of the review's sessions beyond the first (src/sessions.rs).
    extras: Vec<Extra>,
    /// For a review of local work (whooper review-local-work), what stands in for the PR.
    local: Option<Local>,
    /// For a reply check, the earlier run whose review of this same head stands (reply_check_of).
    reply_check: Option<ReplyCheck>,
    /// The provider the review's agent steps run on, when eevee's config names one
    /// (src/review/env_place.rs).
    place: Option<env_place::Place>,
    /// The environment file the review on a provider set up by while it still says Whooper wrote it
    /// (src/environment_file.rs), which a failed setup names.
    generated_file: Option<PathBuf>,
    /// Whether the repo's setup script ran for the first session, on this Mac.
    set_up: bool,
    /// Whether the review wrote its PR's record done, so its findings are final.
    done: bool,
    /// Whether the review handed its checkout to its fix conversation (start_fixes), so the
    /// checkout's worktrees and the first session's services are no longer the review's.
    handed_over: bool,
}

/// For a reply check of earlier's head, which reviews no new code and so reports no findings of its
/// own: run's findings.json keeps none of the agent's findings or left-out candidates, and holds
/// earlier's, with earlier's drafts.json, the same head's lines, while the user has not posted earlier,
/// as a follow-up they read and left, so the reply check shows what earlier did. A posted earlier's
/// findings are threads on GitHub now, which the reply check judges as items.
fn keep_unposted(check: &ReplyCheck, run: &Path) -> Result<()> {
    let (earlier, posted) = (&check.earlier, check.posted);
    let Some(mut written) = fsx::read_json(&run.join("findings.json")) else {
        return Ok(());
    };
    let before = match posted {
        true => Value::Null,
        false => fsx::read_json(&earlier.join("findings.json")).unwrap_or_default(),
    };
    for key in ["findings", "dropped"] {
        written[key] = json!(before[key].as_array().cloned().unwrap_or_default());
    }
    fs::write(run.join("findings.json"), fsx::pretty(&written))?;
    if !posted && earlier.join("drafts.json").is_file() && !run.join("drafts.json").exists() {
        fs::copy(earlier.join("drafts.json"), run.join("drafts.json"))?;
    }
    Ok(())
}

/// What a reply check starts from: the earlier run whose review of the same head stands, and whether
/// the user posted it, so its findings are threads now.
struct ReplyCheck {
    earlier: PathBuf,
    posted: bool,
}

/// The earlier run a follow-up queued only by new replies starts from, when it read the same head:
/// a reply check, which judges the replies without running the setup script or the steps or reviewing
/// the PR again, and keeps that run's walkthrough, and its findings and drafts while the user has not
/// posted it. None for any other review, as one whose earlier run a rebase carried to this head.
fn reply_check_of(state: &Path, item: &Object) -> Option<ReplyCheck> {
    if str_of(item, "kind") != Some(crate::follow_up::KIND) {
        return None;
    }
    let follow = item.get("follow_up")?;
    follow["new_replies"].as_u64().filter(|n| *n > 0)?;
    let run = state.join("runs").join(follow["since_run"].as_str()?);
    let ran = read_object(&run.join("run.json"))?;
    let head = str_of(item, "head_sha")?;
    let posted = follow["run_id"].as_str() == Some(fsx::name_of(&run).as_str());
    (str_of(&ran, "head_sha") == Some(head)
        && follow["since_head"].as_str() == Some(head)
        && run.join("overview.json").is_file())
    .then_some(ReplyCheck {
        earlier: run,
        posted,
    })
}

/// What a review of local work (src/local.rs) has instead of a PR: the checkout it fetches the work
/// from, its branch, the commits the work adds, and the steps it leaves out.
struct Local {
    path: PathBuf,
    branch: String,
    snapshot: bool,
    skip: Vec<String>,
}

impl Local {
    /// The local work the item names in its local table, or None for a PR's review.
    fn of(item: &Object) -> Option<Local> {
        let local = item.get("local")?.as_object()?;
        Some(Local {
            path: PathBuf::from(str_of(local, "path")?),
            branch: str_of(local, "branch").unwrap_or("HEAD").to_string(),
            snapshot: local.get("snapshot") == Some(&json!(true)),
            skip: local
                .get("skip")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    fn skips(&self, step: &str) -> bool {
        self.skip.iter().any(|s| s == step)
    }
}

/// The part of a local review's lock name after its repo: local-<branch>-<hash of the checkout's path
/// and the branch>, so a review waits only for another of the same checkout's branch. The branch in the name is for reading; the
/// hash tells apart checkouts on one branch and branches the name writes alike, such as feat/a and
/// feat-a.
fn local_lock(path: &Path, branch: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{}\0{branch}", path.display()).as_bytes());
    let hash: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("local-{}-{hash}", branch.replace(['/', '.'], "-"))
}

/// The ref namespace that keeps a local review's commits in the clone after the review, since only
/// the user's checkout has them and the asks about the review check them out.
pub const LOCAL_REFS: &str = "refs/whooper-local";

/// A session of the review agent beyond the first: its number, its checkout folder, the environment
/// its setup script got, which its teardown script gets too, and its own work folder.
struct Extra {
    n: usize,
    slot: checkouts::Slot,
    env: Vec<(String, String)>,
    work: PathBuf,
}

/// Where one session of the review agent runs: its number, its folder (the run directory for a review
/// with one session), its worktrees, its work folder, its environment, and what its setup script
/// printed for the prompt.
struct Seat {
    n: usize,
    folder: PathBuf,
    head: PathBuf,
    base: PathBuf,
    work: PathBuf,
    env: Vec<(String, String)>,
    setup: String,
}

/// The environment of a session's setup and teardown scripts, steps, and agent: its run ID, folder,
/// and worktrees, the file listing the PR's changed files, the file in work the setup script adds
/// variables to, and the reviews' own Go build cache, which rounds trim (src/clean.rs).
fn script_env(
    run_id: &str,
    folder: &Path,
    head: &Path,
    base: &Path,
    work: &Path,
    changed: &Path,
    go_cache: &Path,
) -> Result<Vec<(String, String)>> {
    fs::write(work.join("setup.env"), "")?;
    let shown = |p: &Path| p.display().to_string();
    Ok(vec![
        ("WHOOPER_RUN_ID".into(), run_id.into()),
        ("WHOOPER_RUN".into(), shown(folder)),
        ("WHOOPER_HEAD".into(), shown(head)),
        ("WHOOPER_BASE".into(), shown(base)),
        ("WHOOPER_CHANGED".into(), shown(changed)),
        ("WHOOPER_SETUP_ENV".into(), shown(&work.join("setup.env"))),
        ("GOCACHE".into(), shown(go_cache)),
    ])
}

/// Runs the review agent of seat until it ends or deadline passes. The time limit holds for the
/// agent's runs together: one watch stopped as stalled, or whose CLI gave up reaching the model,
/// starts again from its prompt with the time left once the Mac is online (src/watch.rs). A review's
/// agent writes findings.json and overview.json only at its end, so the files a cut run left go first,
/// and overview, a reply check's start (Review::start_overview), is written again. On a provider,
/// place is the environment each run of the agent gets (src/review/env_place.rs).
#[allow(clippy::too_many_arguments)]
fn run_agent(
    whooper: &Whooper,
    agent_name: &str,
    seat: &Seat,
    watch: Option<&crate::watch::Watch>,
    deadline: std::time::Instant,
    overview: Option<&str>,
    approvals: &crate::answer::Place,
    place: Option<&env_place::Step>,
    activity: Option<(&std::sync::Arc<Activity>, &str)>,
) -> Result<Ended> {
    let folder = &seat.folder;
    // Each tool call of the agent is a line of the agent step, which a session's starts with prefix.
    let _follow = activity.map(|(activity, prefix)| {
        let mut roots = vec![
            folder.clone(),
            seat.head.parent().unwrap_or(folder).to_path_buf(),
        ];
        // The run folder and the checkouts' as the agent names them in its environment.
        if place.is_some() {
            roots.extend([env_place::RUN_AT, eevee::spec::SNAPSHOT_FOLDER].map(PathBuf::from));
        }
        Follow::start(
            activity.clone(),
            agent_name,
            folder.join("transcript.jsonl"),
            roots,
            prefix.to_string(),
        )
    });
    if let Some(overview) = overview {
        fs::write(folder.join("overview.json"), overview)?;
    }
    let env: Vec<(String, String)> = std::iter::once(scratch(folder))
        .chain(seat.env.clone())
        .collect();
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(Ended::TimedOut);
        }
        let ended = agent::run_watched(
            whooper,
            agent_name,
            &agent::Job::Review {
                prompt: &folder.join("prompt.md"),
                run: folder,
                base: &seat.base,
                work: &seat.work,
                approvals,
                place,
            },
            left,
            Some(&seat.head),
            &env,
            watch,
        )?;
        let restart = watch.and_then(|w| {
            w.take_restart().or_else(|| {
                (ended == Ended::Exited(agent::DROPPED))
                    .then(|| w.wait_online(deadline))
                    .flatten()
            })
        });
        match restart {
            Some(why) if ended != Ended::Stopped => {
                let again = format!("started the review agent again: {}", why.to_lowercase());
                eprintln!("whooper-review: {again}");
                if let Some((activity, prefix)) = activity {
                    activity.line("agent", &format!("{prefix}{again}"));
                }
                for cut in ["findings.json", "overview.json"] {
                    let _ = fs::remove_file(folder.join(cut));
                }
                if let Some(overview) = overview {
                    fs::write(folder.join("overview.json"), overview)?;
                }
            }
            // A CLI that gave up reaching the model while the limit passed waiting for the Mac to
            // be online ran out of time.
            None if ended == Ended::Exited(agent::DROPPED)
                && !signals::stopping()
                && std::time::Instant::now() >= deadline =>
            {
                return Ok(Ended::TimedOut);
            }
            _ => return Ok(ended),
        }
    }
}

/// A step that runs beside the review in a thread of its own: the thread, and the flag that stops the
/// step, as the review's cleanup does when the review stops before the step ends.
struct Beside {
    thread: std::thread::JoinHandle<()>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Beside {
    /// Waits for the step to end, first stopping it with its whole tree when stop.
    fn end(self, stop: bool) {
        if stop {
            self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = self.thread.join();
    }
}

/// What a check session's prompt says of the run: the PR and the commits.
struct CheckFacts {
    repo: String,
    pr: Value,
    head_sha: String,
    merge_base: String,
}

/// A die: the reason the review stopped, which failure.txt keeps once the run directory exists.
fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-review: {}", message.into()))
}

/// whooper review.
pub fn review(item_path: &Path, as_of: Option<&str>) -> Result<()> {
    // git takes an external diff tool from GIT_EXTERNAL_DIFF and the context lines from GIT_DIFF_OPTS,
    // whatever its config says, so the review and everything it starts go without them.
    unsafe {
        std::env::remove_var("GIT_EXTERNAL_DIFF");
        std::env::remove_var("GIT_DIFF_OPTS");
    }
    let whooper = Whooper::load()?;
    let usage = || die("usage: whooper review <work-item.json> [--as-of <time>]");
    if !item_path.is_file() {
        return Err(usage());
    }
    if let Some(as_of) = as_of
        && fsx::parse_time(as_of).is_none()
    {
        return Err(die(
            "--as-of takes an ISO 8601 time with a zone, such as 2031-01-02T03:04:05Z",
        ));
    }
    let Some(item) = read_object(item_path) else {
        return Err(usage());
    };
    let repo_name = str_of(&item, "repo").unwrap_or("").to_string();
    // A repo without a table, which reviews on a provider take while [review] default_image names an
    // image, gets its table as the review starts on the provider (src/env_init.rs).
    let repo = match whooper.repo(&repo_name) {
        Err(_) if config::generates_environments(&whooper.values) => config::Repo {
            clone: config::repo_clone(&repo_name),
            setup: None,
            teardown: None,
            environment: None,
        },
        repo => repo?,
    };
    let local = Local::of(&item);
    let pr = item.get("pr").and_then(Value::as_i64).filter(|&n| n > 0);
    let head = str_of(&item, "head_sha").unwrap_or("");
    let full_sha = head.len() == 40 && head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !full_sha || (pr.is_none() && local.is_none()) {
        return Err(die(format!(
            "{} needs a PR number, or a local table, and a full head_sha",
            item_path.display()
        )));
    }
    let base_ref = str_of(&item, "base_ref").unwrap_or("").to_string();
    // base_ref names a branch, or for a replay the commit the base branch pointed at then.
    let valid = Command::new("git")
        .args(["check-ref-format", "--branch", &base_ref])
        .stdout(Stdio::null())
        .status_locked()?
        .success();
    if !valid {
        return Err(die(format!(
            "base_ref {base_ref} is not a branch or commit"
        )));
    }
    // A local review's run ID ends in -local and its lock names its checkout and branch, so it never
    // takes a PR's.
    let (suffix, locked, named) = match (&local, pr) {
        (Some(local), _) => (
            crate::status::LOCAL_RUN.to_string(),
            local_lock(&local.path, &local.branch),
            format!("{repo_name}'s local work on {}", local.branch),
        ),
        (None, Some(pr)) => (
            format!("-{pr}"),
            pr.to_string(),
            format!("{repo_name}#{pr}"),
        ),
        (None, None) => unreachable!("checked above"),
    };
    let run_id = format!(
        "{}{suffix}",
        crate::status::run_clock().strftime("%Y%m%dT%H%M%SZ")
    );
    let state = whooper.state.clone();
    let run = state.join("runs").join(&run_id);
    let lock_dir = state
        .join("locks")
        .join(format!("{}-{locked}", repo_name.replace('/', "-")));
    // The work folder goes with the lock, so a review a SIGKILL cuts short leaves it for the next
    // review of the PR to delete, not in $TMPDIR for good.
    let work = lock_dir.join("work");
    let name = lock_dir
        .strip_prefix(&state)
        .expect("under the state folder");
    let held = match eevee_os::run_lock::take(
        &state,
        &name.to_string_lossy(),
        &lock::program("whooper-review"),
        |_| fs::create_dir(&work),
    ) {
        Ok(held) => held,
        Err(eevee_os::run_lock::Taken::Held { pid }) => {
            return Err(die(format!("process {pid} is already reviewing {named}")));
        }
        Err(eevee_os::run_lock::Taken::Io(e)) => return Err(e.into()),
    };
    // A head that only rebased keeps the PR's newest review, as when select finds it, also when the user
    // asked for this review (crate::rebase::carry_asked): no run folder is made, and the review prints
    // the run whose review still applies, which the round tells from a review's own run by its
    // rebased.json. Review anyway (force_full), a replay, local work, and a follow-up of new replies the
    // PR's newest review hasn't read (crate::rebase::candidate) still review.
    if as_of.is_none() && local.is_none() {
        match crate::rebase::carry_asked(&state, &item) {
            Ok(Some(run)) => {
                eprintln!(
                    "whooper-review: {named} {}",
                    crate::rebase::still_applies(&run)
                );
                println!("{}", run.display());
                drop(held);
                return Ok(());
            }
            Ok(None) => {}
            // A check that fails reviews the head, as before the check.
            Err(e) => eprintln!(
                "whooper-review: couldn't tell whether {named} only rebased, so it reviews it: {}",
                e.message
            ),
        }
    }
    let mut review = Review {
        whooper,
        item,
        item_path: item_path.to_path_buf(),
        repo,
        run_id,
        run,
        lock: lock_dir,
        held: Some(held),
        work,
        has_run: false,
        step: String::new(),
        step_log: None,
        failure_detail: None,
        env: vec![],
        beside: None,
        gaps: None,
        slot: None,
        carry: None,
        watch: None,
        activity: None,
        looked: None,
        extras: vec![],
        reply_check: None,
        local,
        place: None,
        generated_file: None,
        set_up: false,
        done: false,
        handed_over: false,
    };
    if review.local.is_none() && as_of.is_none() {
        review.reply_check = reply_check_of(&state, &review.item);
    }
    let result = review.go(as_of);
    review.cleanup(result)
}

impl Review {
    /// For a review whose setup on a provider failed with an environment file Whooper wrote, what
    /// its failure says of the file.
    fn generated_note(&self) -> Option<String> {
        let path = self.generated_file.as_ref()?;
        matches!(self.step.as_str(), "provider" | "setup").then(|| {
            format!(
                "Whooper generated the environment file it set up by, {}, from the repo's lockfiles: check its image, setup, and hosts, then delete its \"generated\" key",
                path.display()
            )
        })
    }

    fn save_failure(&self, reason: &str) {
        let mut text = format!("{reason}\n");
        if let Some((log, lines)) = &self.failure_detail {
            text += &format!(
                "\nThe last lines of {}, which holds all it printed:\n{lines}\n",
                self.run.join(log).display()
            );
        }
        let _ = fs::write(self.run.join("failure.txt"), text);
        let output = self
            .step_log
            .as_ref()
            .and_then(|p| fsx::read_text(p))
            .unwrap_or_default();
        let mut cause = failure_cause(&self.step, &output);
        if let Some((log, lines)) = &self.failure_detail {
            cause["log"] = json!(log);
            cause["detail"] = json!(lines);
        }
        let _ = eevee_os::fs::write_atomic(
            &self.run.join("failure.json"),
            cause.to_string().as_bytes(),
            0o600,
        );
    }

    /// What a watchdog of the review is set up with: its progress file, and whether it notifies of a
    /// stall, as the review's own does and a session's does not.
    /// Where the approvals of the review's agent wait (src/answer.rs), in Whooper's state, and the
    /// review as their confirmation names it: "Whooper review: owner/repo#12", or owner/repo and the
    /// branch of local work.
    fn approvals(&self) -> crate::answer::Place {
        let repo = str_of(&self.item, "repo").unwrap_or_default();
        let review = match &self.local {
            Some(local) => format!("{repo} {}", local.branch),
            None => format!("{repo}#{}", self.item["pr"]),
        };
        crate::answer::Place::new(
            &self.whooper.state,
            &self.run_id,
            format!("Whooper review: {review}"),
            "whooper-review",
        )
    }

    fn watch_setup(&self, file: PathBuf, notify: bool) -> crate::watch::Setup {
        crate::watch::Setup {
            file,
            settings: crate::watch::Settings {
                stall: Duration::from_secs_f64(self.whooper.limits.review_stall * 60.0),
            },
            notice: crate::watch::Notice {
                title: "Whooper: review stalled".into(),
                name: match &self.local {
                    Some(local) => format!(
                        "{} {}",
                        str_of(&self.item, "repo").unwrap_or_default(),
                        local.branch
                    ),
                    None => format!(
                        "{}#{}",
                        str_of(&self.item, "repo")
                            .unwrap_or_default()
                            .rsplit('/')
                            .next()
                            .unwrap_or_default(),
                        self.item["pr"]
                    ),
                },
            },
            notify: if notify { self.whooper.notify() } else { None },
            hosts: vec![
                "api.github.com".into(),
                agent::host(&self.whooper.agent("review")).into(),
            ],
        }
    }

    /// Runs the repo's setup script for a session whose folder is folder, with env: what the script
    /// leaves running, such as a database the run uses, stays until the teardown script removes it.
    /// folder keeps what it printed as setup.log. When it fails, its last line on stderr ends the
    /// reason, and failure.txt and failure.json keep its last lines. Returns what it printed on stdout,
    /// for the prompt, and the variables it added for the run.
    ///
    /// Before the script starts, session n's teardown script is left pending in checkout, the
    /// session's checkout folder, so it runs even when a stop kills the review before its cleanup
    /// (src/cleanups.rs); one an earlier review of the folder left pending runs first.
    #[allow(clippy::too_many_arguments)]
    fn setup(
        &mut self,
        script: &Path,
        n: usize,
        folder: &Path,
        work: &Path,
        checkout: Option<&Path>,
        env: &[(String, String)],
    ) -> Result<(String, Vec<(String, String)>)> {
        self.step = "setup".into();
        self.phase("setup");
        self.act(|a| a.start("setup"));
        self.step_log = Some(folder.join("setup.log"));
        if let Some(checkout) = checkout {
            if crate::cleanups::run_pending(&self.whooper, checkout) {
                self.note(
                    "setup",
                    "ran the teardown script an earlier review of this checkout folder left pending",
                );
            }
            if self.pend_teardown(n, folder, checkout, env) {
                crate::cleanups::watch(checkout);
            }
        }
        let (code, out, text) = self.run_repo_script(script, "setup", folder, work, env, None)?;
        eprint!("{text}");
        if code != 0 {
            let last = text.lines().rev().find(|l| !l.trim().is_empty());
            let lines = tail(
                if text.trim().is_empty() { &out } else { &text },
                TAIL_LINES,
            );
            if !lines.is_empty() {
                let log = folder.join("setup.log");
                let shown = log.strip_prefix(&self.run).unwrap_or(&log);
                self.failure_detail = Some((shown.display().to_string(), lines));
            }
            return Err(die(format!(
                "{} failed{}",
                script.display(),
                last.map(|l| format!(": {l}")).unwrap_or_default()
            )));
        }
        let extra = setup_env(&fsx::read_text(&work.join("setup.env")).unwrap_or_default());
        // The teardown script gets the variables the setup script added too.
        if let Some(checkout) = checkout {
            self.pend_teardown(n, folder, checkout, &[env, &extra].concat());
        }
        self.act(|a| a.end("setup", None));
        Ok((out.trim_end_matches('\n').to_string(), extra))
    }

    /// Session n's teardown script, script, as a failed cleanup names it: run with env for checkout,
    /// the session's checkout folder, printing to log.
    fn teardown_cleanup<'a>(
        &'a self,
        n: usize,
        script: &'a Path,
        env: &'a [(String, String)],
        checkout: &'a Path,
        log: &'a Path,
    ) -> crate::cleanups::Failed<'a> {
        crate::cleanups::Failed {
            id: format!("{}-{n}", self.run_id),
            kind: "review",
            repo: str_of(&self.item, "repo").unwrap_or_default(),
            pr: self.item.get("pr").and_then(Value::as_u64),
            run_id: &self.run_id,
            script,
            env,
            folder: checkout,
            log,
        }
    }

    /// Leaves session n's teardown script pending in checkout with env (cleanups::pend), its log in
    /// folder; false when the repo has no teardown script.
    fn pend_teardown(
        &self,
        n: usize,
        folder: &Path,
        checkout: &Path,
        env: &[(String, String)],
    ) -> bool {
        let Some(script) = &self.repo.teardown else {
            return false;
        };
        let log = folder.join("teardown.log");
        crate::cleanups::pend(&self.teardown_cleanup(n, script, env, checkout, &log));
        true
    }

    /// Runs the repo's setup or teardown script, named name, as run_script does with env and limit, with its
    /// stdout in work/<name>.out and its stderr in folder's <name>.log, which once the script ends
    /// starts with the stdout too, so the session's folder keeps everything the script printed. Returns
    /// its exit code, stdout, and stderr; a stop still leaves the log.
    fn run_repo_script(
        &self,
        script: &Path,
        name: &str,
        folder: &Path,
        work: &Path,
        env: &[(String, String)],
        limit: Option<Duration>,
    ) -> Result<(i32, String, String)> {
        let out_file = work.join(format!("{name}.out"));
        let log = folder.join(format!("{name}.log"));
        let mut command = Command::new(script);
        command
            .stdout(fs::File::create(&out_file)?)
            .stderr(fs::File::create(&log)?);
        let ended = self.run_script(command, env, limit);
        let out = fsx::read_text(&out_file).unwrap_or_default();
        let err = fsx::read_text(&log).unwrap_or_default();
        if !out.is_empty() {
            let _ = fs::write(
                &log,
                format!(
                    "--- stdout ---\n{}\n--- stderr ---\n{err}",
                    out.trim_end_matches('\n')
                ),
            );
        }
        Ok((ended?, out, err))
    }

    /// Whether the review leaves out step, one of config::STEPS: a local review by its [local] skip or
    /// --skip, a review of a PR by [review] skip.
    fn skips(&self, step: &str) -> bool {
        // On a provider the environment's setup command replaces the repo's setup script.
        if self.place.is_some() && step == "setup" {
            return true;
        }
        self.left_out(step)
    }

    /// Whether the review leaves out step by its own settings, whether or not it runs on a provider.
    fn left_out(&self, step: &str) -> bool {
        // A reply check reads code it already reviewed, so it runs neither the setup script nor a step.
        if self.reply_check.is_some() {
            return true;
        }
        match &self.local {
            Some(local) => local.skips(step),
            None => self.whooper.limits.review_skip.iter().any(|s| s == step),
        }
    }

    /// A reply check's overview.json as its agent starts: the earlier run's walkthrough of this same
    /// head, without its follow_up, which the agent writes anew. None for any other review.
    fn start_overview(&self) -> Option<String> {
        let mut overview =
            fsx::read_json(&self.reply_check.as_ref()?.earlier.join("overview.json"))?;
        overview.as_object_mut()?.remove("follow_up");
        Some(fsx::pretty(&overview))
    }

    /// What the prompt says of the setup script when the review leaves it out.
    fn setup_skipped(&self) -> String {
        match &self.local {
            _ if self.reply_check.is_some() => {
                "skipped: this reply check reads the code an earlier review already read"
            }
            Some(_) => "skipped: the local review leaves out the setup script",
            None => "skipped: [review] skip leaves out the setup script",
        }
        .into()
    }

    /// Tells the watchdog the review moved on to step name, which it does not restart.
    fn phase(&self, name: &str) {
        if let Some(watch) = &self.watch {
            watch.phase(name, false);
        }
    }

    /// Says in activity.jsonl what step did, once the run directory exists.
    fn act(&self, say: impl FnOnce(&Activity)) {
        if let Some(activity) = &self.activity {
            say(activity);
        }
    }

    /// Prints text as whooper-review's, and adds it to step's lines.
    fn note(&self, step: &str, text: &str) {
        eprintln!("whooper-review: {text}");
        self.act(|a| a.line(step, text));
    }

    /// Says the review leaves out step, which skips says it does, and why.
    fn skipped(&self, step: &str) {
        let why = match &self.local {
            _ if self.reply_check.is_some() => "a reply check runs no steps",
            Some(_) => "the local review leaves it out",
            None => "[review] skip leaves it out",
        };
        self.act(|a| a.skip(step, why));
    }

    /// Runs a program in a session of its own with env, a session's environment, and only the agents'
    /// GitHub access, since the setup script and the steps run the PR's code (seal_step), and
    /// waits for it, up to limit; a stop stops it and the review, and limit stops it with why.
    fn run_script(
        &self,
        mut command: Command,
        env: &[(String, String)],
        limit: Option<Duration>,
    ) -> Result<i32> {
        command.envs(env.iter().map(|(k, v)| (k, v)));
        self.seal_step(&mut command);
        command.stdin(Stdio::null());
        let mut child = eevee_os::process::spawn_in_session(&mut command)?;
        if let Some(watch) = &self.watch {
            watch.started(child.id() as i32);
        }
        match proc::wait(&mut child, limit) {
            Ended::Exited(code) => Ok(code),
            Ended::TimedOut => Err(Exit::new(
                1,
                crate::cleanups::why(Ended::TimedOut).unwrap_or_default(),
            )),
            Ended::Stopped => Err(proc::stopped()),
        }
    }

    /// whooper step <name> on folder, the run directory or a session's folder, which saves one file
    /// for the review screen and stops at a time limit of its own, the test-gaps step's [review]
    /// test_gaps_minutes, with the run's environment, since a step may run the PR's tests.
    fn step_command(&self, name: &str, folder: &Path) -> Result<Command> {
        let mut command = Command::new(crate::fsx::me()?);
        command
            .args(["step", name])
            .arg(folder)
            .envs([scratch(folder)])
            .stdout(to_stderr());
        if name == "test-gaps" {
            command.arg(format!(
                "--seconds={}",
                self.whooper.limits.test_gaps * 60.0
            ));
        }
        Ok(command)
    }

    /// Runs a step on the run directory (run_step_in).
    fn run_step(&self, name: &str, what: &str) -> Result<()> {
        self.run_step_in(name, &self.run, what, "")
    }

    /// Runs a step (step_command) on folder in a session of its own and waits for it. Whatever it
    /// finds, and even if it fails, the review goes on. A step each session runs, whose row folds
    /// them all, starts its lines with label, such as "Session 2: ", and adds its summary as one.
    fn run_step_in(&self, name: &str, folder: &Path, what: &str, label: &str) -> Result<()> {
        self.phase(name);
        self.act(|a| a.start(name));
        let mut env = self.env.clone();
        if PR_CODE_STEPS.contains(&name) {
            env.extend(self.step_place(name, folder)?);
        }
        let failed = self.run_script(self.step_command(name, folder)?, &env, None)? != 0;
        if PR_CODE_STEPS.contains(&name) {
            self.sandbox_stopped_as(name, false, label);
        }
        if failed {
            self.note(
                name,
                &format!("{label}the {name} step failed, so the review has no {what}"),
            );
            self.act(|a| a.fail(name, Some(format!("no {what}"))));
        } else {
            let summary = crate::activity::summary(name, folder);
            if !label.is_empty() {
                let found = summary.as_deref().unwrap_or("done");
                self.act(|a| a.line(name, &format!("{label}{found}")));
            }
            self.act(|a| a.end(name, summary));
        }
        Ok(())
    }

    /// On a provider, once step ran in the review's sandbox, when the provider stopped it
    /// (env_place::Place::recover, which probe has try a command there): says so, naming the step
    /// that ran into it, and the first time the steps after it run in a new one (true); after
    /// that, in environments of their own (false), but for the agent, whose review fails. None
    /// while the sandbox lives.
    fn sandbox_stopped(&self, step: &str, probe: bool) -> Option<(bool, String)> {
        self.sandbox_stopped_as(step, probe, "")
    }

    /// sandbox_stopped, its line starting with label (run_step_in).
    fn sandbox_stopped_as(&self, step: &str, probe: bool, label: &str) -> Option<(bool, String)> {
        let place = self.place.as_ref()?;
        let (opened, during) = place.recover(&self.whooper.agent("review"), probe)?;
        let during = during.unwrap_or_else(|| step.to_string());
        self.note(
            step,
            &match opened {
                true => format!(
                    "{label}the provider's sandbox stopped during {during}; starting a new one"
                ),
                false => format!("{label}{}", env_place::stopped_during(&during)),
            },
        );
        Some((opened, during))
    }

    /// On a provider, the variables that run step name on folder in an environment of its own, from the
    /// setup's snapshot, with a scratch folder of its own on this Mac (src/review/env_step.rs); here,
    /// none.
    fn step_place(&self, name: &str, folder: &Path) -> Result<Vec<(String, String)>> {
        let Some(place) = &self.place else {
            return Ok(vec![]);
        };
        let (head, base) = crate::checkouts::worktrees(folder)?;
        let scratch = self.work.join("step-scratch").join(name);
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch)?;
        // The connections step makes its environment only for a diff with Go, JavaScript, or
        // TypeScript files, and notes "provider" then (env_step); its name search runs here.
        place.note_ran(
            name,
            if name == "connections" {
                "this Mac"
            } else {
                "provider"
            },
        );
        Ok(vec![
            place.step_variable(&head, &base),
            ("TMPDIR".into(), scratch.display().to_string()),
        ])
    }

    /// Gives a step only the agents' GitHub access (agent::github::seal), and the Forge key only on a
    /// provider, where the step makes its environment with eevee's CoreWeave provider and runs the
    /// PR's code there rather than here.
    fn seal_step(&self, command: &mut Command) {
        agent::github::seal(command, &self.whooper, None);
        if self.place.is_some()
            && let Some(key) = std::env::var_os(agent::github::FORGE_KEY)
        {
            command.env(agent::github::FORGE_KEY, key);
        }
    }

    /// Starts the connections step beside the review, in a thread of its own, as soon as the setup
    /// script has run: it reads only diff.patch and the worktrees, and reads the committed text of a file
    /// the run edits, so it can run while the test-gaps step and the run do, and the review waits for it
    /// only once the run ends, before the mutation step, which changes the head's worktree. The step
    /// starts gopls or TypeScript on the whole repository, a language server that can take gigabytes on a
    /// large one, so of the reviews a round runs at once at most LANGUAGE_SERVERS run it at a time, the
    /// rest waiting before the step's time limit starts. On a provider gopls and TypeScript run in an
    /// environment of the step's own, from the setup's snapshot, so the step takes no slot.
    fn start_connections(&mut self) -> Result<()> {
        let mut command = self.step_command("connections", &self.run)?;
        command
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(self.step_place("connections", &self.run)?)
            .stdin(Stdio::null());
        self.seal_step(&mut command);
        let state = self.whooper.state.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let exclude = self.watch.as_ref().map(|w| w.excluder());
        let here = self.place.is_none();
        self.act(|a| a.start("connections"));
        let activity = self.activity.clone();
        let thread = std::thread::spawn(move || {
            // A step stopped before it ended fails with the review, which says so (fail_open).
            let failed = |why: &str| {
                eprintln!("whooper-review: {why}");
                if let Some(a) = &activity {
                    a.line("connections", why);
                    a.fail("connections", Some("no connections.json".into()));
                }
            };
            let slot =
                here.then(|| lock::wait_slot(&state, "connections", LANGUAGE_SERVERS, &stop));
            let Ok(_slot) = slot.transpose() else {
                return;
            };
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let Ok(mut child) = eevee_os::process::spawn_in_session(&mut command) else {
                failed("the connections step did not start, so the review has no connections.json");
                return;
            };
            let group = child.id() as i32;
            if let Some(exclude) = &exclude {
                exclude(group);
            }
            let ended = proc::wait_ticking(&mut child, None, &mut || {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    proc::stop_tree(group);
                }
            });
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            match ended {
                Ended::Exited(0) => {
                    if let Some(a) = &activity {
                        a.end("connections", None);
                    }
                }
                _ => failed("the connections step failed, so the review has no connections.json"),
            }
        });
        self.beside = Some(Beside { thread, cancel });
        Ok(())
    }

    /// Starts the test-gaps step beside the agent, in a thread of its own, as the agent starts, so the
    /// agent waits for none of the step's minutes. The step measures the head as committed: on a
    /// provider in copies of the checkouts of its own in the review's sandbox, as the steps' user; on
    /// this Mac in the head's worktree, which the prompt asks the agent to leave alone until the file is
    /// there. The step works on a folder of the review's work folder, with the run's run.json and
    /// diff.patch, which the agent doesn't write, so what it saves there is the step's alone. Once it
    /// ends, the thread copies test_gaps.json from there to the review's work folder, which replaces
    /// whatever the run left in the run directory once the run ends; to the run directory, where the
    /// agent on this Mac reads it; to sessions, the sessions' folders; and, with put, to the agent's
    /// run directory in the review's sandbox, trying again while that isn't there yet, until the agent
    /// ends (the flag in self.gaps). A file that lands after the agent ended still goes in the run,
    /// for the review screen, but no finding of the run's reads it. When the review waited a second
    /// or more, opening, for its sandbox to open, the step's lines say so.
    fn start_test_gaps(
        &mut self,
        sessions: Vec<PathBuf>,
        put: Option<env_place::RunPut>,
        opening: Duration,
    ) -> Result<()> {
        let name = "test-gaps";
        let folder = self.work.join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("tmp"))?;
        for file in ["run.json", "diff.patch"] {
            fs::copy(self.run.join(file), folder.join(file))?;
        }
        let mut command = self.step_command(name, &folder)?;
        command
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(self.step_place(name, &folder)?)
            .stdin(Stdio::null());
        // On a provider the step says once it holds the sandbox's Go lock, or won't (hold_go).
        let said = folder.join("go-lock");
        if self.place.is_some() {
            command.env(env_step::GO_LOCK_SAID, &said);
        }
        self.seal_step(&mut command);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let agent_ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stop, ended_flag) = (cancel.clone(), agent_ended.clone());
        let exclude = self.watch.as_ref().map(|w| w.excluder());
        let (run, work) = (self.run.clone(), self.work.clone());
        self.act(|a| a.start(name));
        if opening >= Duration::from_secs(1) {
            let line = format!(
                "waited {} s for the review's sandbox to open",
                opening.as_secs()
            );
            self.act(|a| a.line(name, &line));
        }
        let activity = self.activity.clone();
        let thread = std::thread::spawn(move || {
            use std::sync::atomic::Ordering::SeqCst;
            let stopped = || stop.load(SeqCst) || signals::stopping();
            let failed = |why: &str| {
                eprintln!("whooper-review: {why}");
                if let Some(a) = &activity {
                    a.line(name, why);
                    a.fail(name, Some("no test_gaps.json".into()));
                }
            };
            let ended = match eevee_os::process::spawn_in_session(&mut command) {
                Ok(mut child) => {
                    let group = child.id() as i32;
                    if let Some(exclude) = &exclude {
                        exclude(group);
                    }
                    Some(proc::wait_ticking(&mut child, None, &mut || {
                        if stop.load(SeqCst) {
                            proc::stop_tree(group);
                        }
                    }))
                }
                Err(_) => None,
            };
            // A step stopped before it ended fails with the review, which says so (fail_open).
            if stopped() {
                return;
            }
            let saved = fsx::read_text(&folder.join("test_gaps.json"));
            // How long the step's commands took goes in the run too, for a person to read.
            if let Some(log) = fsx::read_text(&folder.join("test-gaps.log")) {
                let _ =
                    eevee_os::fs::write_atomic(&run.join("test-gaps.log"), log.as_bytes(), 0o600);
            }
            // The step's file goes in the run. One that failed, or saved none, leaves the run
            // without it, but the agent, told the file will appear, gets one saying why, so it
            // neither waits for it nor leaves the head's worktree alone for nothing.
            let (text, keep) = match (ended, saved) {
                (Some(Ended::Exited(0)), Some(text)) => {
                    if let Some(a) = &activity {
                        a.end(name, crate::activity::summary(name, &folder));
                    }
                    (text, vec![work.join("test_gaps.json")])
                }
                (ended, _) => {
                    let why = match ended {
                        None => {
                            "the test-gaps step did not start, so the review has no test_gaps.json"
                        }
                        Some(Ended::Exited(0)) => "the test-gaps step saved no test_gaps.json",
                        Some(_) => "the test-gaps step failed, so the review has no test_gaps.json",
                    };
                    failed(why);
                    let instead = json!({"measured": false, "reason": format!("Whooper measured nothing: {why}."),
                        "tool": "", "lines": [], "summary": {"changed_lines": 0, "run": 0, "not_run": 0}, "limits": []});
                    (fsx::pretty(&instead), vec![])
                }
            };
            let mut keep = keep;
            keep.push(run.join("test_gaps.json"));
            keep.extend(sessions.iter().map(|s| s.join("test_gaps.json")));
            for at in keep {
                if let Err(e) = eevee_os::fs::write_atomic(&at, text.as_bytes(), 0o600) {
                    eprintln!(
                        "whooper-review: couldn't copy test_gaps.json to {}: {e}",
                        at.display()
                    );
                }
            }
            let Some(put) = put else {
                return;
            };
            while !ended_flag.load(SeqCst) && !stopped() {
                match put.put("test_gaps.json", text.as_bytes()) {
                    Ok(true) => {
                        eprintln!(
                            "whooper-review: test_gaps.json is in the agent's run directory on the provider"
                        );
                        return;
                    }
                    Ok(false) => std::thread::sleep(Duration::from_secs(2)),
                    Err(e) => {
                        eprintln!("whooper-review: {e}, so the agent goes on without it");
                        return;
                    }
                }
            }
        });
        // The agent's heavy go commands wait for the step's, which goes first: the agent starts once
        // the step holds the Go lock, or won't, or GO_LOCK_WAIT passed.
        if self.place.is_some() {
            let until = std::time::Instant::now() + GO_LOCK_WAIT;
            while !said.exists()
                && !thread.is_finished()
                && !signals::stopping()
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.gaps = Some((Beside { thread, cancel }, agent_ended));
        Ok(())
    }

    /// Tells the test-gaps step beside the agent that the agent ended and waits for the step to end
    /// (start_test_gaps), before anything that changes the head's worktree or reads test_gaps.json.
    fn wait_test_gaps(&mut self) {
        if let Some((beside, agent_ended)) = self.gaps.take() {
            agent_ended.store(true, std::sync::atomic::Ordering::SeqCst);
            self.phase("test-gaps");
            beside.end(false);
        }
    }

    fn go(&mut self, as_of: Option<&str>) -> Result<()> {
        // Two reviews a round starts at once, of PRs with one number in two repos, would take the same run
        // ID; the second takes the next free second's.
        let runs = self.whooper.state.join("runs");
        fs::create_dir_all(&runs)?;
        let mut at = crate::status::run_clock();
        while let Err(e) = fs::create_dir(&self.run) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            at += jiff::SignedDuration::from_secs(1);
            let suffix = match &self.local {
                Some(_) => crate::status::LOCAL_RUN.to_string(),
                None => format!("-{}", self.item["pr"]),
            };
            self.run_id = format!("{}{suffix}", at.strftime("%Y%m%dT%H%M%SZ"));
            self.run = runs.join(&self.run_id);
        }
        let (run, work) = (self.run.clone(), self.work.clone());
        // How long the review waited from its ask (crate::work::ASKED_AT) to its start, which run.json
        // records with the ask; a replay of a past review is no new start.
        if as_of.is_some() {
            self.item.remove(crate::work::ASKED_AT);
            self.item.remove(WAIT_SECONDS);
        } else if let Some(asked) = crate::work::asked_at(&self.item) {
            let waited = jiff::Timestamp::now().as_second() - asked;
            self.item.insert(WAIT_SECONDS.into(), json!(waited.max(0)));
        }
        // The work item first, so a review that stops before it prepares still names its PR and head,
        // which Rerun review, Skip, and select read; the full run.json replaces it once prepared.
        let mut ran = self.item.clone();
        ran.insert("run_id".into(), json!(self.run_id));
        ran.insert("agent".into(), json!(self.whooper.agent("review")));
        fs::write(
            run.join("run.json"),
            fsx::pretty(&Value::Object(ran)) + "\n",
        )?;
        fs::write(self.lock.join("run_id"), format!("{}\n", self.run_id))?;
        fs::create_dir_all(run.join("tmp"))?;
        self.has_run = true;
        // whooper round reads why a review that fails stopped from its run directory.
        println!("{}", run.display());
        let watch = crate::watch::Watch::start(self.watch_setup(run.join(PROGRESS), true));
        // What the review and its agent write in the run directory, such as setup.log and log.md.
        watch.watch_files(vec![run.clone(), run.join("tmp")]);
        self.watch = Some(watch);
        self.activity = Some(std::sync::Arc::new(Activity::new(&run)));
        let state = self.whooper.state.clone();
        // Local work has no PR record: no round selects it, retries it, or reviews it again.
        if self.local.is_none() {
            write_record(&state, &self.item, "running")?;
            // The list's item no longer waits on its ask: asking again is a new ask.
            crate::work::unset_listed(&state, &self.item, crate::work::ASKED_AT)?;
        }
        proc::check()?;
        // Where the review's agent runs: on this Mac, or on the provider eevee's config names, which
        // starts now, so a review that can't run there fails at once, saying why.
        self.step = "provider".into();
        let repo_name = str_of(&self.item, "repo").unwrap_or("").to_string();
        // A repo whose table names no environment file gets one now, and its table if it has none,
        // which the review's log, run.json, and the review's page say.
        let generates = config::generates_environments(&self.whooper.values);
        let generated = crate::env_init::ensure(&self.whooper, &repo_name)
            .map_err(|e| die(e.message.trim_start_matches("whooper: ")))?;
        if let Some(generated) = &generated {
            let note = generated.note();
            eprintln!("whooper-review: {note}");
            let mut ran = read_object(&run.join("run.json")).unwrap_or_default();
            ran.insert(
                GENERATED.into(),
                json!({"note": note, "path": generated.path}),
            );
            fs::write(
                run.join("run.json"),
                fsx::pretty(&Value::Object(ran)) + "\n",
            )?;
        }
        // The config names the file now, whether this review or another review of the repo, which
        // held the lock first, wrote it.
        if generates && self.repo.environment.is_none() {
            self.whooper = Whooper::load()?;
            self.repo = self.whooper.repo(&repo_name)?;
        }
        if let Some(chosen) = self
            .whooper
            .review_place(&repo_name, &self.repo)
            .map_err(|e| die(e.message.trim_start_matches("whooper: ")))?
        {
            self.generated_file = chosen
                .environment
                .generated
                .then(|| chosen.environment.path.clone());
            let agent = self.whooper.agent("review");
            env_place::check_level(
                &agent,
                self.whooper.review_level(&agent),
                &chosen.provider.name,
                "review",
            )?;
            let limit = Duration::from_secs_f64(self.whooper.limits.review * 60.0);
            if let (Some(watch), Some(program)) = (&self.watch, chosen.provider.command.first()) {
                watch.on_provider(&chosen.provider.name, program);
            }
            let mut place = env_place::Place::start(
                chosen,
                env_place::Job::Review,
                &agent,
                &state,
                &self.run_id,
                &run,
                &work,
                limit,
            )?;
            place.set_test_gaps(Duration::from_secs_f64(
                self.whooper.limits.test_gaps * 60.0,
            ));
            // Its sandbox stays for its follow-ups once it ends (src/kept.rs).
            place.set_keep(env_place::Keep {
                minutes: self.whooper.limits.sandbox_keep,
                repo: repo_name.clone(),
                pr: self
                    .item
                    .get("pr")
                    .and_then(Value::as_i64)
                    .filter(|_| self.local.is_none()),
                head: str_of(&self.item, "head_sha")
                    .unwrap_or_default()
                    .to_string(),
            });
            // The review's sandbox, from the newest dependency store, is asked for now, while
            // this Mac fetches and reads GitHub, as most reviews start from that store.
            if !self.left_out("setup") {
                place.ask_sandbox_early(&repo_name, &agent);
            }
            self.place = Some(place);
        }

        // Checked only now, so a review of a repo without a clone leaves its run directory and failure.
        self.step = "clone".into();
        let core = self.repo.clone.clone();
        let repo = str_of(&self.item, "repo").unwrap_or("").to_string();
        let pr = self.item.get("pr").cloned().unwrap_or(Value::Null);
        let head_sha = str_of(&self.item, "head_sha").unwrap_or("").to_string();
        if !core.join(".git").is_dir() {
            return Err(die(format!(
                "no clone of {repo} at {}; see README.md",
                core.display()
            )));
        }
        // Reviews a round runs at once share the clone. Each holds an exclusive flock on its .git folder
        // from its fetch through its checkouts, as its cleanup does to remove them, so git changes the
        // clone for one review at a time: fetches into one repository can collide on its lock files and
        // the gc --auto a fetch may start, and each checkout fetches the files the blob-less clone lacks.
        // The wait is seconds, against the minutes of the run.
        let clone_lock = lock::clone_write(&core.join(".git"))?;
        // The fetch is the review's first use of the user's GitHub login, so its error output shows when
        // gh is signed out.
        self.step = "fetch".into();
        self.phase("fetch");
        self.act(|a| a.start("fetch"));
        // The run directory keeps what git printed as fetch.log when the fetch fails.
        let log = run.join("fetch.log");
        self.step_log = Some(log.clone());
        let printed = loop {
            // The base is the base branch, or a commit: for a PR in a stack, its parent PR's head as
            // the round's look found it, which keeps the diff to the PR's own changes even after GitHub
            // deleted the parent branch, or the base branch's commit (src/base_change.rs).
            let base_source = str_of(&self.item, "base_sha")
                .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .or(str_of(&self.item, "base_ref"))
                .unwrap_or("")
                .to_string();
            // Local work comes from the user's checkout, where a snapshot of uncommitted changes is a
            // commit no ref names. Protocol v2 fetches such a commit by its ID; v0 refuses it, and git
            // does not pass -c settings to a local upload-pack, so the fetch asks for v2 itself.
            let mut fetch = git(&core);
            match &self.local {
                Some(local) => fetch
                    .args(["-c", "protocol.version=2"])
                    .args(["fetch", "--quiet", "--no-write-fetch-head"])
                    .arg(&local.path),
                None => fetch.args(["fetch", "--quiet", "--no-write-fetch-head", "origin"]),
            };
            let fetched = fetch
                .arg(format!("{head_sha}:refs/whooper/{}/head", self.run_id))
                .arg(format!("{base_source}:refs/whooper/{}/base", self.run_id))
                .stdin(Stdio::null())
                .stderr(fs::File::create(&log)?)
                .status_locked()?;
            let printed = fsx::read_text(&log).unwrap_or_default();
            eprint!("{printed}");
            proc::check()?;
            if fetched.success() {
                break printed;
            }
            // The base may have changed on GitHub since the round looked, as when the parent PR
            // merged and GitHub deleted its branch in between: one more look, and one more fetch
            // when that look changed what the review fetches.
            if self.local.is_none() && self.looked.is_none() && self.look_again() {
                continue;
            }
            self.failure_detail = Some(("fetch.log".into(), tail(&printed, TAIL_LINES)));
            return Err(Exit::new(
                proc::code(fetched),
                format!("whooper-review: {}", fetch_failure(&printed, &base_source)),
            ));
        };
        if printed.trim().is_empty() {
            let _ = fs::remove_file(&log);
        }
        self.act(|a| a.end("fetch", None));
        let base_ref = str_of(&self.item, "base_ref").unwrap_or("").to_string();
        self.step = "prepare".into();
        self.phase("prepare");
        self.act(|a| a.start("prepare"));
        self.step_log = None;
        self.keep_pin_when_parent_was_rewritten(&core)?;
        let merge_base = checked(git(&core).args([
            "merge-base",
            &format!("refs/whooper/{}/head", self.run_id),
            &format!("refs/whooper/{}/base", self.run_id),
        ]))?
        .trim()
        .to_string();
        if self.local.is_some() {
            for (name, commit) in [("head", &head_sha), ("base", &merge_base)] {
                checked(git(&core).args([
                    "update-ref",
                    &format!("{LOCAL_REFS}/{}/{name}", self.run_id),
                    commit,
                ]))?;
            }
        }
        // Checking out both trees fetches every file in them, so the run can read both without a login.
        // They go in a checkout folder the review holds alone, at the paths earlier reviews used, so go
        // reuses their build cache entries (src/checkouts.rs).
        let slot = self.slot.insert(checkouts::take(&repo)?);
        let (head, base) = (slot.head(), slot.base());
        let worktrees = slot.record();
        let keep_packages = self.repo.setup.is_some() && !self.skips("setup");
        checkouts::put(&core, &head, &head_sha, keep_packages)?;
        checkouts::put(&core, &base, &merge_base, keep_packages)?;
        // Each further session of the agent reviews in a checkout folder of its own, so no session reads
        // another's probe edits (src/sessions.rs).
        // A reply check judges replies in one session.
        // A review on a provider runs one session, in an environment of its own.
        let sessions = match (&self.reply_check, &self.place) {
            (None, None) => self.whooper.limits.sessions,
            _ => 1,
        };
        for n in 2..=sessions {
            let slot = checkouts::take(&repo)?;
            checkouts::put(&core, &slot.head(), &head_sha, keep_packages)?;
            checkouts::put(&core, &slot.base(), &merge_base, keep_packages)?;
            let work = work.join(format!("session-{n}"));
            fs::create_dir_all(&work)?;
            self.extras.push(Extra {
                n,
                slot,
                env: vec![],
                work,
            });
        }
        // The review this one builds on: for a follow-up, the one its diff starts at.
        let earlier = crate::rereview::earlier_review(&state, &self.item, &self.run_id);
        let reviewed_base = earlier.as_ref().and_then(|e| e.merge_base.as_deref());
        // A follow-up's change since the PR's newest review, while the clone is this review's.
        let base_at = format!("refs/whooper/{}/base", self.run_id);
        let follow_up = self
            .item
            .get("follow_up")
            .and_then(crate::follow_up::since_head)
            .filter(|_| str_of(&self.item, "kind") == Some(crate::follow_up::KIND))
            .map(|since| {
                let found = crate::follow_up::incremental_diff(
                    &core,
                    &run,
                    crate::follow_up::PATCH,
                    since,
                    reviewed_base,
                    &head_sha,
                    &base_at,
                    &merge_base,
                );
                // What changed since each head an earlier follow-up judged the user's comments at,
                // which tells which of them are settled.
                let changed: crate::follow_up::Changed =
                    crate::follow_up::judged_heads(&state, &run, &self.item)
                        .into_iter()
                        .map(|(from, judged_base)| {
                            let files = crate::follow_up::changed_since(
                                &core,
                                &from,
                                judged_base.as_deref(),
                                &head_sha,
                                &base_at,
                                &merge_base,
                            );
                            (from, files)
                        })
                        .collect();
                (found, changed)
            });
        // What the review reads: what changed since the review it builds on, a follow-up's diff above, or
        // the whole PR (src/rereview.rs). A replay, a review of local work that is no follow-up, and a
        // reply check read as they always did.
        let scope = (as_of.is_none()
            && (self.local.is_none() || follow_up.is_some())
            && self.reply_check.is_none())
        .then(|| {
            let since = earlier.as_ref().map(|e| match &follow_up {
                Some((found, _)) => found.clone(),
                None => crate::follow_up::incremental_diff(
                    &core,
                    &run,
                    crate::rereview::PATCH,
                    &e.head,
                    reviewed_base,
                    &head_sha,
                    &base_at,
                    &merge_base,
                ),
            });
            let reason = crate::rereview::full_review_reason(
                &self.item,
                earlier.as_ref().zip(since.as_ref()),
            );
            if reason.is_some() {
                let _ = fs::remove_file(run.join(crate::rereview::PATCH));
                // A follow-up keeps follow-up.patch, which its prompt reads beside base-edits.patch.
                if follow_up.is_none() {
                    let _ = fs::remove_file(run.join(crate::follow_up::BASE_EDITS));
                }
            }
            (earlier.as_ref().map(|e| e.head.clone()), since, reason)
        });
        // The user's drafts from the PR's previous review, with how their files' lines moved since. A
        // replay of a past review carries none: they are from after it.
        // A reply check keeps the earlier run's drafts as they are, the same head's lines.
        if as_of.is_none() && self.local.is_none() && self.reply_check.is_none() {
            self.carry =
                crate::carried::prepare(&state, &core, &run, &self.item, &head_sha, &merge_base);
        }
        drop(clone_lock);
        let patch =
            checked(
                git(&head)
                    .args(PLAIN_DIFF)
                    .args(["--abbrev=12", &merge_base, "HEAD"]),
            )?;
        fs::write(run.join("diff.patch"), patch)?;
        let changed = changed_files(&core, &merge_base, &head_sha)?;
        let skills =
            crate::skills::select(&self.whooper.values, &changed.lines().collect::<Vec<_>>());
        let agent_name = self.whooper.agent("review");
        let mut ran = self.item.clone();
        ran.insert("run_id".into(), json!(self.run_id));
        ran.insert("merge_base".into(), json!(merge_base));
        ran.insert("as_of".into(), json!(as_of));
        ran.insert("agent".into(), json!(agent_name));
        ran.insert("worktrees".into(), worktrees.clone());
        if let Some((since_head, since, reason)) = &scope {
            ran.insert(
                "scope".into(),
                crate::rereview::scope(since_head.as_deref(), since.as_ref(), *reason),
            );
        }
        // Every skill the review can load, linked into the run, with a content hash and the source
        // (local or the repository's commit) of each, so a finding traces to the skill text behind it.
        let sources = crate::skill_source::prepare(&self.whooper.values, &run, &skills.all())?;
        ran.insert(
            "skills".into(),
            Value::Object(skill_hashes(&run.join(crate::skill_source::FOLDER))?),
        );
        ran.insert(crate::skill_source::RECORD.into(), Value::Object(sources));
        // The skills this review loads, which the asks about it load too.
        ran.insert(crate::skills::RECORD.into(), json!(skills.all()));
        // What a review on a provider recorded of its place so far, for whooper clean, and of the
        // environment file it wrote.
        let before = read_object(&run.join("run.json")).unwrap_or_default();
        for key in ["place", GENERATED] {
            if let Some(value) = before.get(key) {
                ran.insert(key.into(), value.clone());
            }
        }
        fs::write(
            run.join("run.json"),
            fsx::pretty(&Value::Object(ran)) + "\n",
        )?;

        // Local work has no PR on GitHub: no conversation, details, or stack to read.
        let (github_saved, stack_fetched) = if self.local.is_some() {
            (false, false)
        } else {
            let (owner, name) = repo.split_once('/').unwrap_or((&repo, ""));
            let fetched = Command::new("gh")
                .args([
                    "api",
                    "graphql",
                    "-F",
                    &format!(
                        "query=@{}",
                        config::root()
                            .join("queries/conversation.graphql")
                            .display()
                    ),
                    "-f",
                    &format!("owner={owner}"),
                    "-f",
                    &format!("name={name}"),
                    "-F",
                    &format!("number={pr}"),
                ])
                .stdin(Stdio::null())
                .stderr(to_stderr())
                .stdout(std::process::Stdio::piped())
                .spawn_locked()
                .and_then(std::process::Child::wait_with_output)?;
            proc::check()?;
            let github = fetched
                .status
                .success()
                .then(|| serde_json::from_slice::<Value>(&fetched.stdout).ok())
                .flatten()
                .and_then(|result| {
                    match conversation(&result["data"]["repository"]["pullRequest"], as_of) {
                        Ok(c) => Some(c),
                        Err(e) => {
                            eprintln!("whooper: {e}");
                            None
                        }
                    }
                });
            let github_saved = match github {
                Some(conversation) => {
                    eevee_os::fs::write_atomic(
                        &run.join("github.json"),
                        fsx::pretty(&conversation).as_bytes(),
                        0o600,
                    )?;
                    true
                }
                None => {
                    eprintln!(
                        "whooper-review: the GitHub fetch failed, so the run has no github.json"
                    );
                    false
                }
            };
            // The page's PR tab: the PR's labels, branches, reviewers, and CI checks as they are now.
            match crate::details::fetch(&repo, pr.as_i64().unwrap_or_default())? {
                Ok(mut details) => {
                    crate::details::save(&run, &mut details, crate::description::Images::Download)?
                }
                Err(why) => eprintln!(
                    "whooper-review: couldn't read the PR's details for the page, so the run has no {}: {why}",
                    crate::details::FILE
                ),
            }
            // The walkthrough's Stack section: the PRs below this one and those built on it.
            let target = crate::stack::Target {
                run: run.clone(),
                repo: repo.clone(),
                pr: pr.as_i64().unwrap_or_default(),
            };
            for why in crate::stack::save_all(&[target], 1)? {
                eprintln!(
                    "whooper-review: couldn't read the PR's stack for the page, so the run has no {}: {why}",
                    crate::stack::FILE
                );
            }
            let stack_fetched = fetch_stack(&core, &run, pr.as_i64().unwrap_or_default())?;
            (github_saved, stack_fetched)
        };
        // The comments and review messages a follow-up checks, every round's, with their threads'
        // replies from github.json, and which an earlier follow-up settled.
        let bots = crate::config::review_bots(&self.whooper.values);
        let login = self.whooper.login.as_str();
        let follow_up_saved = match follow_up {
            Some((since, changed))
                if crate::follow_up::save(
                    &state, &run, &self.item, &since, &changed, login, &bots,
                )? =>
            {
                true
            }
            Some(_) if self.local.is_some() => {
                eprintln!(
                    "whooper-review: couldn't read the findings.json of the local review this follows up on, so the prompt shows no earlier findings"
                );
                false
            }
            Some(_) => {
                eprintln!(
                    "whooper-review: couldn't read the submit.json of the review this follows up on, so the prompt shows no posted comments"
                );
                false
            }
            None => false,
        };
        let carried = match &self.carry {
            Some(carry) => prompt::review_carried(
                &self.whooper,
                carry,
                &merge_base,
                self.place
                    .as_ref()
                    .map(|_| (repo.as_str(), head_sha.as_str())),
            )?,
            None => String::new(),
        };

        // The setup script gets the run's paths and changed files, may append KEY=value lines for the
        // run's environment to WHOOPER_SETUP_ENV, and prints what the run can use for the prompt.
        fs::write(work.join("changed.txt"), changed)?;
        let go_cache = self.whooper.go_cache();
        fs::create_dir_all(&go_cache)?;
        let changed = work.join("changed.txt");
        self.env = script_env(&self.run_id, &run, &head, &base, &work, &changed, &go_cache)?;
        let mut setup = "none".to_string();
        self.act(|a| a.end("prepare", None));
        if let Some(mut place) = self.place.take() {
            // The checkouts and the environment's setup command, in the provider's setup environment.
            self.step = "setup".into();
            self.phase("setup");
            self.act(|a| a.start("setup"));
            self.step_log = Some(run.join("setup.log"));
            // The setup's newest line, as it prints, is its step's activity and last output.
            let watch = self.watch.as_ref();
            let noted = |line: &str| {
                if let Some(watch) = watch {
                    watch.output(line);
                }
            };
            // A dependency store of the repo's, when one fits the PR (src/stores.rs), stands for the
            // setup and its snapshot; else the setup runs, and the log says why no store fit.
            let found = (!self.left_out("setup"))
                .then(|| {
                    crate::stores::lookup(
                        &place.name,
                        &repo,
                        place.environment(),
                        &core,
                        &head_sha,
                        &merge_base,
                    )
                })
                .flatten();
            place.keep_early_only(match &found {
                Some(crate::stores::Lookup::Hit(store, _)) => Some(store.snapshot.as_str()),
                _ => None,
            });
            if let Some(found) = &found {
                let record = crate::stores::record(found);
                env_place::update_place(&run, &place.name, |p| {
                    p.insert("store".into(), record);
                })?;
            }
            let prepared = match &found {
                Some(crate::stores::Lookup::Hit(store, pack)) => {
                    self.note("setup", &crate::stores::hit_line(store, pack.len()));
                    place
                        .use_store(&store.snapshot, &store.path, pack, &head_sha, &merge_base)
                        .and_then(|()| {
                            let text = crate::stores::setup_text(store);
                            fs::write(run.join("setup.log"), &text)?;
                            place.note_ran("setup", "store");
                            Ok(text)
                        })
                }
                Some(crate::stores::Lookup::Near(store, pack, why)) => {
                    self.note("setup", &crate::stores::near_line(store, why));
                    let prepared =
                        place.prepare_near(&core, &head_sha, &merge_base, store, pack, &noted);
                    match prepared {
                        Ok((printed, took)) => {
                            let line = crate::stores::topped_line(why, took);
                            self.note("setup", &line);
                            env_place::update_place(&run, &place.name, |p| {
                                if let Some(store) = p.get_mut("store") {
                                    store["topped_up_seconds"] = json!(took.as_secs());
                                    store["line"] = json!(line);
                                }
                            })?;
                            Ok(printed)
                        }
                        // A setup that can't run on top of the store, such as one that makes a
                        // database's data folder from nothing, sets up from the image instead, as
                        // with no store, in what is left of the setup's time, and the log keeps
                        // why; one that ran out of that time ends the review as a setup would.
                        Err(e) if !signals::stopping() && place.setup_time_left() => {
                            let reason =
                                e.message.trim_start_matches("whooper-review: ").to_string();
                            self.note(
                                "setup",
                                &format!(
                                    "store: the top-up failed, so the setup runs from the image: {reason}"
                                ),
                            );
                            let _ = fs::rename(run.join("setup.log"), run.join("setup-top-up.log"));
                            env_place::update_place(&run, &place.name, |p| {
                                if let Some(store) = p.get_mut("store") {
                                    store["top_up_failed"] = json!(reason);
                                }
                            })?;
                            place.prepare(&core, &head_sha, &merge_base, true, &noted)
                        }
                        Err(e) => Err(e),
                    }
                }
                miss => {
                    if let Some(crate::stores::Lookup::Miss(why)) = miss {
                        self.note("setup", &format!("store: miss, {why}"));
                    }
                    place.prepare(
                        &core,
                        &head_sha,
                        &merge_base,
                        !self.left_out("setup"),
                        &noted,
                    )
                }
            };
            // The review's sandbox starts opening now, from the store or the review's snapshot,
            // while this Mac writes the prompt and the steps start.
            if prepared.is_ok() {
                place.open_sandbox(&agent_name);
            }
            self.place = Some(place);
            match prepared {
                Ok(_) if self.left_out("setup") => setup = self.setup_skipped(),
                Ok(printed) => setup = printed,
                Err(e) => {
                    let printed = fsx::read_text(&run.join("setup.log")).unwrap_or_default();
                    let lines = tail(&printed, TAIL_LINES);
                    if !lines.is_empty() {
                        self.failure_detail = Some(("setup.log".into(), lines));
                    }
                    return Err(e);
                }
            }
            self.act(|a| a.end("setup", None));
        } else if self.skips("setup") {
            setup = self.setup_skipped();
            let why = setup.trim_start_matches("skipped: ").to_string();
            self.act(|a| a.skip("setup", &why));
        } else if let Some(script) = self.repo.setup.clone() {
            // What the script leaves running, such as a database the run uses, stays until the teardown
            // script removes it. The run directory keeps what it printed as setup.log. When it fails, its
            // last line on stderr ends the reason, and failure.txt and failure.json keep its last lines.
            let env = self.env.clone();
            let checkout = self.slot.as_ref().map(|s| s.folder.clone());
            let (out, extra) = self.setup(&script, 1, &run, &work, checkout.as_deref(), &env)?;
            setup = out;
            self.env.extend(extra);
            self.set_up = true;
        } else {
            self.act(|a| a.skip("setup", "the repo has no setup script"));
        }
        self.step = "review".into();
        self.step_log = None;
        if !self.skips("connections") {
            self.start_connections()?;
        } else {
            self.skipped("connections");
        }

        // The test-gaps step runs beside the agent (start_test_gaps, below), but for a diff it
        // measures nothing of, when it saves no file and returns at once, and on a provider whose
        // review's sandbox didn't open: the agent then runs in an environment of its own, which no
        // file reaches once it started. Then it runs first, as it did before. The run may change
        // test_gaps.json, so a copy outside the run directory replaces it once the run ends.
        let measures_gaps = !self.skips("gaps");
        // run_put waits for the review's sandbox to open, which the step then says it waited for.
        let opening = std::time::Instant::now();
        let put = match &self.place {
            Some(place) if measures_gaps && crate::gaps::measures(&run) => Some(place.run_put()),
            _ => None,
        };
        let opening = opening.elapsed();
        let gaps_beside = match &put {
            Some(put) => put.is_some(),
            None => measures_gaps && self.place.is_none() && crate::gaps::measures(&run),
        };
        if !measures_gaps {
            self.skipped("test-gaps");
        } else if !gaps_beside {
            self.run_step("test-gaps", "test_gaps.json")?;
        }
        let gaps_saved = !gaps_beside
            && run.join("test_gaps.json").is_file()
            && fs::copy(run.join("test_gaps.json"), work.join("test_gaps.json")).is_ok();

        // The sessions of the agent: one in the run directory, or with several, each in its own folder
        // of it with the review's inputs copied in, its own worktrees, and its own setup script run
        // (src/sessions.rs).
        let mut seats = vec![Seat {
            n: 1,
            folder: run.clone(),
            head: head.clone(),
            base: base.clone(),
            work: work.clone(),
            env: self.env.clone(),
            setup: setup.clone(),
        }];
        if !self.extras.is_empty() {
            seats[0].folder = crate::sessions::dir(&run, 1);
            seats[0].work = work.join("session-1");
            fs::create_dir_all(&seats[0].work)?;
            crate::sessions::prepare(&run, &seats[0].folder, &worktrees)?;
            for i in 0..self.extras.len() {
                let (n, slot_head, slot_base, extra_work) = {
                    let e = &self.extras[i];
                    (e.n, e.slot.head(), e.slot.base(), e.work.clone())
                };
                let folder = crate::sessions::dir(&run, n);
                crate::sessions::prepare(&run, &folder, &self.extras[i].slot.record())?;
                let mut env = script_env(
                    &format!("{}-s{n}", self.run_id),
                    &folder,
                    &slot_head,
                    &slot_base,
                    &extra_work,
                    &changed,
                    &go_cache,
                )?;
                // The teardown script gets the environment even when the setup script fails.
                self.extras[i].env = env.clone();
                let mut setup = "none".to_string();
                if self.skips("setup") {
                    setup = self.setup_skipped();
                } else if let Some(script) = self.repo.setup.clone() {
                    let (n, checkout) = (self.extras[i].n, self.extras[i].slot.folder.clone());
                    let (out, extra) =
                        self.setup(&script, n, &folder, &extra_work, Some(&checkout), &env)?;
                    setup = out;
                    env.extend(extra);
                    self.extras[i].env = env.clone();
                }
                seats.push(Seat {
                    n,
                    folder,
                    head: slot_head,
                    base: slot_base,
                    work: extra_work,
                    env,
                    setup,
                });
            }
            self.step = "review".into();
            self.step_log = None;
            for seat in &mut seats {
                // The agent of each session writes in its own folder.
                seat.env
                    .push(("WHOOPER_RUN".into(), seat.folder.display().to_string()));
            }
        }

        // Review anyway: the user read why an earlier run skipped the PR and asked for the review.
        let forced = if self.item.get("force_full") == Some(&json!(true)) {
            "\n- The user asked for a full review of this PR at this head: review it fully whatever its size or where the work came from, and do not return status `skipped`."
        } else {
            ""
        };
        let review_prompt = prompt::review(
            &self.whooper,
            &repo,
            &agent_name,
            &skills,
            &run.join(crate::skill_source::FOLDER),
            self.place.as_ref().map(env_place::Place::environment),
        )?;
        let stack_lines = crate::request::prompt_lines(&self.item);
        let what = match &self.local {
            Some(local) => local_work(&core, local, &merge_base, &head_sha, &base_ref)?,
            None => String::new(),
        };
        for seat in &seats {
            let folder = &seat.folder;
            let github = match (github_saved, as_of) {
                (false, _) if self.local.is_some() => {
                    "none: local work has no pull request on GitHub".to_string()
                }
                (false, _) => "missing, because the GitHub fetch failed".to_string(),
                (true, Some(t)) => format!(
                    "{}, which holds only what existed before {t}",
                    folder.join("github.json").display()
                ),
                (true, None) => folder.join("github.json").display().to_string(),
            };
            let gaps = if gaps_beside {
                prompt::review_gaps_beside(
                    &folder.join("test_gaps.json"),
                    self.whooper.limits.test_gaps * 60.0,
                    self.place.is_none() && seat.head == head,
                )
            } else if gaps_saved {
                format!(
                    "\n- test_gaps.json: {}, the changed Go, JavaScript, and TypeScript lines no test ran, which Whooper measured before this run started",
                    folder.join("test_gaps.json").display()
                )
            } else {
                String::new()
            };
            // The stack Whooper saved above, when the PR is in one, for the overview's stack_labels.
            let stack_map = match crate::stack::size(folder) {
                n if n > 1 => format!(
                    "\n- {}: {}, the {n} pull requests of this PR's stack, bottom first, as the walkthrough's stack map shows them",
                    crate::stack::FILE,
                    folder.join(crate::stack::FILE).display()
                ),
                _ => String::new(),
            };
            let incremental = match &scope {
                Some((Some(since_head), since, None)) => prompt::review_incremental(
                    since_head,
                    &head_sha,
                    &folder.join(
                        match str_of(&self.item, "kind") == Some(crate::follow_up::KIND) {
                            true => crate::follow_up::PATCH,
                            false => crate::rereview::PATCH,
                        },
                    ),
                    // The follow-up's section says how its patch was made.
                    since.as_ref().filter(|_| !follow_up_saved),
                )?,
                _ => String::new(),
            };
            let follow_up = if follow_up_saved {
                let reply_check = self
                    .reply_check
                    .as_ref()
                    .map(|c| (c.earlier.as_path(), c.posted));
                prompt::review_follow_up(
                    &self.whooper,
                    folder,
                    reply_check,
                    !incremental.is_empty(),
                )?
            } else {
                String::new()
            };
            let subject = match &self.local {
                Some(_) => what.clone(),
                None => format!(
                    "- Pull request: https://github.com/{repo}/pull/{pr}, base {base_ref}. Why it is {}'s work: {}{forced}",
                    self.whooper.login,
                    str_of(&self.item, "reason").unwrap_or(""),
                ),
            };
            let stack = match &self.local {
                Some(_) => String::new(),
                None => prompt::review_stack(
                    &self.whooper,
                    &agent_name,
                    folder,
                    &repo,
                    pr.as_i64().unwrap_or_default(),
                    &head_sha,
                    stack_fetched,
                    self.place.is_some(),
                )?,
            };
            let text = format!(
                "{review_prompt}\n## This run\n\n{subject}\n- Head: {head_sha}, checked out in {}, the working directory.\n- Merge base: {merge_base}, checked out in {}.\n- Run directory: {}. Write log.md and overview.json there.\n- github.json: {github}\n- Repository setup: {}{gaps}{stack_lines}{stack_map}\n{stack}{incremental}{follow_up}{carried}",
                seat.head.display(),
                seat.base.display(),
                folder.display(),
                seat.setup,
            );
            // On a provider the agent finds its files at the environment's paths.
            let text = match &self.place {
                Some(_) => env_place::shown(&text, folder, &seat.head, &seat.base),
                None => text,
            };
            fs::write(folder.join("prompt.md"), text)?;
        }

        // The agent starts now, the test-gaps step beside it.
        if gaps_beside {
            let sessions = seats
                .iter()
                .map(|s| s.folder.clone())
                .filter(|f| *f != run)
                .collect();
            self.start_test_gaps(sessions, put.flatten(), opening)?;
        }
        let minutes = self.whooper.limits.review;
        // On a provider the setup and the agent share the review's time limit.
        let deadline = match &self.place {
            Some(place) => place.deadline(),
            None => std::time::Instant::now() + Duration::from_secs_f64(minutes * 60.0),
        };
        let approvals = self.approvals();
        // A step that ran into the review's sandbox stopped before the agent starts, such as the
        // connections step, has said so (LOST_FILE): the agent then starts in a new one rather
        // than in the stopped one, where it would fail at once.
        if self.place.is_some() {
            self.sandbox_stopped("connections", false);
        }
        let step = self.place.as_ref().map(|p| {
            p.note_ran("agent", "provider");
            p.note_since_start("agent_asked");
            let step = p.step(&seats[0].folder, &skills.all());
            p.note_since_start("agent_placed");
            step
        });
        self.act(|a| a.start("agent"));
        // An agent on a provider that runs once, in an environment of its own, sends its transcript
        // back only once it ends, so its review shows none of its tool calls (activity::Follow); one
        // that runs as a session in the review's sandbox shows them as it goes
        // (agent::live_on_provider).
        let activity =
            (self.activity.as_ref()).filter(|_| step.as_ref().is_none_or(agent::live_on_provider));
        let mut ends: Vec<Ended> = if seats.len() == 1 {
            if let Some(watch) = &self.watch {
                watch.phase("agent", true);
            }
            let seat = &seats[0];
            vec![run_agent(
                &self.whooper,
                &agent_name,
                seat,
                self.watch.as_ref(),
                deadline,
                self.start_overview().as_deref(),
                &approvals,
                step.as_ref(),
                activity.map(|a| (a, "")),
            )?]
        } else {
            // The sessions run at once. Each has a watchdog of its own, which restarts its agent alone;
            // the review's own one shows the step and notifies once the whole review is quiet.
            if let Some(watch) = &self.watch {
                watch.phase("agent", false);
                let mut files = vec![run.clone(), run.join("tmp")];
                files.extend(
                    seats
                        .iter()
                        .flat_map(|s| [s.folder.clone(), s.folder.join("tmp")]),
                );
                watch.watch_files(files);
            }
            let (whooper, agent_name, approvals) = (&self.whooper, agent_name.as_str(), &approvals);
            let watches: Vec<crate::watch::Setup> = seats
                .iter()
                .map(|s| self.watch_setup(s.folder.join(PROGRESS), false))
                .collect();
            let ended: Vec<Result<Ended>> = std::thread::scope(|scope| {
                let running: Vec<_> = seats
                    .iter()
                    .zip(watches)
                    .map(|(seat, setup)| {
                        scope.spawn(move || {
                            let watch = crate::watch::Watch::start(setup);
                            watch.watch_files(vec![seat.folder.clone(), seat.folder.join("tmp")]);
                            watch.phase("agent", true);
                            let prefix = format!("Session {}: ", seat.n);
                            let ended = run_agent(
                                whooper,
                                agent_name,
                                seat,
                                Some(&watch),
                                deadline,
                                None,
                                approvals,
                                None,
                                activity.map(|a| (a, prefix.as_str())),
                            );
                            if let Ok(e) = &ended {
                                eprintln!(
                                    "whooper-review: session {} of the review ended: {e:?}",
                                    seat.n
                                );
                            }
                            ended
                        })
                    })
                    .collect();
                running
                    .into_iter()
                    .map(|t| {
                        t.join().unwrap_or_else(|_| {
                            Err(Exit::new(1, "whooper-review: a session's thread crashed"))
                        })
                    })
                    .collect()
            });
            ended.into_iter().collect::<Result<Vec<Ended>>>()?
        };
        // An agent whose sandbox the provider stopped, as a step beside it can make it run out of
        // memory, ends without findings: it starts again, once, in a new sandbox, with the
        // test-gaps step's file, and a second stop ends the review saying so.
        let found = |run: &Path| fs::metadata(run.join("findings.json")).is_ok_and(|m| m.len() > 0);
        if let [ended] = ends.as_mut_slice()
            && step.as_ref().is_some_and(|s| s.sandbox.is_some())
            && *ended != Ended::Stopped
            && !found(&run)
        {
            match self.sandbox_stopped("agent", true) {
                Some((true, _)) => {
                    self.wait_test_gaps();
                    for cut in ["findings.json", "overview.json"] {
                        let _ = fs::remove_file(run.join(cut));
                    }
                    let again = self.place.as_ref().map(|p| p.step(&run, &skills.all()));
                    let activity = (self.activity.as_ref())
                        .filter(|_| again.as_ref().is_none_or(agent::live_on_provider));
                    *ended = run_agent(
                        &self.whooper,
                        &agent_name,
                        &seats[0],
                        self.watch.as_ref(),
                        deadline,
                        self.start_overview().as_deref(),
                        &approvals,
                        again.as_ref(),
                        activity.map(|a| (a, "")),
                    )?;
                    if *ended != Ended::Stopped
                        && !found(&run)
                        && let Some((_, during)) = self.sandbox_stopped("agent", true)
                    {
                        return Err(die(env_place::stopped_during(&during)));
                    }
                }
                Some((false, during)) => return Err(die(env_place::stopped_during(&during))),
                None => {}
            }
        }
        // The agents ended, and what waits in their approvals' folder is no request of theirs.
        approvals.remove();
        match ends.as_slice() {
            [Ended::TimedOut] => {
                self.act(|a| a.fail("agent", Some("passed its time limit".into())))
            }
            [_] => self.act(|a| a.end("agent", crate::activity::summary("agent", &run))),
            _ => self.act(|a| a.end("agent", None)),
        }
        if ends.contains(&Ended::Stopped) {
            return Err(proc::stopped());
        }
        // The test-gaps step ends before the copy from it replaces what the run left, and before the
        // examples, the checks, and mutation, which change the head's worktree or test_gaps.json.
        self.wait_test_gaps();
        // Only Whooper's own steps fill test_gaps.json and examples.json: the test-gaps step's copy
        // replaces the first, and the examples the run chose move to examples.request.json.
        let _ = remove_any(&run.join("test_gaps.json"));
        if work.join("test_gaps.json").exists() {
            let _ =
                fs::rename(work.join("test_gaps.json"), run.join("test_gaps.json")).or_else(|_| {
                    fs::copy(work.join("test_gaps.json"), run.join("test_gaps.json")).map(|_| ())
                });
        }
        for seat in &seats {
            let folder = &seat.folder;
            if folder.join("examples.json").exists()
                && fs::rename(
                    folder.join("examples.json"),
                    folder.join("examples.request.json"),
                )
                .is_err()
            {
                let _ = remove_any(&folder.join("examples.json"));
            }
            // Checked as soon as the run ends, even one past its time limit, so an overview in
            // findings.json cannot fail the findings' check below.
            if let Err(e) = check_overview(folder) {
                eprintln!("whooper-review: the overview check failed: {}", e.message);
            } else if let Err(e) = save_places_patch(folder, &seat.head, &merge_base, &head_sha) {
                // git's own error output, passed on, says why it failed.
                eprintln!(
                    "whooper-review: saved no places.patch, so the page shows each place's lines from diff.patch{}",
                    if e.message.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", e.message)
                    }
                );
            }
        }
        proc::check()?;
        // With several sessions, their findings merge as soon as they end, so the checks of disputed
        // findings start beside the examples step and the wait for the connections step.
        let merged = match seats.len() {
            1 => None,
            _ => Some(self.merge_findings(&seats, &ends)?),
        };
        let disputes = merged.as_ref().map_or(vec![], |m| m.checks.clone());
        let facts = CheckFacts {
            repo: repo.clone(),
            pr: pr.clone(),
            head_sha: head_sha.clone(),
            merge_base: merge_base.clone(),
        };
        let beside = self.beside.take();
        let checks = self.examples_and_checks(&seats, &disputes, beside, &agent_name, &facts)?;
        if let Some(merged) = merged {
            self.write_merged(merged, &disputes, checks, seats.len())?;
        }
        // After the checks, which may run in the first session's worktrees: mutation changes the head's.
        if !self.skips("mutation") {
            self.run_step("mutation", "survived or caught lines in test_gaps.json")?;
        } else {
            self.skipped("mutation");
        }

        let findings = run.join("findings.json");
        if seats.len() == 1 {
            self.step = "time-limit".into();
            if ends[0] == Ended::TimedOut {
                return Err(die(format!(
                    "the review run passed its {} limit; see {}/stderr.log and the transcript in {}",
                    fsx::limit_text(minutes * 60.0),
                    run.display(),
                    run.display()
                )));
            }
            let Ended::Exited(code) = ends[0] else {
                unreachable!()
            };
            self.step = "findings".into();
            if fs::metadata(&findings).map(|m| m.len()).unwrap_or(0) == 0 {
                return Err(die(format!(
                    "the review run exited {code} without findings; see {}/stderr.log and the transcript in {}",
                    run.display(),
                    run.display()
                )));
            }
        }
        let schema_path = config::root().join("schemas/findings.json");
        let written = fsx::read_json(&findings);
        // Every place, so the log says all a fix needs; a review's session asked its agent to fix
        // them already (agent::recover::fix_up), and a run without one never drops a finding.
        let fits = match &written {
            Some(value) => {
                let problems = crate::status::findings_problems(
                    value,
                    &crate::status::findings_schema()?,
                    "the value",
                );
                if problems.is_empty() {
                    Ok(())
                } else {
                    Err(problems.join("; "))
                }
            }
            None => Err("it is not JSON".to_string()),
        };
        if let Err(e) = fits {
            eprintln!(
                "whooper: {} does not fit {}: {e}",
                findings.display(),
                schema_path.display()
            );
            fs::rename(&findings, run.join("findings.invalid.json"))?;
            return Err(die(
                "the review run's findings.json does not fit the schema",
            ));
        }
        if let Some(check) = &self.reply_check {
            keep_unposted(check, &run)?;
        }
        let written = fsx::read_json(&findings);
        // A left-out candidate that breaks the schema is skipped, not a failed run; whooper show lists
        // each as dropped_problems.
        let (_, problems) = crate::submit::dropped_comments(written.as_ref().unwrap());
        for p in &problems {
            eprintln!(
                "whooper-review: skipped the left-out comment at {}: {}",
                p["at"].as_str().unwrap_or_default(),
                p["reason"].as_str().unwrap_or_default()
            );
        }
        if let Some(carry) = &self.carry {
            match crate::carried::finish(carry, &run, written.as_ref().unwrap()) {
                Ok(n) => {
                    eprintln!(
                        "whooper-review: carried in {} from review {}",
                        fsx::plural(n, "draft comment", "draft comments"),
                        fsx::name_of(&carry.source)
                    );
                    // With their fixes that still apply, which the fixer then doesn't make again.
                    let clone = config::repo_clone(str_of(&self.item, "repo").unwrap_or_default());
                    match crate::fixes::carry(&clone, &run, &carry.source) {
                        Ok(0) => {}
                        Ok(n) => eprintln!(
                            "whooper-review: carried in {} from review {}",
                            fsx::plural(n, "fix", "fixes"),
                            fsx::name_of(&carry.source)
                        ),
                        Err(e) => eprintln!(
                            "whooper-review: couldn't carry the fixes of review {}: {}",
                            fsx::name_of(&carry.source),
                            e.message
                        ),
                    }
                }
                Err(e) => eprintln!(
                    "whooper-review: couldn't save the drafts carried from review {}: {e}",
                    fsx::name_of(&carry.source)
                ),
            }
        }
        if !run.join("log.md").is_file() {
            eprintln!("whooper-review: the run wrote no log.md");
        }
        if self.local.is_some() {
            return Ok(());
        }
        // Without the PR's head now, as when gh fails, the record says done at the reviewed head.
        let head_now = Command::new("gh")
            .args([
                "api",
                &format!("repos/{repo}/pulls/{pr}"),
                "--jq",
                ".head.sha",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn_locked()
            .and_then(std::process::Child::wait_with_output)
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        proc::check()?;
        let item = read_object(&run.join("run.json")).unwrap_or_else(|| self.item.clone());
        // What ran on the provider, for the page's log.
        if self.place.is_some()
            && let Some(section) = env_place::ran_where(&run)
        {
            let log = run.join("log.md");
            let text = fsx::read_text(&log).unwrap_or_default();
            fs::write(&log, format!("{}\n{section}", text.trim_end()))?;
        }
        write_record(&state, &item, "done")?;
        self.done = true;
        if !head_now.is_empty() && head_now != head_sha {
            mark_new_commits(&state, &item, &head_now)?;
            if crate::request::runs_once(&item) {
                eprintln!(
                    "whooper-review: the PR's head is now {head_now}; it was requested to run once, so nothing reviews the new commits"
                );
            } else {
                eprintln!(
                    "whooper-review: the PR's head is now {head_now}; the next round reviews the new commits"
                );
            }
        }
        Ok(())
    }

    /// A stacked PR whose parent's head moved since it was queued diffs from the parent's head now
    /// (base_change::refresh) only when the PR's head has that commit, as after a restack onto new
    /// parent commits. A parent amended or rebased before the PR was restacked has a head the PR's
    /// history lacks, so the merge base with it would be older than the parent's changes and the
    /// diff would show them: the review diffs from the pinned head, which the PR's head still has.
    fn keep_pin_when_parent_was_rewritten(&mut self, core: &Path) -> Result<()> {
        let change = self.item.get(crate::base_change::FIELD);
        let Some(pinned) = change
            .filter(|c| c.get("parent_moved") == Some(&json!(true)))
            .and_then(|c| c.get("pinned"))
            .and_then(Value::as_str)
            .map(String::from)
        else {
            return Ok(());
        };
        let head = format!("refs/whooper/{}/head", self.run_id);
        let base = format!("refs/whooper/{}/base", self.run_id);
        let has = |commit: &str| {
            git(core)
                .args(["merge-base", "--is-ancestor", commit, &head])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status_locked()
                .is_ok_and(|s| s.success())
        };
        if has(&base) || !has(&pinned) {
            return Ok(());
        }
        checked(git(core).args(["update-ref", &base, &pinned]))?;
        self.item.insert("base_sha".into(), json!(pinned));
        if let Some(change) = self
            .item
            .get_mut(crate::base_change::FIELD)
            .and_then(Value::as_object_mut)
        {
            change.insert("base_sha".into(), json!(pinned));
            change.insert("kept_pin".into(), json!(true));
        }
        eprintln!(
            "whooper-review: the parent's new head isn't in the PR's history yet, so the review diffs from its head when queued, {}",
            &pinned[..pinned.len().min(7)]
        );
        Ok(())
    }

    /// Cleans up however the review ended: a review that did not finish saves why, counts as a
    /// failure, and goes on the recheck list first, so that holds even when the cleanup is cut short;
    /// then the teardown script runs, and the worktrees go, and the lock with the work folder.
    fn cleanup(self, result: Result<()>) -> Result<()> {
        let result = match result {
            Err(e) if signals::stopping() && e.code != 130 => Err(proc::stopped()),
            other => other,
        };
        if let Err(e) = &result {
            if !e.message.is_empty() {
                eprintln!("{}", e.message);
            }
            let generated = self.generated_note();
            if let Some(note) = &generated {
                eprintln!("whooper-review: {note}");
            }
            // The steps still running end as failed, with the first line of why.
            let why = match e.message.lines().next() {
                _ if e.code == 130 => "stopped",
                Some(line) if !line.is_empty() => line.trim_start_matches("whooper-review: "),
                _ => "failed",
            };
            self.act(|a| a.fail_open(why));
            // A review that failed before its agent started, as when the base branch it fetches is
            // gone, may have lost a race with GitHub merging or closing the PR, and then nothing is left
            // to review, which is no failure.
            if e.code != 130
                && self.has_run
                && self.local.is_none()
                && matches!(self.step.as_str(), "fetch" | "prepare" | "setup")
                && let Some(state_on_github) = self.closed_on_github()
            {
                self.not_reviewed(&state_on_github);
                self.finish();
                return Ok(());
            }
            // A provider with no room for the review's environments is no failure: the review waits
            // for a later round, on the recheck list, its record's failures as they were, with
            // waiting.json written after the list, so its row reads no rerun the user queued.
            if e.code == env_place::QUOTA && self.local.is_none() {
                let state = &self.whooper.state;
                let _ = write_record(state, &self.item, "waiting");
                if !crate::intent::parked(
                    state,
                    str_of(&self.item, "repo").unwrap_or_default(),
                    self.item.get("pr").and_then(Value::as_i64).unwrap_or(0),
                ) {
                    let _ = list_failed(state, &self.item);
                }
                if self.has_run {
                    let cause = failure_cause("quota", "");
                    let _ = eevee_os::fs::write_atomic(
                        &self.run.join("waiting.json"),
                        cause.to_string().as_bytes(),
                        0o600,
                    );
                }
                self.finish();
                return Err(Exit::new(e.code, ""));
            }
            let stopped_by_user = self.run.join(STOPPED_BY_USER).exists();
            let reason = if e.code == 130 && stopped_by_user {
                "you stopped the review; the next round retries it, as any failed review"
                    .to_string()
            } else if e.code == 130 {
                "the review was interrupted".to_string()
            } else if let Some(reason) = e.message.strip_prefix("whooper-review: ") {
                reason.to_string()
            } else {
                UNEXPECTED.to_string()
            };
            let reason = match generated {
                Some(note) => format!("{reason}\n{note}"),
                None => reason,
            };
            let mut this = self;
            if e.code == 130 {
                this.step = if stopped_by_user {
                    "stopped"
                } else {
                    "interrupted"
                }
                .into();
                this.step_log = None;
            }
            if this.has_run && !this.run.join("failure.txt").exists() {
                this.save_failure(&reason);
            }
            // A local review has no PR record, and no round retries it.
            if this.local.is_none() {
                let _ = write_record(&this.whooper.state, &this.item, "failed");
            }
            // A review the user parked is not retried; any other PR's, one the user stopped too, goes
            // on the recheck list. A local review has no PR to park or retry.
            if this.local.is_none()
                && !crate::intent::parked(
                    &this.whooper.state,
                    str_of(&this.item, "repo").unwrap_or_default(),
                    this.item.get("pr").and_then(Value::as_i64).unwrap_or(0),
                )
            {
                let _ = list_failed(&this.whooper.state, &this.item);
            }
            this.finish();
            return Err(Exit::new(e.code, ""));
        }
        // Its findings and its PR's record are written, so the page, the round, and every other reader
        // of what runs take the review as ended while its teardown and cleanup go on, holding the lock
        // until they end (status::FINISHING). Its watchdog stops, so the page shows no step after.
        let mut this = self;
        // A review that starts fixes holds its review slot from here on (fixing::hold), so the round
        // starts no other review in its place before the fix agent's ask began.
        let fixes = this.done.then(|| this.wants_fixes()).flatten();
        if fixes.is_some()
            && let Err(e) = crate::fixing::hold(&this.whooper.state, &this.run_id)
        {
            eprintln!(
                "whooper-review: couldn't hold a slot for the fix agent: {}",
                e.message
            );
        }
        let _ = fs::write(this.lock.join(crate::status::FINISHING), "");
        drop(this.watch.take());
        // A check the fix agent runs before the review handed its sandbox over waits for it.
        if this.place.as_ref().is_some_and(|p| p.keeps_sandbox())
            && let Some(pr) = this.item.get("pr").and_then(Value::as_i64)
            && this.local.is_none()
        {
            let repo = str_of(&this.item, "repo").unwrap_or_default();
            crate::kept::pending(&this.whooper.state, repo, pr);
        }
        // After FINISHING, since an ask refuses a review that still runs (status::running_runs).
        if let Some(comments) = fixes {
            this.start_fixes(comments);
        }
        this.finish();
        result
    }

    /// Whether the review starts its first fix generation, as whooper fixes does, once its findings
    /// are final: not when [fixes] auto is off, the review is local work or a reply check, was
    /// submitted, or no included comment takes a fix; nor, saying so, when the review is stopping.
    /// Returns the comments it fixes (fixes::wanted).
    fn wants_fixes(&self) -> Option<Vec<Value>> {
        let comments = (self.whooper.fixes_auto
            && self.local.is_none()
            && self.reply_check.is_none()
            && !self.run.join("submit.json").exists())
        .then(|| crate::fixes::wanted(&self.run))
        .filter(|c| !c.is_empty())?;
        if signals::stopping() {
            eprintln!("whooper-review: no automatic fixes: the review is stopping");
            return None;
        }
        Some(comments)
    }

    /// Starts the fix generation of comments wants_fixes asks for, and marks the fix agent's chat, which
    /// holds the review slot fixing::hold held, or lets the slot go when none starts. On this Mac, the
    /// fix conversation gets the review's checkout, with what the setup script installed and left
    /// running (ask_workspace::hand_over), so the agent starts warm; without it, as on a provider, the
    /// chat prepares a swarm folder of its own. A failure only says why: the review is done. A checkout
    /// handed over for a chat that failed to start is let go at once, its services stopped
    /// (ask_workspace::release), rather than once idle.
    fn start_fixes(&mut self, comments: Vec<Value>) {
        let state = self.whooper.state.clone();
        // The reason without the command's name, such as whooper-fixes:.
        let why = |e: Exit| {
            let message = e.message.trim();
            match message.split_once(": ") {
                Some((name, rest)) if name.starts_with("whooper") => rest.to_string(),
                _ => message.to_string(),
            }
        };
        let n = match crate::config::fixes_local()
            .and_then(|()| crate::fixes::reserve(&self.run, comments))
        {
            Ok((n, _)) => n,
            Err(e) => {
                crate::fixing::clear(&state, &self.run_id);
                return eprintln!("whooper-review: no automatic fixes: {}", why(e));
            }
        };
        let mut handed_to = None;
        if self.place.is_none()
            && let Some(slot) = &self.slot
        {
            // The head and merge base as the review checked them out, without what its steps
            // changed there; ignored files, such as installed packages and build output, stay.
            let head_sha = str_of(&self.item, "head_sha").unwrap_or("HEAD");
            let ran = fsx::read_object(&self.run.join("run.json")).unwrap_or_default();
            let merge_base = str_of(&ran, "merge_base");
            let env = if self.set_up {
                self.env.clone()
            } else {
                vec![]
            };
            let repo = str_of(&self.item, "repo").unwrap_or_default();
            let restored = checkouts::restore(&slot.head(), head_sha)
                && merge_base.is_some_and(|base| checkouts::restore(&slot.base(), base));
            // The fix conversation's folder runs the teardown script for the services it takes
            // over, so none is left pending here; should the hand-over fail, the review's cleanup
            // still runs it, and only a stop that kills the review first leaves them running.
            if restored {
                crate::cleanups::unpend(&slot.folder);
            }
            let handed = match restored {
                true => crate::ask_workspace::hand_over(
                    &self.whooper,
                    repo,
                    &self.run_id,
                    n,
                    slot,
                    &env,
                ),
                false => Err(Exit::new(
                    1,
                    "its head or merge base couldn't be put back as committed",
                )),
            };
            match handed {
                Ok(folder) => {
                    self.handed_over = true;
                    handed_to = Some(folder);
                }
                Err(e) => eprintln!(
                    "whooper-review: no automatic fixes in the review's checkout: {}",
                    why(e)
                ),
            }
        }
        match crate::fixes::launch(&self.whooper, &self.run, &self.run_id, n) {
            Ok(chat) => {
                // Without its mark, the hold stays, and counts the fixer while this review runs.
                if let Err(e) = crate::fixing::mark(&state, &self.run_id, &chat) {
                    eprintln!(
                        "whooper-review: couldn't mark the fix agent's chat {chat}: {}",
                        why(e)
                    );
                }
                eprintln!("whooper-review: started fixing in chat {chat}");
            }
            Err(e) => {
                crate::fixing::clear(&state, &self.run_id);
                if let Some(folder) = handed_to {
                    crate::ask_workspace::release(&self.whooper, &folder, &self.run_id, n);
                }
                eprintln!("whooper-review: no automatic fixes: {}", why(e));
            }
        }
    }

    /// Merges the findings of the sessions of a review with several (src/sessions.rs), reading each
    /// one's findings.json; the merge lists the disputed findings a check must settle (write_merged).
    /// Fails when no session left findings that fit, with the first session's reason.
    fn merge_findings(
        &mut self,
        seats: &[Seat],
        ends: &[Ended],
    ) -> Result<crate::sessions::Merged> {
        let minutes = self.whooper.limits.review;
        let schema = crate::status::findings_schema()?;
        let mut sessions = vec![];
        for (seat, ended) in seats.iter().zip(ends) {
            let findings = seat.folder.join("findings.json");
            let read = match ended {
                Ended::TimedOut => Err(format!(
                    "the review run passed its {} limit",
                    fsx::limit_text(minutes * 60.0)
                )),
                Ended::Exited(code) if fs::metadata(&findings).map_or(0, |m| m.len()) == 0 => {
                    Err(format!("the review run exited {code} without findings"))
                }
                _ => fsx::read_json(&findings)
                    .ok_or_else(|| "it is not JSON".to_string())
                    .and_then(|v| {
                        crate::status::check_findings(&v, &schema, "the value").map(|()| v)
                    })
                    .map_err(|e| {
                        let _ = fs::rename(&findings, seat.folder.join("findings.invalid.json"));
                        format!("the review run's findings.json does not fit the schema: {e}")
                    }),
            };
            if let Err(why) = &read {
                eprintln!(
                    "whooper-review: session {} failed: {why}; see {}",
                    seat.n,
                    seat.folder.display()
                );
            }
            sessions.push(crate::sessions::Session {
                n: seat.n,
                failure: read.as_ref().err().cloned(),
                result: read.ok(),
            });
        }
        let same = self.judge_near_pairs(&sessions);
        let Some(merged) = crate::sessions::merge(same.as_deref(), &sessions) else {
            self.step = if ends[0] == Ended::TimedOut {
                "time-limit"
            } else {
                "findings"
            }
            .into();
            return Err(die(format!(
                "every session of the review failed; session 1: {}; see {}/stderr.log and the transcript there",
                sessions[0].failure.as_deref().unwrap_or("no findings"),
                seats[0].folder.display()
            )));
        };
        Ok(merged)
    }

    /// Asks the poll job's AI, on its cheap poll model with no tools, which of the nearby findings of
    /// different sessions that aren't at one place with one kind (sessions::near_pairs) are the same
    /// comment, and returns those pairs of prefixed IDs. Its prompt, answer, and transcript stay in the
    /// sessions folder as same-findings.*. A run that fails, passes JUDGE_LIMIT, or answers out of
    /// shape gives None, and says why, and the title rule decides (sessions::same_finding).
    fn judge_near_pairs(
        &self,
        sessions: &[crate::sessions::Session],
    ) -> Option<Vec<(String, String)>> {
        let pairs = crate::sessions::near_pairs(sessions);
        if pairs.is_empty() {
            return Some(vec![]);
        }
        let prefix = self.run.join(crate::sessions::DIR).join("same-findings");
        let (prompt, answer) = (
            prefix.with_extension("prompt.md"),
            prefix.with_extension("answer.json"),
        );
        let schema = config::root().join("schemas/same-findings.json");
        let agent = self.whooper.agent("poll");
        let judged = (|| -> Result<Vec<(String, String)>> {
            fs::write(&prompt, prompt::same_findings(&pairs)?)?;
            let ended = agent::run(
                &self.whooper,
                &agent,
                &agent::Job::Judge {
                    prompt: &prompt,
                    answer: &answer,
                    prefix: &prefix,
                    schema: &schema,
                },
                JUDGE_LIMIT,
                None,
                &[],
            )?;
            if ended != Ended::Exited(0) {
                return Err(Exit::new(1, format!("the run ended {ended:?}")));
            }
            let answered =
                fsx::read_json(&answer).ok_or_else(|| Exit::new(1, "it left no JSON answer"))?;
            let fits = fsx::read_json(&schema).unwrap_or_default();
            crate::schema::check(&answered, &fits, "the answer").map_err(|e| Exit::new(1, e))?;
            let same: Vec<(String, String)> = answered["pairs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["same"] == json!(true))
                .filter_map(|p| {
                    let i: usize = p["id"].as_str()?.strip_prefix('p')?.parse().ok()?;
                    let (a, b) = pairs.get(i.checked_sub(1)?)?;
                    Some((a["id"].as_str()?.to_string(), b["id"].as_str()?.to_string()))
                })
                .collect();
            Ok(same)
        })();
        match judged {
            Ok(same) => {
                eprintln!(
                    "whooper-review: {agent}'s poll model found {} of {} nearby comment pairs the same",
                    same.len(),
                    pairs.len()
                );
                Some(same)
            }
            Err(e) => {
                eprintln!(
                    "whooper-review: couldn't ask {agent} which nearby comments are the same, so their titles decide: {}; see {}.*",
                    e.message,
                    prefix.display()
                );
                None
            }
        }
    }

    /// Runs each session's examples step and then the checks that fall to it, the sessions at once,
    /// while this thread waits for the connections step, beside; returns the checks' answers in the
    /// order of disputes. Check i runs in session i's worktrees, counting round the sessions, which sit
    /// idle once their agents end, so two sessions check two disputes at once and a third waits for the
    /// first session; each check follows its session's examples step, which builds the code in those
    /// worktrees, so a check's probe edits there cannot reach the examples' results.
    fn examples_and_checks(
        &self,
        seats: &[Seat],
        disputes: &[crate::sessions::Dispute],
        beside: Option<Beside>,
        agent_name: &str,
        facts: &CheckFacts,
    ) -> Result<Vec<crate::sessions::Check>> {
        let mut watches: Vec<Option<crate::watch::Setup>> = (1..=disputes.len())
            .map(|i| {
                Some(self.watch_setup(
                    crate::sessions::check_dir(&self.run, i).join(PROGRESS),
                    false,
                ))
            })
            .collect();
        let ran: Vec<Result<Vec<(usize, crate::sessions::Check)>>> = std::thread::scope(|scope| {
            let running: Vec<_> = seats
                .iter()
                .enumerate()
                .map(|(k, seat)| {
                    let mine: Vec<_> = disputes
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| i % seats.len() == k)
                        .map(|(i, dispute)| (i, dispute, watches[i].take().unwrap()))
                        .collect();
                    scope.spawn(move || {
                        if !self.skips("examples") {
                            // Each session's examples fold into one row, its lines labeled.
                            let label = match seats.len() {
                                1 => String::new(),
                                _ => format!("Session {}: ", seat.n),
                            };
                            self.run_step_in("examples", &seat.folder, "examples.json", &label)?;
                        } else {
                            self.skipped("examples");
                        }
                        mine.into_iter()
                            .map(|(i, dispute, watch)| {
                                let check = self.check_dispute(
                                    i + 1,
                                    dispute,
                                    seat,
                                    agent_name,
                                    facts,
                                    watch,
                                )?;
                                Ok((i, check))
                            })
                            .collect()
                    })
                })
                .collect();
            if let Some(beside) = beside {
                self.phase("connections");
                beside.end(false);
            }
            // Each check has a watchdog of its own; the review's counts a change in their folders as
            // activity, so it shows the step and notifies only once the whole review is quiet.
            if let Some(watch) = self.watch.as_ref().filter(|_| !disputes.is_empty()) {
                watch.phase("check", false);
                watch.watch_files(
                    (1..=disputes.len())
                        .map(|i| crate::sessions::check_dir(&self.run, i))
                        .flat_map(|f| [f.join("tmp"), f])
                        .collect(),
                );
            }
            running
                .into_iter()
                .map(|t| {
                    t.join().unwrap_or_else(|_| {
                        Err(Exit::new(1, "whooper-review: a session's thread crashed"))
                    })
                })
                .collect()
        });
        let mut checks: Vec<(usize, crate::sessions::Check)> = vec![];
        for answers in ran {
            checks.extend(answers?);
        }
        checks.sort_by_key(|(i, _)| *i);
        Ok(checks.into_iter().map(|(_, check)| check).collect())
    }

    /// Settles each of disputes by its check's answer in checks, and writes the review's findings.json,
    /// sessions.json, and log.md, and the shown session's overview, places, and examples, at the run's
    /// top level, where every reader of a review finds them.
    fn write_merged(
        &self,
        mut merged: crate::sessions::Merged,
        disputes: &[crate::sessions::Dispute],
        checks: Vec<crate::sessions::Check>,
        sessions: usize,
    ) -> Result<()> {
        let run = &self.run;
        for (dispute, check) in disputes.iter().zip(checks) {
            let id = dispute.finding["id"].as_str().unwrap_or_default();
            crate::sessions::settle(&mut merged, id, check);
        }
        let shown = crate::sessions::dir(run, merged.shown);
        for name in [
            "overview.json",
            "overview.invalid.json",
            "places.patch",
            "examples.json",
        ] {
            if shown.join(name).is_file() {
                fs::copy(shown.join(name), run.join(name))?;
            }
        }
        fs::write(
            run.join("log.md"),
            crate::sessions::log(run, &merged, sessions),
        )?;
        eevee_os::fs::write_atomic(
            &run.join(crate::sessions::RECORD),
            fsx::pretty(&merged.record).as_bytes(),
            0o600,
        )?;
        eevee_os::fs::write_atomic(
            &run.join("findings.json"),
            fsx::pretty(&merged.result).as_bytes(),
            0o600,
        )?;
        eprintln!(
            "whooper-review: merged {} sessions into {}; the page shows session {}",
            sessions,
            fsx::plural(
                merged.result["findings"].as_array().map_or(0, Vec::len),
                "finding",
                "findings"
            ),
            merged.shown
        );
        Ok(())
    }

    /// Runs check i, a short session of the review's agent that gets only one disputed finding and the
    /// reason another session left it out, and must run a probe to settle it, in seat's worktrees with
    /// their tracked files put back as committed (what setup installed stays), and its own folder of the
    /// run directory, with a watchdog of its own from watch, which restarts its agent alone. It answers
    /// valid or invalid with its evidence; it does not judge or rewrite the reviews.
    fn check_dispute(
        &self,
        i: usize,
        dispute: &crate::sessions::Dispute,
        seat: &Seat,
        agent_name: &str,
        facts: &CheckFacts,
        watch: crate::watch::Setup,
    ) -> Result<crate::sessions::Check> {
        let folder = crate::sessions::check_dir(&self.run, i);
        crate::sessions::prepare(
            &self.run,
            &folder,
            &json!({"head": seat.head, "base": seat.base}),
        )?;
        // The session's edits go, and its untracked files, such as a test it copied into the base
        // worktree, which would break the check's own runs there; ignored files, such as installed
        // packages, stay.
        for tree in [&seat.head, &seat.base] {
            for args in [&["checkout", "--quiet", "--", "."][..], &["clean", "-fdq"]] {
                let _ = git(tree)
                    .args(args)
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .status_locked();
            }
        }
        let text = format!(
            "{}\n## This run\n\n- Pull request: https://github.com/{}/pull/{}.\n- Head: {}, checked out in {}, the working directory.\n- Merge base: {}, checked out in {}.\n- Run directory: {}. Write log.md there.\n- Repository setup: {}\n",
            prompt::verify(&self.whooper, agent_name, dispute)?,
            facts.repo,
            facts.pr,
            facts.head_sha,
            seat.head.display(),
            facts.merge_base,
            seat.base.display(),
            folder.display(),
            seat.setup
        );
        fs::write(folder.join("prompt.md"), text)?;
        let work = self.work.join(format!("check-{i}"));
        fs::create_dir_all(&work)?;
        let mut env = seat.env.clone();
        env.push(("WHOOPER_RUN".into(), folder.display().to_string()));
        let checker = Seat {
            n: 0,
            folder: folder.clone(),
            head: seat.head.clone(),
            base: seat.base.clone(),
            work,
            env,
            setup: String::new(),
        };
        let watch = crate::watch::Watch::start(watch);
        watch.watch_files(vec![folder.clone(), folder.join("tmp")]);
        watch.phase("check", true);
        self.act(|a| a.start("check"));
        let deadline = std::time::Instant::now() + CHECK_LIMIT;
        let ended = run_agent(
            &self.whooper,
            agent_name,
            &checker,
            Some(&watch),
            deadline,
            None,
            &self.approvals(),
            None,
            None,
        )?;
        let id = dispute.finding["id"].as_str().unwrap_or_default();
        let schema = crate::status::findings_schema()?;
        let check = match ended {
            Ended::Stopped => return Err(proc::stopped()),
            Ended::TimedOut => crate::sessions::Check {
                valid: None,
                evidence: format!(
                    "the check passed its {}-minute limit",
                    CHECK_LIMIT.as_secs() / 60
                ),
            },
            _ => match fsx::read_json(&folder.join("findings.json"))
                .filter(|v| crate::status::check_findings(v, &schema, "the value").is_ok())
            {
                Some(result) => crate::sessions::read_check(&result),
                None => crate::sessions::Check {
                    valid: None,
                    evidence: "the check left no findings.json that fits the schema".into(),
                },
            },
        };
        let found = match check.valid {
            Some(true) => "it holds",
            Some(false) => "it does not hold",
            None => "the check could not tell",
        };
        // The check row folds every check, so its line starts with the finding's, as a session's
        // agent lines start with the session's.
        eprintln!("whooper-review: checked the disputed finding {id}: {found}");
        self.act(|a| a.line("check", &format!("Check {id}: {found}")));
        self.act(|a| a.end("check", None));
        Ok(check)
    }

    /// What GitHub says of the PR now (crate::sync::look), or None when the look fails, which says why.
    fn look(&self) -> Option<crate::sync::Look> {
        let settings = config::read_sync(&self.whooper.values).ok()?;
        let asked = crate::sync::Asked {
            repo: str_of(&self.item, "repo")?.to_string(),
            pr: self.item.get("pr").and_then(Value::as_i64)?,
            base_ref: str_of(&self.item, "base_ref").unwrap_or("").to_string(),
            activity: false,
        };
        match crate::sync::look(&self.whooper.state, &settings, &[asked]) {
            Ok(found) => found.into_iter().next(),
            Err(why) => {
                eprintln!("whooper-review: couldn't look at the PR on GitHub: {why}");
                None
            }
        }
    }

    /// After a failed fetch, looks at the PR on GitHub once, notes its state in looked, and points the
    /// work item at the base GitHub has now (crate::base_change::refresh); returns whether that changed
    /// what the review fetches as its base, so a fetch again may work.
    fn look_again(&mut self) -> bool {
        let look = self.look();
        self.looked = Some(
            look.as_ref()
                .map(|l| l.state.clone())
                .filter(|s| s != "open"),
        );
        let Some(look) = look.filter(|l| l.state == "open") else {
            return false;
        };
        let base_of =
            |item: &Object| (item.get("base_ref").cloned(), item.get("base_sha").cloned());
        let before = base_of(&self.item);
        if let Some(note) = crate::base_change::refresh(&mut self.item, &look.base) {
            eprintln!("whooper-review: {note}");
        }
        let changed = before != base_of(&self.item);
        if changed {
            eprintln!("whooper-review: fetching again against the base GitHub has now");
        }
        changed
    }

    /// GitHub's state of the PR now, merged or closed, once it is no longer open; None while it is open
    /// or when the look fails, which says why. The look the review took after its fetch failed answers,
    /// so GitHub is asked once.
    fn closed_on_github(&self) -> Option<String> {
        match &self.looked {
            Some(state) => state.clone(),
            None => self.look().map(|l| l.state).filter(|s| s != "open"),
        }
    }

    /// Leaves the review of a PR GitHub merged or closed, state_on_github, before the review got its
    /// commits as not reviewed: NOT_REVIEWED in the run directory and no failure, a record that says
    /// not_reviewed and counts no failure, and the PR off the recheck list, as select takes a merged or
    /// closed PR's item off it.
    fn not_reviewed(&self, state_on_github: &str) {
        let state = &self.whooper.state;
        let _ = eevee_os::fs::write_atomic(
            &self.run.join(NOT_REVIEWED),
            json!({"state": state_on_github}).to_string().as_bytes(),
            0o600,
        );
        let _ = write_record(state, &self.item, "not_reviewed");
        let _ = crate::work::unlist(state, &self.item);
        eprintln!(
            "whooper-review: GitHub {state_on_github} {} before the review started, so there is nothing to review",
            crate::round::pr_of(&self.item)
        );
    }

    fn finish(mut self) {
        // A review that stopped before its connections step ended stops the step before its worktrees go.
        if let Some(beside) = self.beside.take() {
            beside.end(true);
        }
        if let Some((gaps, _)) = self.gaps.take() {
            gaps.end(true);
        }
        // A stop the provider's watch didn't see yet starts the cleanup that outlives the review.
        if let Some(place) = &self.place {
            place.reap_if_stopping();
        }
        // From now on a signal stops only the teardown script, so it cannot cut the cleanup short.
        signals::clear();
        // The snapshot, and any environment of the review's a provider still has, go first.
        // The review's sandbox's teardown shows as the teardown step, with the sandbox's peak memory.
        if let Some(place) = self.place.take() {
            let sandbox = place.sandbox().is_some() && !signals::stopping();
            if sandbox {
                self.act(|a| a.start("teardown"));
            }
            let peak = place.end();
            if sandbox {
                self.act(|a| a.end("teardown", peak));
            }
        }
        // Each session whose setup script got its environment, the first's in the run directory, with
        // its number and checkout folder; but the first's when the review handed its checkout to the
        // fix conversation, which took those services with it.
        let first = self.slot.as_ref().map(|s| s.folder.clone());
        let mut torn = vec![(
            self.run.clone(),
            self.work.clone(),
            if self.handed_over {
                vec![]
            } else {
                self.env.clone()
            },
            1,
            first,
        )];
        torn.extend(self.extras.iter().map(|e| {
            (
                crate::sessions::dir(&self.run, e.n),
                e.work.clone(),
                e.env.clone(),
                e.n,
                Some(e.slot.folder.clone()),
            )
        }));
        // A local review that left out the setup script has nothing for the teardown script to remove.
        let teardown = self.repo.teardown.as_ref().filter(|_| !self.skips("setup"));
        if let Some(teardown) = teardown {
            for (folder, work, env, n, checkout) in
                torn.iter().filter(|(_, _, env, ..)| !env.is_empty())
            {
                self.phase("teardown");
                self.act(|a| a.start("teardown"));
                // The session's folder keeps what it printed as teardown.log. One that fails or runs
                // over its limit is recorded, so the page's Processes tab can run it again.
                let ended = self.run_repo_script(
                    teardown,
                    "teardown",
                    folder,
                    work,
                    env,
                    Some(crate::cleanups::LIMIT),
                );
                let why = match ended {
                    Ok((0, out, err)) => {
                        eprint!("{out}{err}");
                        None
                    }
                    Ok((code, out, err)) => {
                        eprint!("{out}{err}");
                        crate::cleanups::why(Ended::Exited(code))
                    }
                    Err(e) if e.message.is_empty() => Some("was stopped".to_string()),
                    Err(e) => Some(e.message),
                };
                match &why {
                    Some(why) => self.act(|a| a.fail("teardown", Some(why.clone()))),
                    None => self.act(|a| a.end("teardown", None)),
                }
                if let Some(why) = why {
                    let log = folder.join("teardown.log");
                    eprintln!(
                        "whooper-review: {} {why}; see {}",
                        teardown.display(),
                        log.display()
                    );
                    if let Some(checkout) = checkout {
                        crate::cleanups::record(
                            &self.teardown_cleanup(*n, teardown, env, checkout, &log),
                            &why,
                        );
                    }
                }
                if let Some(checkout) = checkout {
                    crate::cleanups::unpend(checkout);
                }
                signals::clear();
            }
        }
        self.phase("cleanup");
        self.act(|a| a.start("cleanup"));
        let core = &self.repo.clone;
        // Under the clone's flock, as the review's checkouts; a new stop meanwhile, or another command
        // that holds the flock for CLEANUP_LOCK_WAIT, cleans them without it, so a review that is done
        // ends: what git then fails to clean, the next review to take the folder cleans. The checkout
        // folder stays for the next review, cleaned back to its commits, and its flock goes with the
        // review.
        // A review that found no clone has no checkouts to clean, and no lock to wait for.
        let has_clone = core.join(".git").is_dir();
        let clone_lock = has_clone
            .then(|| lock::clone_write_for(&core.join(".git"), CLEANUP_LOCK_WAIT))
            .flatten();
        if has_clone && clone_lock.is_none() && !signals::stopping() {
            eprintln!(
                "whooper-review: another command held the lock on {} for {} minutes, so the review cleaned its worktrees without it",
                core.display(),
                CLEANUP_LOCK_WAIT.as_secs() / 60
            );
        }
        for slot in self
            .slot
            .iter()
            .filter(|_| !self.handed_over)
            .chain(self.extras.iter().map(|e| &e.slot))
        {
            checkouts::clean(core, &slot.head());
            checkouts::clean(core, &slot.base());
        }
        for tree in ["head", "base", crate::follow_up::REF]
            .into_iter()
            .chain(crate::carried::REFS)
        {
            let _ = git(core)
                .args([
                    "update-ref",
                    "-d",
                    &format!("refs/whooper/{}/{tree}", self.run_id),
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status_locked();
        }
        // tmp/, and the folders the agent made for scratch, such as a Terraform provider cache.
        for folder in crate::clean::review_folders(&self.run) {
            let _ = fsx::remove_all(&folder);
        }
        let _ = &self.item_path;
        self.act(|a| a.end("cleanup", None));
        // The watchdog stops before the lock goes, so no progress.json is written after.
        drop(self.watch.take());
        drop(self.held.take());
    }
}

/// What a local review's prompt says of the work in place of a PR: that it is local work, its branch
/// and checkout, that it has no description or comments yet, and its commits since the merge base,
/// oldest first, with a snapshot of uncommitted changes last.
fn local_work(
    core: &Path,
    local: &Local,
    merge_base: &str,
    head_sha: &str,
    base_ref: &str,
) -> Result<String> {
    let log = checked(git(core).args([
        "log",
        "--reverse",
        "--format=  - %h %s",
        &format!("{merge_base}..{head_sha}"),
    ]))?;
    let snapshot = if local.snapshot {
        " The last commit is a snapshot Whooper made of the checkout's uncommitted changes, tracked and untracked files alike; the author has not committed them yet."
    } else {
        ""
    };
    Ok(format!(
        "- Local work, not a pull request yet: branch {} in the author's checkout {}, compared to {base_ref}. There is no PR description and no one has commented on it, so review the code and the commit messages alone. The author asked for this review while developing, so a finding they can act on before opening the PR is worth the most.{snapshot}\n- Commits since the merge base:\n{}",
        local.branch,
        local.path.display(),
        log.trim_end()
    ))
}

/// Fetches the heads of the other PRs of the stack saved in run into the clone at core, as
/// refs/whooper/ask/pr-<n>, the refs whooper ask-read pr fetches into and whooper clean deletes, so the
/// review reads them with whooper ask-read git without a checkout of each. The clone is blob-less, so
/// this fetches only their commits and trees. Returns whether it fetched any; a fetch that fails says
/// so and the review goes on, its agent fetching each head it reads with ask-read pr.
fn fetch_stack(core: &Path, run: &Path, pr: i64) -> Result<bool> {
    let refspecs: Vec<String> = crate::stack::read(run)
        .and_then(|s| s["prs"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter(|p| p["pr"].as_i64() != Some(pr))
        .filter_map(|p| {
            let (sha, n) = (p["head_sha"].as_str()?, p["pr"].as_i64()?);
            (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| format!("+{sha}:refs/whooper/ask/pr-{n}"))
        })
        .collect();
    if refspecs.is_empty() {
        return Ok(false);
    }
    let _held = lock::clone_write(&core.join(".git"))?;
    let fetched = git(core)
        .args(["fetch", "--quiet", "--no-write-fetch-head", "origin"])
        .args(&refspecs)
        .stdin(Stdio::null())
        .stderr(to_stderr())
        .status_locked()?;
    proc::check()?;
    if !fetched.success() {
        eprintln!(
            "whooper-review: couldn't fetch the heads of the stack's other PRs, so the run fetches each it reads with ask-read pr"
        );
    }
    Ok(fetched.success())
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    }
}

/// A step's function, which saves its file within a time limit in seconds.
type Step = fn(&Path, f64) -> Result<()>;

/// The names of the review's steps that whooper step runs, each with the function that saves its file
/// and its time limit in seconds, the test-gaps step's when the review passes none (step_command).
pub fn steps() -> BTreeMap<&'static str, (Step, f64)> {
    BTreeMap::from([
        (
            "connections",
            (
                crate::connections::connections_within as Step,
                crate::connections::SECONDS,
            ),
        ),
        (
            "test-gaps",
            (
                crate::gaps::test_gaps_within as Step,
                crate::config::TEST_GAPS_MINUTES * 60.0,
            ),
        ),
        (
            "examples",
            (
                crate::examples::examples_within as Step,
                crate::examples::SECONDS,
            ),
        ),
        (
            "mutation",
            (
                crate::gaps::mutation_within as Step,
                crate::gaps::MUTATION_SECONDS,
            ),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replay_sees_only_what_was_readable_before_its_time() {
        let pr = json!({"url": "u", "number": 1, "title": "t", "author": null, "body": "now",
            "userContentEdits": {"totalCount": 2, "nodes": [{"editedAt": "2031-01-01T00:00:00Z", "diff": "first"},
                                                             {"editedAt": "2031-01-03T00:00:00Z", "diff": "later"}]},
            "reviews": {"totalCount": 2, "nodes": [
                {"author": {"login": "bob"}, "state": "COMMENTED", "submittedAt": "2031-01-01T00:00:00Z", "commit": {"oid": "c"}, "body": "b",
                 "comments": {"totalCount": 0, "nodes": []}},
                {"author": {"login": "bob"}, "state": "APPROVED", "submittedAt": "2031-01-04T00:00:00Z", "commit": {"oid": "c"}, "body": "",
                 "comments": {"totalCount": 0, "nodes": []}}]},
            "comments": {"totalCount": 0, "nodes": []}});
        let replay = conversation(&pr, Some("2031-01-02T00:00:00Z")).unwrap();
        assert_eq!(replay["pr"]["body"], "first");
        assert_eq!(replay["pr"]["author"], "ghost");
        assert_eq!(replay["as_of"], "2031-01-02T00:00:00+00:00");
        assert_eq!(replay["reviews"].as_array().unwrap().len(), 1);
        assert_eq!(
            conversation(&pr, None).unwrap()["reviews"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn skill_hashes_change_only_with_a_skills_files() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        for dir in [one.path(), two.path()] {
            fs::create_dir_all(dir.join("a/sub")).unwrap();
            fs::write(dir.join("a/SKILL.md"), "x").unwrap();
            fs::write(dir.join("a/sub/more.md"), "y").unwrap();
            fs::create_dir_all(dir.join("b")).unwrap();
            fs::write(dir.join("b/SKILL.md"), "z").unwrap();
        }
        assert_eq!(
            skill_hashes(one.path()).unwrap(),
            skill_hashes(two.path()).unwrap()
        );
        fs::write(two.path().join("a/sub/more.md"), "changed").unwrap();
        let (a, b) = (
            skill_hashes(one.path()).unwrap(),
            skill_hashes(two.path()).unwrap(),
        );
        assert_ne!(a["a"], b["a"]);
        assert_eq!(a["b"], b["b"]);
    }

    #[test]
    fn setup_env_reads_key_value_lines() {
        assert_eq!(
            setup_env("A=1\n# c\nexport B='two words'\n\nC=\"x\"\n"),
            [
                ("A".into(), "1".into()),
                ("B".into(), "two words".into()),
                ("C".into(), "x".into())
            ]
        );
    }

    const T: &str = "2031-07-19T21:35:04Z";

    /// A review comment as queries/conversation.graphql returns it.
    fn gql_comment(author: &str, created: &str, body: &str, edited: Option<&str>) -> Value {
        json!({"databaseId": 1, "author": {"login": author}, "createdAt": created, "lastEditedAt": edited,
               "path": "services/orders/internal/api/settings.go", "originalLine": 88, "originalStartLine": null,
               "diffHunk": "@@ -80,6 +80,9 @@", "body": body, "replyTo": null, "originalCommit": {"oid": "head1"}})
    }

    fn connection(nodes: Vec<Value>) -> Value {
        json!({"totalCount": nodes.len(), "nodes": nodes})
    }

    fn gql_review(author: &str, state: &str, at: Option<&str>, comments: Vec<Value>) -> Value {
        json!({"author": {"login": author}, "state": state, "submittedAt": at, "body": "",
               "commit": {"oid": "head1"}, "comments": connection(comments)})
    }

    /// A pull request as queries/conversation.graphql returns it; comments are (author, createdAt,
    /// lastEditedAt, body), edits (editedAt, body of that version), newest first.
    fn gql_pr(
        reviews: Vec<Value>,
        comments: &[(&str, &str, Option<&str>, &str)],
        body: &str,
        edits: &[(&str, &str)],
    ) -> Value {
        json!({"url": "https://github.com/example-org/example-repo/pull/42", "number": 42,
               "title": "feat(app): add a settings page", "body": body, "author": {"login": "dave"},
               "userContentEdits": connection(edits.iter().map(|(t, d)| json!({"editedAt": t, "diff": d})).collect()),
               "reviews": connection(reviews),
               "comments": connection(comments.iter().map(|(a, c, e, b)|
                   json!({"author": {"login": a}, "createdAt": c, "lastEditedAt": e, "body": b})).collect())})
    }

    type Summary = (Vec<(String, String, Vec<String>)>, Vec<String>);

    fn summary(github: &Value) -> Summary {
        let s = |v: &Value| v.as_str().unwrap().to_string();
        (
            github["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let bodies = r["comments"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| s(&c["body"]))
                        .collect();
                    (s(&r["author"]), s(&r["state"]), bodies)
                })
                .collect(),
            github["comments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| s(&c["body"]))
                .collect(),
        )
    }

    fn reviewed(author: &str, state: &str, bodies: &[&str]) -> (String, String, Vec<String>) {
        (
            author.into(),
            state.into(),
            bodies.iter().map(|b| b.to_string()).collect(),
        )
    }

    #[test]
    fn without_a_cutoff_the_conversation_keeps_every_submitted_review_but_not_a_pending_one() {
        let github = conversation(
            &gql_pr(
                vec![
                    gql_review(
                        "alice",
                        "APPROVED",
                        Some("2031-07-16T02:43:19Z"),
                        vec![gql_comment(
                            "alice",
                            "2031-07-16T02:38:42Z",
                            "rename this",
                            None,
                        )],
                    ),
                    gql_review(
                        "sam-example",
                        "PENDING",
                        None,
                        vec![gql_comment(
                            "sam-example",
                            "2031-07-19T21:09:55Z",
                            "draft",
                            None,
                        )],
                    ),
                ],
                &[],
                "Compares rows.",
                &[],
            ),
            None,
        )
        .unwrap();
        assert_eq!(
            summary(&github),
            (
                vec![reviewed("alice", "APPROVED", &["rename this"])],
                vec![]
            )
        );
        assert_eq!(github["pr"]["body"], "Compares rows.");
        assert!(github["as_of"].is_null());
    }

    #[test]
    fn a_cutoff_leaves_out_the_replayed_review_and_everything_written_after_it() {
        // The user drafted comments before the cutoff and submitted the review at it, so the comments are
        // dated before the cutoff although nobody could read them then.
        let pr = gql_pr(
            vec![
                gql_review(
                    "alice",
                    "APPROVED",
                    Some("2031-07-16T02:43:19Z"),
                    vec![
                        gql_comment("alice", "2031-07-16T02:38:42Z", "rename this", None),
                        gql_comment(
                            "alice",
                            "2031-07-16T02:40:13Z",
                            "edited later",
                            Some("2031-07-27T05:00:00Z"),
                        ),
                    ],
                ),
                gql_review(
                    "sam-example",
                    "COMMENTED",
                    Some("2031-07-17T10:00:00Z"),
                    vec![gql_comment(
                        "sam-example",
                        "2031-07-17T10:00:00Z",
                        "an earlier point",
                        None,
                    )],
                ),
                gql_review(
                    "sam-example",
                    "APPROVED",
                    Some(T),
                    vec![gql_comment(
                        "sam-example",
                        "2031-07-19T21:09:55Z",
                        "the answer",
                        None,
                    )],
                ),
                gql_review(
                    "dave",
                    "COMMENTED",
                    Some("2031-07-27T05:29:47Z"),
                    vec![gql_comment("dave", "2031-07-27T05:29:47Z", "fixed", None)],
                ),
            ],
            &[
                (
                    "codeowners-bot",
                    "2031-07-14T05:42:44Z",
                    None,
                    "code owners",
                ),
                (
                    "ci-review-bot",
                    "2031-07-08T02:13:26Z",
                    Some("2031-07-27T15:51:22Z"),
                    "deployment, rewritten later",
                ),
                ("dave", "2031-07-20T09:00:00Z", None, "after the cutoff"),
            ],
            "Compares rows.",
            &[],
        );
        let github = conversation(&pr, Some(T)).unwrap();
        assert_eq!(
            summary(&github),
            (
                vec![
                    reviewed("alice", "APPROVED", &["rename this"]),
                    reviewed("sam-example", "COMMENTED", &["an earlier point"]),
                ],
                vec!["code owners".to_string()]
            )
        );
        assert!(!github.to_string().contains("the answer"));
        assert_eq!(github["as_of"], "2031-07-19T21:35:04+00:00");
    }

    #[test]
    fn a_cutoff_reads_the_body_as_it_was_then() {
        // GitHub lists body versions newest first, the first version included, once a body is edited.
        let edits = [
            ("2031-07-27T00:32:19Z", "v3, after the restack"),
            ("2031-07-16T01:00:00Z", "v2"),
            ("2031-07-08T02:03:58Z", "v1"),
        ];
        let pr = gql_pr(vec![], &[], "v3, after the restack", &edits);
        assert_eq!(conversation(&pr, Some(T)).unwrap()["pr"]["body"], "v2");
        assert_eq!(
            conversation(&pr, None).unwrap()["pr"]["body"],
            "v3, after the restack"
        );
        let never = gql_pr(vec![], &[], "never edited", &[]);
        assert_eq!(
            conversation(&never, Some(T)).unwrap()["pr"]["body"],
            "never edited"
        );
    }

    #[test]
    fn a_conversation_list_longer_than_one_page_fails() {
        let mut pr = gql_pr(
            vec![gql_review(
                "alice",
                "APPROVED",
                Some("2031-07-16T02:43:19Z"),
                vec![],
            )],
            &[],
            "b",
            &[],
        );
        pr["reviews"]["totalCount"] = json!(101);
        assert!(conversation(&pr, None).is_err());
    }

    #[test]
    fn check_overview_keeps_an_overview_with_bad_parts_and_moves_a_broken_one_aside() {
        let run = tempfile::tempdir().unwrap();
        let run = run.path();
        let patch = "diff --git a/app.go b/app.go\n--- a/app.go\n+++ b/app.go\n@@ -1,1 +1,2 @@\n one\n+two\n";
        fs::write(run.join("diff.patch"), patch).unwrap();
        let findings = r#"{"status": "reviewed", "skip_reason": "", "findings": [], "approval": {"verdict": "look_first", "reason": "r"}}"#;
        fs::write(run.join("findings.json"), findings).unwrap();
        // Without overview.json it changes nothing.
        check_overview(run).unwrap();
        let names = || {
            let mut n: Vec<String> = fsx::entries(run).iter().map(|p| fsx::name_of(p)).collect();
            n.sort();
            n
        };
        assert_eq!(names(), ["diff.patch", "findings.json"]);
        let kept = json!({"verdict_reason": "v", "places": [],
            "layers": [{"id": "l1", "title": "t", "intent": "i", "read_hint": "read",
                        "ranges": [{"path": "app.go", "start_line": 1, "end_line": 2}]}],
            "flow": null, "checked": [], "not_checked": []});
        // An overview Whooper keeps stays as the run wrote it, a bad part and all, which each read
        // leaves out or trims again (diff::read_overview).
        let mut trimmed = kept.clone();
        trimmed["layers"][0]["ranges"][0]["end_line"] = json!(3);
        for overview in [&kept, &trimmed] {
            fs::write(run.join("overview.json"), overview.to_string()).unwrap();
            check_overview(run).unwrap();
            assert_eq!(
                fs::read_to_string(run.join("overview.json")).unwrap(),
                overview.to_string()
            );
            assert!(!run.join("overview.invalid.json").exists());
        }
        // An overview.json Whooper drops whole, as one without a top-level field, or one that is not
        // JSON or cannot be read, moves to overview.invalid.json with why and what it held;
        // findings.json stays as it was.
        let mut broken = kept.clone();
        broken.as_object_mut().unwrap().remove("layers");
        for (content, reason, held) in [
            (
                broken.to_string().into_bytes(),
                "overview lacks layers".to_string(),
                broken.clone(),
            ),
            (
                b"\xff\xfe{}".to_vec(),
                "overview.json cannot be read: it is not UTF-8".to_string(),
                Value::Null,
            ),
        ] {
            fs::write(run.join("overview.json"), content).unwrap();
            check_overview(run).unwrap();
            assert!(!run.join("overview.json").exists());
            assert_eq!(
                fsx::read_json(&run.join("overview.invalid.json")).unwrap(),
                json!({"reason": reason, "overview": held})
            );
            assert_eq!(
                fs::read_to_string(run.join("findings.json")).unwrap(),
                findings
            );
        }
        fs::write(run.join("overview.json"), r#"{"summary": "Pages GET"#).unwrap();
        check_overview(run).unwrap();
        let invalid = fsx::read_json(&run.join("overview.invalid.json")).unwrap();
        assert_eq!(invalid["overview"], r#"{"summary": "Pages GET"#);
        assert!(
            invalid["reason"]
                .as_str()
                .unwrap()
                .starts_with("overview.json is not JSON: ")
        );
    }

    #[test]
    fn a_local_reviews_lock_names_its_checkout_and_its_exact_branch() {
        let lock = |path: &str, branch: &str| local_lock(Path::new(path), branch);
        assert_eq!(lock("/w/a", "feat/a"), lock("/w/a", "feat/a"));
        assert!(lock("/w/a", "feat/a").starts_with("local-feat-a-"));
        // Two checkouts on one branch, two detached checkouts, and branches that read alike each
        // get a lock of their own.
        assert_ne!(lock("/w/a", "main-work"), lock("/w/b", "main-work"));
        assert_ne!(lock("/w/a", "HEAD"), lock("/w/b", "HEAD"));
        assert_ne!(lock("/w/a", "feat/a"), lock("/w/a", "feat-a"));
    }
}
