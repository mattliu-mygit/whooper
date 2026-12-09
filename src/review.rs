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
//! needs, the connections step starts beside the rest, and the test-gaps step saves test_gaps.json. The
//! run's gh and git get no GitHub login (sealed), and its agent denies the Slack writes, so its
//! ordinary commands post nothing, though a command that unsets GH_TOKEN can still post (sealed). Its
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
//! rounds retry it until a review at its head is done or has failed 3 times there; then the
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
//! Reviews of different PRs run side by side, as whooper round runs up to [review] parallel at once:
//! each has its own run directory, checkout folder, lock, and environment for its setup script. They
//! take turns at the repo's clone for the fetch and checkouts and for cleaning them, and at most
//! LANGUAGE_SERVERS run the connections step at a time.

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Exit, Object, Result, read_object, str_of};
use crate::proc::{self, Ended};
use crate::status::{NOT_REVIEWED, PROGRESS, SKIPPED_BY_USER, STOPPED_BY_USER, failure_cause};
use crate::work::{list_failed, mark_new_commits, write_record};
use crate::{agent, checkouts, lock, prompt};

/// How many reviews run the connections step, with its language servers, at once.
const LANGUAGE_SERVERS: usize = 2;

/// How many of a failed setup script's last lines of output failure.txt and failure.json keep.
const TAIL_LINES: usize = 20;

/// How long a review that is done waits for the clone's lock to clean its worktrees before it cleans
/// them without it. A review's fetch and checkouts hold the lock for seconds to a minute or two.
const CLEANUP_LOCK_WAIT: Duration = Duration::from_secs(5 * 60);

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
    let _ = fsx::write_file(
        &run.join("failure.json"),
        &Value::Object(cause).to_string(),
        false,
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

/// The environment every program a review runs gets: gh sends the token "disabled" and git's
/// credential helper (gh) hands git the same, so a plain gh or git push fails, and temporary files go
/// in the run directory. A program that unsets GH_TOKEN still reaches the user's gh login in the
/// keychain, as ask-read's script does on purpose (agent::tools_path).
fn sealed(run: &Path) -> Vec<(String, String)> {
    vec![
        ("GH_TOKEN".into(), "disabled".into()),
        ("GIT_SSH_COMMAND".into(), "false".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("TMPDIR".into(), run.join("tmp").display().to_string()),
    ]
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
    let out = command.output()?;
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
    // the user's comments. The first 100 threads; one past them reads as unknown.
    let threads: Vec<Value> = pr["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let first = t["comments"]["nodes"][0]["databaseId"].as_i64()?;
            Some(
                json!({"comment": first, "resolved": t["isResolved"], "outdated": t["isOutdated"]}),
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
        fsx::write_file(&path, &fsx::pretty(&Value::Object(findings)), false)?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(written)?;
        match fsx::write_file(&run.join("overview.json"), &fsx::pretty(&stray), true) {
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
            fsx::write_file(
                &run.join("overview.invalid.json"),
                &fsx::pretty(&json!({"reason": reason, "overview": written})),
                false,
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
    lock: PathBuf,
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
    /// The checkout folder the review holds, once it took one (src/checkouts.rs).
    slot: Option<checkouts::Slot>,
    /// The user's drafts from the PR's previous review that the review carries in (src/carried.rs).
    carry: Option<crate::carried::Carry>,
    /// The watchdog, once the run directory exists, which keeps progress.json (src/watch.rs).
    watch: Option<crate::watch::Watch>,
    /// What the review's own look at GitHub after a failed fetch found of the PR's state: merged or
    /// closed, or None while open or when the look failed; unset until it looks (look_again).
    looked: Option<Option<String>>,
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
    let repo = whooper.repo(&repo_name)?;
    let pr = item["pr"].as_i64().filter(|&n| n > 0);
    let head = str_of(&item, "head_sha").unwrap_or("");
    let full_sha = head.len() == 40 && head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let (Some(pr), true) = (pr, full_sha) else {
        return Err(die(format!(
            "{} needs a PR number and a full head_sha",
            item_path.display()
        )));
    };
    let base_ref = str_of(&item, "base_ref").unwrap_or("").to_string();
    // base_ref names a branch, or for a replay the commit the base branch pointed at then.
    let valid = Command::new("git")
        .args(["check-ref-format", "--branch", &base_ref])
        .stdout(Stdio::null())
        .status()?
        .success();
    if !valid {
        return Err(die(format!(
            "base_ref {base_ref} is not a branch or commit"
        )));
    }
    let run_id = format!("{}-{pr}", jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ"));
    let state = whooper.state.clone();
    let run = state.join("runs").join(&run_id);
    let lock_dir = state
        .join("locks")
        .join(format!("{}-{pr}", repo_name.replace('/', "-")));
    // The work folder goes with the lock, so a review a SIGKILL cuts short leaves it for the next
    // review of the PR to delete, not in $TMPDIR for good.
    let work = lock_dir.join("work");
    match lock::take(&state, &lock_dir, "whooper-review", |_| {
        fs::create_dir(&work)
    })? {
        lock::Taken::Mine => {}
        lock::Taken::HeldBy(pid) => {
            return Err(die(format!(
                "process {pid} is already reviewing {repo_name}#{pr}"
            )));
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
        work,
        has_run: false,
        step: String::new(),
        step_log: None,
        failure_detail: None,
        env: vec![],
        beside: None,
        slot: None,
        carry: None,
        watch: None,
        looked: None,
    };
    let result = review.go(as_of);
    review.cleanup(result)
}

impl Review {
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
        let _ = fsx::write_file(&self.run.join("failure.json"), &cause.to_string(), false);
    }

    /// Runs the repo's setup or teardown script, named name, as run_script does, with its stdout in
    /// work/<name>.out and its stderr in the run directory's <name>.log, which once the script ends
    /// starts with the stdout too, so the run directory keeps everything the script printed. Returns its
    /// exit code, stdout, and stderr; a stop still leaves the log.
    fn run_repo_script(&self, script: &Path, name: &str) -> Result<(i32, String, String)> {
        let out_file = self.work.join(format!("{name}.out"));
        let log = self.run.join(format!("{name}.log"));
        let mut command = Command::new(script);
        command
            .stdout(fs::File::create(&out_file)?)
            .stderr(fs::File::create(&log)?);
        let ended = self.run_script(command);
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

    /// Tells the watchdog the review moved on to step name, which it does not restart.
    fn phase(&self, name: &str) {
        if let Some(watch) = &self.watch {
            watch.phase(name, false);
        }
    }

    /// Runs a program in a session of its own with the review's environment, and waits for it; a stop
    /// stops it and the review.
    fn run_script(&self, mut command: Command) -> Result<i32> {
        command.envs(self.env.iter().map(|(k, v)| (k, v)));
        command.stdin(Stdio::null());
        let mut child = proc::spawn(&mut command)?;
        if let Some(watch) = &self.watch {
            watch.started(child.id() as i32);
        }
        match proc::wait(&mut child, None) {
            Ended::Exited(code) => Ok(code),
            _ => Err(proc::stopped()),
        }
    }

    /// whooper step <name> on the run, which saves one file for the review screen and stops at a time
    /// limit of its own, with the run's environment, since a step may run the PR's tests.
    fn step_command(&self, name: &str) -> Result<Command> {
        let mut command = Command::new(crate::fsx::me()?);
        command
            .args(["step", name])
            .arg(&self.run)
            .envs(sealed(&self.run))
            .stdout(to_stderr());
        Ok(command)
    }

    /// Runs a step (step_command) in a session of its own and waits for it. Whatever it finds, and even
    /// if it fails, the review goes on.
    fn run_step(&self, name: &str, what: &str) -> Result<()> {
        self.phase(name);
        if self.run_script(self.step_command(name)?)? != 0 {
            eprintln!("whooper-review: the {name} step failed, so the review has no {what}");
        }
        Ok(())
    }

    /// Starts the connections step beside the review, in a thread of its own, as soon as the setup
    /// script has run: it reads only diff.patch and the worktrees, and reads the committed text of a file
    /// the run edits, so it can run while the test-gaps step and the run do, and the review waits for it
    /// only once the run ends, before the mutation step, which changes the head's worktree. The step
    /// starts gopls or TypeScript on the whole repository, a language server that can take gigabytes on a
    /// large one, so of the reviews a round runs at once at most LANGUAGE_SERVERS run it at a time, the
    /// rest waiting before the step's time limit starts.
    fn start_connections(&mut self) -> Result<()> {
        let mut command = self.step_command("connections")?;
        command
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        let state = self.whooper.state.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let exclude = self.watch.as_ref().map(|w| w.excluder());
        let thread = std::thread::spawn(move || {
            let Ok(_slot) = lock::wait_slot(&state, "connections", LANGUAGE_SERVERS, &stop) else {
                return;
            };
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let Ok(mut child) = proc::spawn(&mut command) else {
                eprintln!(
                    "whooper-review: the connections step did not start, so the review has no connections.json"
                );
                return;
            };
            let group = child.id() as i32;
            if let Some(exclude) = &exclude {
                exclude(group);
            }
            let ended = proc::wait_ticking(&mut child, None, false, &mut || {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    proc::stop_tree(group);
                }
            });
            if !stop.load(std::sync::atomic::Ordering::SeqCst)
                && matches!(ended, Ended::Exited(code) if code != 0)
            {
                eprintln!(
                    "whooper-review: the connections step failed, so the review has no connections.json"
                );
            }
        });
        self.beside = Some(Beside { thread, cancel });
        Ok(())
    }

    fn go(&mut self, as_of: Option<&str>) -> Result<()> {
        // Two reviews a round starts at once, of PRs with one number in two repos, would take the same run
        // ID; the second takes the next free second's.
        let runs = self.whooper.state.join("runs");
        fs::create_dir_all(&runs)?;
        let mut at = jiff::Timestamp::now();
        while let Err(e) = fs::create_dir(&self.run) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            at += jiff::SignedDuration::from_secs(1);
            self.run_id = format!("{}-{}", at.strftime("%Y%m%dT%H%M%SZ"), self.item["pr"]);
            self.run = runs.join(&self.run_id);
        }
        let (run, work) = (self.run.clone(), self.work.clone());
        fs::write(self.lock.join("run_id"), format!("{}\n", self.run_id))?;
        fs::create_dir_all(run.join("tmp"))?;
        self.has_run = true;
        // whooper round reads why a review that fails stopped from its run directory.
        println!("{}", run.display());
        let watch = crate::watch::Watch::start(crate::watch::Setup {
            file: run.join(PROGRESS),
            settings: crate::watch::Settings {
                stall: Duration::from_secs_f64(self.whooper.limits.review_stall * 60.0),
            },
            notice: crate::watch::Notice {
                title: "Whooper: review stalled".into(),
                name: format!(
                    "{}#{}",
                    str_of(&self.item, "repo")
                        .unwrap_or_default()
                        .rsplit('/')
                        .next()
                        .unwrap_or_default(),
                    self.item["pr"]
                ),
            },
            notify: self.whooper.notify(),
            hosts: vec![
                "api.github.com".into(),
                agent::host(&self.whooper.agent("review")).into(),
            ],
            resume: None,
        });
        // What the review and its agent write in the run directory, such as setup.log and log.md.
        watch.watch_files(vec![run.clone(), run.join("tmp")]);
        self.watch = Some(watch);
        let state = self.whooper.state.clone();
        write_record(&state, &self.item, "running")?;
        proc::check()?;

        // Checked only now, so a review of a repo without a clone leaves its run directory and failure.
        self.step = "clone".into();
        let core = self.repo.clone.clone();
        let repo = str_of(&self.item, "repo").unwrap_or("").to_string();
        let pr = self.item["pr"].clone();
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
        let clone_lock = lock::wait_exclusive(&core.join(".git"))?;
        // The fetch is the review's first use of the user's GitHub login, so its error output shows when
        // gh is signed out.
        self.step = "fetch".into();
        self.phase("fetch");
        // The run directory keeps what git printed as fetch.log when the fetch fails.
        let log = run.join("fetch.log");
        self.step_log = Some(log.clone());
        let printed = loop {
            // The base is the base branch, or a commit: for a PR in a stack, its parent PR's head,
            // which keeps the diff to the PR's own changes even after the parent branch moved on or
            // GitHub deleted it, or the base branch's commit as the round's look found it
            // (src/base_change.rs).
            let base_source = str_of(&self.item, "base_sha")
                .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .or(str_of(&self.item, "base_ref"))
                .unwrap_or("")
                .to_string();
            let fetched = git(&core)
                .args(["fetch", "--quiet", "--no-write-fetch-head", "origin"])
                .arg(format!("{head_sha}:refs/whooper/{}/head", self.run_id))
                .arg(format!("{base_source}:refs/whooper/{}/base", self.run_id))
                .stdin(Stdio::null())
                .stderr(fs::File::create(&log)?)
                .status()?;
            let printed = fsx::read_text(&log).unwrap_or_default();
            eprint!("{printed}");
            proc::check()?;
            if fetched.success() {
                break printed;
            }
            // The base may have changed on GitHub since the round looked, as when the parent PR
            // merged and GitHub deleted its branch in between: one more look, and one more fetch
            // when that look changed what the review fetches.
            if self.looked.is_none() && self.look_again() {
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
        let base_ref = str_of(&self.item, "base_ref").unwrap_or("").to_string();
        self.step = "prepare".into();
        self.phase("prepare");
        self.step_log = None;
        let merge_base = checked(git(&core).args([
            "merge-base",
            &format!("refs/whooper/{}/head", self.run_id),
            &format!("refs/whooper/{}/base", self.run_id),
        ]))?
        .trim()
        .to_string();
        // Checking out both trees fetches every file in them, so the run can read both without a login.
        // They go in a checkout folder the review holds alone, at the paths earlier reviews used, so go
        // reuses their build cache entries (src/checkouts.rs).
        let slot = self.slot.insert(checkouts::take(&repo)?);
        let (head, base) = (slot.head(), slot.base());
        let worktrees = slot.record();
        checkouts::put(&core, &head, &head_sha)?;
        checkouts::put(&core, &base, &merge_base)?;
        // A follow-up's change since the PR's newest review, while the clone is this review's.
        let follow_up = self
            .item
            .get("follow_up")
            .and_then(crate::follow_up::since_head)
            .filter(|_| str_of(&self.item, "kind") == Some(crate::follow_up::KIND))
            .map(|since| {
                let base = format!("refs/whooper/{}/base", self.run_id);
                let found = crate::follow_up::incremental_diff(
                    &core,
                    &run,
                    since,
                    &head_sha,
                    &base,
                    &merge_base,
                );
                // What changed since each head an earlier follow-up judged the user's comments at,
                // which tells which of them are settled.
                let changed: crate::follow_up::Changed =
                    crate::follow_up::judged_heads(&state, &run, &self.item)
                        .into_iter()
                        .map(|from| {
                            let files = crate::follow_up::changed_since(
                                &core,
                                &from,
                                &head_sha,
                                &base,
                                &merge_base,
                            );
                            (from, files)
                        })
                        .collect();
                (found, changed)
            });
        // The user's drafts from the PR's previous review, with how their files' lines moved since. A
        // replay of a past review carries none: they are from after it.
        if as_of.is_none() {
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
        ran.insert("worktrees".into(), worktrees);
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
        fs::write(
            run.join("run.json"),
            fsx::pretty(&Value::Object(ran)) + "\n",
        )?;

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
            .output()?;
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
        let github = match github {
            Some(conversation) => {
                fsx::write_file(&run.join("github.json"), &fsx::pretty(&conversation), false)?;
                match as_of {
                    Some(t) => format!(
                        "{}, which holds only what existed before {t}",
                        run.join("github.json").display()
                    ),
                    None => run.join("github.json").display().to_string(),
                }
            }
            None => {
                eprintln!("whooper-review: the GitHub fetch failed, so the run has no github.json");
                "missing, because the GitHub fetch failed".into()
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
        // The comments and review messages a follow-up checks, every round's, with their threads'
        // replies from github.json, and which an earlier follow-up settled.
        let bots = crate::config::review_bots(&self.whooper.values);
        let login = self.whooper.login.as_str();
        let follow_up = match follow_up {
            Some((since, changed))
                if crate::follow_up::save(
                    &state, &run, &self.item, &since, &changed, login, &bots,
                )? =>
            {
                prompt::review_follow_up(&self.whooper, &run)?
            }
            Some(_) => {
                eprintln!(
                    "whooper-review: couldn't read the submit.json of the review this follows up on, so the prompt shows no posted comments"
                );
                String::new()
            }
            None => String::new(),
        };
        let carried = match &self.carry {
            Some(carry) => prompt::review_carried(&self.whooper, carry, &merge_base)?,
            None => String::new(),
        };

        // The setup script gets the run's paths and changed files, may append KEY=value lines for the
        // run's environment to WHOOPER_SETUP_ENV, and prints what the run can use for the prompt.
        fs::write(work.join("changed.txt"), changed)?;
        fs::write(work.join("setup.env"), "")?;
        let shown = |p: PathBuf| p.display().to_string();
        let go_cache = self.whooper.go_cache();
        fs::create_dir_all(&go_cache)?;
        self.env = vec![
            ("WHOOPER_RUN_ID".into(), self.run_id.clone()),
            ("WHOOPER_RUN".into(), shown(run.clone())),
            ("WHOOPER_HEAD".into(), shown(head.clone())),
            ("WHOOPER_BASE".into(), shown(base.clone())),
            ("WHOOPER_CHANGED".into(), shown(work.join("changed.txt"))),
            ("WHOOPER_SETUP_ENV".into(), shown(work.join("setup.env"))),
            // The reviews' own Go build cache, which rounds trim (src/clean.rs).
            ("GOCACHE".into(), shown(go_cache)),
        ];
        let mut setup = "none".to_string();
        if let Some(script) = self.repo.setup.clone() {
            // What the script leaves running, such as a database the run uses, stays until the teardown
            // script removes it. The run directory keeps what it printed as setup.log. When it fails, its
            // last line on stderr ends the reason, and failure.txt and failure.json keep its last lines.
            self.step = "setup".into();
            self.phase("setup");
            self.step_log = Some(run.join("setup.log"));
            let (code, out, text) = self.run_repo_script(&script, "setup")?;
            setup = out.trim_end_matches('\n').to_string();
            eprint!("{text}");
            if code != 0 {
                let last = text.lines().rev().find(|l| !l.trim().is_empty());
                let lines = tail(
                    if text.trim().is_empty() { &out } else { &text },
                    TAIL_LINES,
                );
                if !lines.is_empty() {
                    self.failure_detail = Some(("setup.log".into(), lines));
                }
                return Err(die(format!(
                    "{} failed{}",
                    script.display(),
                    last.map(|l| format!(": {l}")).unwrap_or_default()
                )));
            }
            let extra = setup_env(&fsx::read_text(&work.join("setup.env")).unwrap_or_default());
            self.env.extend(extra);
        }
        self.step = "review".into();
        self.step_log = None;
        self.start_connections()?;

        // Before the run starts, while the head's worktree holds the head as committed. The run may change
        // test_gaps.json, so a copy outside the run directory replaces it once the run ends.
        self.run_step("test-gaps", "test_gaps.json")?;
        let mut gaps = String::new();
        if run.join("test_gaps.json").is_file()
            && fs::copy(run.join("test_gaps.json"), work.join("test_gaps.json")).is_ok()
        {
            gaps = format!(
                "\n- test_gaps.json: {}, the changed Go, JavaScript, and TypeScript lines no test ran, which Whooper measured before this run started",
                run.join("test_gaps.json").display()
            );
        }
        // Review anyway: the user read why an earlier run skipped the PR and asked for the review.
        let forced = if self.item.get("force_full") == Some(&json!(true)) {
            "\n- The user asked for a full review of this PR at this head: review it fully whatever its size or where the work came from, and do not return status `skipped`."
        } else {
            ""
        };
        // The stack Whooper saved above, when the PR is in one, for the overview's stack_labels.
        let stack_map = match crate::stack::size(&run) {
            n if n > 1 => format!(
                "\n- {}: {}, the {n} pull requests of this PR's stack, bottom first, as the walkthrough's stack map shows them",
                crate::stack::FILE,
                run.join(crate::stack::FILE).display()
            ),
            _ => String::new(),
        };
        let text = format!(
            "{}\n## This run\n\n- Pull request: https://github.com/{repo}/pull/{pr}, base {base_ref}. Why it is {}'s work: {}{forced}\n- Head: {head_sha}, checked out in {}, the working directory.\n- Merge base: {merge_base}, checked out in {}.\n- Run directory: {}. Write log.md and overview.json there.\n- github.json: {github}\n- Repository setup: {setup}{gaps}{stack}{stack_map}\n{}{follow_up}{carried}",
            prompt::review(
                &self.whooper,
                &repo,
                &agent_name,
                &skills,
                &run.join(crate::skill_source::FOLDER)
            )?,
            self.whooper.login,
            str_of(&self.item, "reason").unwrap_or(""),
            head.display(),
            base.display(),
            run.display(),
            prompt::review_stack(
                &self.whooper,
                &agent_name,
                &run,
                &repo,
                pr.as_i64().unwrap_or_default(),
                &head_sha,
                stack_fetched,
            )?,
            stack = crate::request::prompt_lines(&self.item),
        );
        fs::write(run.join("prompt.md"), text)?;

        let minutes = self.whooper.limits.review;
        let env: Vec<(String, String)> = sealed(&run).into_iter().chain(self.env.clone()).collect();
        // The time limit holds for the agent's runs together: one the watchdog stopped as stalled
        // starts again, from its prompt, with the time left (src/watch.rs). A review's agent writes
        // findings.json and overview.json only at its end, so the files a cut run left go first.
        if let Some(watch) = &self.watch {
            watch.phase("agent", true);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(minutes as u64 * 60);
        let ended = loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break Ended::TimedOut;
            }
            let ended = agent::run_watched(
                &self.whooper,
                &agent_name,
                &agent::Job::Review {
                    prompt: &run.join("prompt.md"),
                    run: &run,
                    base: &base,
                    work: &work,
                },
                left,
                Some(&head),
                &env,
                self.watch.as_ref(),
            )?;
            // The watchdog stopped a stalled agent, or the CLI gave up reaching the model, after
            // which the agent starts again once the Mac is online.
            let restart = self.watch.as_ref().and_then(|w| {
                w.take_restart().or_else(|| {
                    (ended == Ended::Exited(agent::DROPPED))
                        .then(|| w.wait_online(deadline))
                        .flatten()
                })
            });
            match restart {
                Some(why) if ended != Ended::Stopped => {
                    eprintln!(
                        "whooper-review: started the review agent again: {}",
                        why.to_lowercase()
                    );
                    for cut in ["findings.json", "overview.json"] {
                        let _ = fs::remove_file(run.join(cut));
                    }
                }
                _ => break ended,
            }
        };
        if ended == Ended::Stopped {
            return Err(proc::stopped());
        }
        // Only Whooper's own steps fill test_gaps.json and examples.json: the copy from before the run
        // replaces the first, and the examples the run chose move to examples.request.json.
        let _ = remove_any(&run.join("test_gaps.json"));
        if work.join("test_gaps.json").exists() {
            let _ =
                fs::rename(work.join("test_gaps.json"), run.join("test_gaps.json")).or_else(|_| {
                    fs::copy(work.join("test_gaps.json"), run.join("test_gaps.json")).map(|_| ())
                });
        }
        if run.join("examples.json").exists()
            && fs::rename(run.join("examples.json"), run.join("examples.request.json")).is_err()
        {
            let _ = remove_any(&run.join("examples.json"));
        }
        // Checked as soon as the run ends, even one past its time limit, so an overview in findings.json
        // cannot fail the findings' check below.
        if let Err(e) = check_overview(&run) {
            eprintln!("whooper-review: the overview check failed: {}", e.message);
        } else if let Err(e) = save_places_patch(&run, &head, &merge_base, &head_sha) {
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
        if let Some(beside) = self.beside.take() {
            self.phase("connections");
            beside.end(false);
        }
        proc::check()?;
        self.run_step("examples", "examples.json")?;
        self.run_step("mutation", "survived or caught lines in test_gaps.json")?;

        self.step = "time-limit".into();
        if ended == Ended::TimedOut {
            return Err(die(format!(
                "the review run passed its {minutes}-minute limit; see {}/stderr.log and the transcript in {}",
                run.display(),
                run.display()
            )));
        }
        let Ended::Exited(code) = ended else {
            unreachable!()
        };
        self.step = "findings".into();
        let findings = run.join("findings.json");
        if fs::metadata(&findings).map(|m| m.len()).unwrap_or(0) == 0 {
            return Err(die(format!(
                "the review run exited {code} without findings; see {}/stderr.log and the transcript in {}",
                run.display(),
                run.display()
            )));
        }
        let schema_path = config::root().join("schemas/findings.json");
        let written = fsx::read_json(&findings);
        let fits = match &written {
            Some(value) => crate::status::check_findings(
                value,
                &crate::status::findings_schema()?,
                "the value",
            ),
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
                Ok(n) => eprintln!(
                    "whooper-review: carried in {} from review {}",
                    fsx::plural(n, "draft comment", "draft comments"),
                    fsx::name_of(&carry.source)
                ),
                Err(e) => eprintln!(
                    "whooper-review: couldn't save the drafts carried from review {}: {e}",
                    fsx::name_of(&carry.source)
                ),
            }
        }
        if !run.join("log.md").is_file() {
            eprintln!("whooper-review: the run wrote no log.md");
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
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        proc::check()?;
        let item = read_object(&run.join("run.json")).unwrap_or_else(|| self.item.clone());
        write_record(&state, &item, "done")?;
        if !head_now.is_empty() && head_now != head_sha {
            mark_new_commits(&state, &item, &head_now)?;
            eprintln!(
                "whooper-review: the PR's head is now {head_now}; the next round reviews the new commits"
            );
        }
        Ok(())
    }

    /// Cleans up however the review ended: a review that did not finish saves why, counts as a
    /// failure, and goes on the recheck list first, so that holds even when the cleanup is cut short;
    /// then the teardown script runs, and the worktrees go, and the lock with the work folder.
    fn cleanup(self, result: Result<()>) -> Result<()> {
        let result = match result {
            Err(e) if proc::stopping() && e.code != 130 => Err(proc::stopped()),
            other => other,
        };
        if let Err(e) = &result {
            if !e.message.is_empty() {
                eprintln!("{}", e.message);
            }
            // A review that failed before its agent started, as when the base branch it fetches is
            // gone, may have lost a race with GitHub merging or closing the PR, and then nothing is left
            // to review, which is no failure.
            if e.code != 130
                && self.has_run
                && matches!(self.step.as_str(), "fetch" | "prepare" | "setup")
                && let Some(state_on_github) = self.closed_on_github()
            {
                self.not_reviewed(&state_on_github);
                self.finish();
                return Ok(());
            }
            let stopped_by_user = self.run.join(STOPPED_BY_USER).exists();
            let reason = if e.code == 130 && stopped_by_user {
                "you stopped the review; Rerun review starts it again".to_string()
            } else if e.code == 130 {
                "the review was interrupted".to_string()
            } else if let Some(reason) = e.message.strip_prefix("whooper-review: ") {
                reason.to_string()
            } else {
                UNEXPECTED.to_string()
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
            let _ = write_record(&this.whooper.state, &this.item, "failed");
            // A review the user skipped or stopped is not retried; any other goes on the recheck list.
            if !this.run.join(SKIPPED_BY_USER).exists() && !stopped_by_user {
                let _ = list_failed(&this.whooper.state, &this.item);
            }
            this.finish();
            return Err(Exit::new(e.code, ""));
        }
        self.finish();
        result
    }

    /// What GitHub says of the PR now (crate::sync::look), or None when the look fails, which says why.
    fn look(&self) -> Option<crate::sync::Look> {
        let settings = config::read_sync(&self.whooper.values).ok()?;
        let asked = crate::sync::Asked {
            repo: str_of(&self.item, "repo")?.to_string(),
            pr: self.item["pr"].as_i64()?,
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
        let _ = fsx::write_file(
            &self.run.join(NOT_REVIEWED),
            &json!({"state": state_on_github}).to_string(),
            false,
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
        // From now on a signal stops only the teardown script, so it cannot cut the cleanup short.
        proc::clear();
        if let Some(teardown) = &self.repo.teardown
            && !self.env.is_empty()
        {
            self.phase("teardown");
            // The run directory keeps what it printed as teardown.log.
            match self.run_repo_script(teardown, "teardown") {
                Ok((0, out, err)) => eprint!("{out}{err}"),
                Ok((_, out, err)) => {
                    eprint!("{out}{err}");
                    eprintln!(
                        "whooper-review: {} failed; see {}",
                        teardown.display(),
                        self.run.join("teardown.log").display()
                    );
                }
                Err(_) => eprintln!("whooper-review: {} failed", teardown.display()),
            }
            proc::clear();
        }
        self.phase("cleanup");
        let core = &self.repo.clone;
        // Under the clone's flock, as the review's checkouts; a new stop meanwhile, or another command
        // that holds the flock for CLEANUP_LOCK_WAIT, cleans them without it, so a review that is done
        // ends: what git then fails to clean, the next review to take the folder cleans. The checkout
        // folder stays for the next review, cleaned back to its commits, and its flock goes with the
        // review.
        let clone_lock = lock::wait_exclusive_for(&core.join(".git"), CLEANUP_LOCK_WAIT);
        if clone_lock.is_none() && !proc::stopping() {
            eprintln!(
                "whooper-review: another command held the lock on {} for {} minutes, so the review cleaned its worktrees without it",
                core.display(),
                CLEANUP_LOCK_WAIT.as_secs() / 60
            );
        }
        if let Some(slot) = &self.slot {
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
                .status();
        }
        // tmp/, and the folders the agent made for scratch, such as a Terraform provider cache.
        for folder in crate::clean::review_folders(&self.run) {
            let _ = fs::remove_dir_all(folder);
        }
        let _ = &self.item_path;
        // The watchdog stops before the lock goes, so no progress.json is written after.
        drop(self.watch.take());
        lock::release(&self.lock);
    }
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
    let _held = lock::wait_exclusive(&core.join(".git"))?;
    let fetched = git(core)
        .args(["fetch", "--quiet", "--no-write-fetch-head", "origin"])
        .args(&refspecs)
        .stdin(Stdio::null())
        .stderr(to_stderr())
        .status()?;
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
/// and its time limit in seconds.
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
                crate::gaps::TEST_GAPS_SECONDS,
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
        let kept = json!({"summary": "s", "verdict_reason": "v", "before_after": [], "places": [],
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
}
