//! Review work: the PR records under prs/, the recheck list under rechecks/, and the commands that
//! change what a run means: rerun, stop, park, done, remove, and a review that waits.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fail;
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::intent::Intent;
use crate::status::{
    LOCAL_REMOVED, PROGRESS, STOPPED_BY_USER, parse_run_id, run_dir, running_runs,
};

/// Records fail at most this many times at one head before select stops retrying it.
pub const MAX_FAILURES: i64 = 3;

/// The lock folder of item's PR, which its review holds while it runs (src/review.rs), named as the
/// PR's folder of records (record_path).
pub fn lock_path(state: &Path, item: &Object) -> PathBuf {
    let records = record_path(state, item);
    state
        .join("locks")
        .join(fsx::name_of(records.parent().unwrap_or(state)))
}

/// The record of work on one head and kind: <owner>-<repo>-<pr>/<head>.<kind>.json under prs/. A
/// follow-up that new replies queued at that head (crate::follow_up::queue_replies) is
/// <head>.r<reply>.follow_up.json, by the GitHub ID of the newest reply, so each new reply gets a
/// follow-up of its own at one head; the name still starts with the head and ends with the kind, which
/// the recorded heads read.
pub fn record_path(state: &Path, item: &Object) -> PathBuf {
    let head = str_of(item, "head_sha").unwrap_or_default();
    let follow = item.get("follow_up").unwrap_or(&Value::Null);
    let reply = match follow["reply_id"].as_i64() {
        Some(id) if follow["reply_head"] == head => format!(".r{id}"),
        _ => String::new(),
    };
    state
        .join("prs")
        .join(format!(
            "{}-{}",
            str_of(item, "repo").unwrap_or_default().replace('/', "-"),
            item["pr"]
        ))
        .join(format!(
            "{head}{reply}.{}.json",
            str_of(item, "kind").unwrap_or_default()
        ))
}

/// A record's field saying the user asked for the review at its head (write_record).
pub const ASKED: &str = "asked";

/// Records a review run's status for the item's head and kind: running starts a run now, failed
/// counts one more failure, and done, retry, and stale keep the count. It writes under the PR folder's
/// lock, so two writers cannot drop each other's change. A record that cannot be read starts over.
pub fn write_record(state: &Path, item: &Object, status: &str) -> Result<()> {
    let path = record_path(state, item);
    let started_at = fsx::iso(&fsx::now_utc());
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder)?;
    let _lock = crate::lock::folder(folder)?;
    let old = read_object(&path).unwrap_or_default();
    let failures =
        old.get("failures").and_then(Value::as_i64).unwrap_or(0) + i64::from(status == "failed");
    let started = if status == "running" || !old.contains_key("started_at") {
        json!(started_at)
    } else {
        old["started_at"].clone()
    };
    let mut record = json!({"status": status, "failures": failures, "started_at": started});
    // retry, which whooper request and rerun write, says the user asked for this head's review; it
    // stays through the review's running and failed, so select's retries still count it as asked
    // (crate::select::asked_for) once the poll's item for the PR replaced the request's.
    if status == "retry" || old.get(ASKED) == Some(&json!(true)) {
        record[ASKED] = json!(true);
    }
    eevee_os::fs::write_atomic(&path, (serde_json::to_string(&record)?).as_bytes(), 0o600)?;
    Ok(())
}

/// The recheck list's file for the item's PR: rechecks/<owner>-<repo>-<pr>.json.
pub fn recheck_path(state: &Path, item: &Object) -> PathBuf {
    state.join("rechecks").join(format!(
        "{}-{}.json",
        str_of(item, "repo").unwrap_or_default().replace('/', "-"),
        item["pr"]
    ))
}

/// Takes item's PR off the recheck list, with its start-now file, under the list folder's lock, as
/// select does once GitHub merged or closed the PR.
pub fn unlist(state: &Path, item: &Object) -> Result<()> {
    let list = state.join("rechecks");
    fs::create_dir_all(&list)?;
    let _lock = crate::lock::folder(&list)?;
    let _ = fs::remove_file(recheck_path(state, item));
    let _ = fs::remove_file(start_path(state, item));
    Ok(())
}

/// Puts a run's work item on the recheck list at head, replacing the list's item for the PR, under the
/// list folder's lock, which select holds from its read of the list to its deletes.
pub fn list_again(state: &Path, item: &Object, head: &str) -> Result<()> {
    put_on_list(state, item, head, |_| true).map(|_| ())
}

/// Points item, whose review is about to start, at head, the PR's head on GitHub now, when its PR got
/// commits since it was queued, so the review reads them, and moves the recheck list's item for it,
/// and a start-now file that asks for it, along when they are at the head it was queued at; returns the note the round prints, or
/// None when the head is the same. The parent's head a request pinned, and Review anyway's full
/// review, go as at any new head (put_on_list); crate::base_change::refresh pins the base again.
pub fn move_to_head(state: &Path, item: &mut Object, head: &str) -> Result<Option<String>> {
    let queued = str_of(item, "head_sha").unwrap_or_default().to_string();
    if head.len() != 40 || head == queued {
        return Ok(None);
    }
    let kind = item.get("kind").cloned();
    let asked = start_asked(state, item);
    let mark = read_object(&start_path(state, item));
    for field in ["base_sha", crate::base_change::FIELD, "force_full"] {
        item.remove(field);
    }
    item.insert("head_sha".into(), json!(head));
    put_on_list(state, item, head, |listed| {
        listed.is_some_and(|l| {
            l.get("kind") == kind.as_ref() && str_of(l, "head_sha") == Some(&queued)
        })
    })?;
    if asked && let Some(mut mark) = mark {
        mark.insert("head_sha".into(), json!(head));
        eevee_os::fs::write_atomic(
            &start_path(state, item),
            Value::Object(mark).to_string().as_bytes(),
            0o600,
        )?;
    }
    Ok(Some(format!(
        "has new commits since it was queued: reviewing {}",
        &head[..7]
    )))
}

/// Puts a failed review's work item, or one a provider had no room for, on the recheck list at its
/// own head unless the list holds its PR already, so later rounds retry it until a review at that head is done or has failed MAX_FAILURES
/// times, whatever brought the PR in. Returns whether it listed the item.
pub fn list_failed(state: &Path, item: &Object) -> Result<bool> {
    put_on_list(
        state,
        item,
        str_of(item, "head_sha").unwrap_or_default(),
        |_| false,
    )
}

/// Puts the work item a sync queues for new commits, a follow-up (crate::follow_up) or a re-review
/// (crate::sync), on the recheck list at its own head, unless the list holds another item for its
/// PR: one at that head, or one of another kind, whose review comes anyway. An item of the same kind
/// at an older head gives way, as that head is no longer the PR's. Returns whether it listed the item.
pub fn list_new_head(state: &Path, item: &Object) -> Result<bool> {
    let head = str_of(item, "head_sha").unwrap_or_default();
    put_on_list(state, item, head, |listed| {
        listed.is_none_or(|l| {
            l.get("kind") == item.get("kind") && str_of(l, "head_sha") != Some(head)
        })
    })
}

/// A queued item's field: when its review was asked for, in Unix seconds, so a run can say how long it
/// waited (crate::review). A request's is the command's time, a Slack ask's its message's, a GitHub
/// review request's the poll that first found it at its head, and a sync's item the sync that noticed
/// its head. The recheck list's item holds it only until a review of it starts (unset_listed), so an
/// item that still has it waits on that ask.
pub const ASKED_AT: &str = "asked_at";

/// The item's asked_at, when it has one.
pub fn asked_at(item: &Object) -> Option<i64> {
    item.get(ASKED_AT).and_then(Value::as_i64)
}

/// Keeps the earlier of item's asked_at and other's, so asking again for work that still waits keeps
/// the first ask's time.
pub fn keep_earliest(item: &mut Object, other: &Object) {
    if let Some(earlier) = asked_at(other).filter(|o| asked_at(item).is_none_or(|a| *o < a)) {
        item.insert(ASKED_AT.into(), json!(earlier));
    }
}

/// Writes item at head as the list's item for its PR, when the list holds none or replace says to
/// replace the one it holds, given it, or None when it cannot be read. Returns whether it wrote. The
/// item keeps its asked_at at its own head, else is asked for now; an item the list holds that still
/// waits on an earlier ask keeps that ask's time.
fn put_on_list(
    state: &Path,
    item: &Object,
    head: &str,
    replace: impl FnOnce(Option<&Object>) -> bool,
) -> Result<bool> {
    let path = recheck_path(state, item);
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder)?;
    let mut work = Object::new();
    for key in [
        "kind", "repo", "pr", "head_sha", "base_ref", "source", "slack", "reason",
    ] {
        work.insert(key.into(), item.get(key).cloned().unwrap_or(Value::Null));
    }
    // A sync's item waits for its PR to settle (src/settle.rs).
    if let Some(by) = item.get(crate::settle::QUEUED_BY).filter(|v| !v.is_null()) {
        work.insert(crate::settle::QUEUED_BY.into(), by.clone());
    }
    // A request's place in its stack, which only requests carry.
    if let Some(stack) = item.get("stack").filter(|v| !v.is_null()) {
        work.insert("stack".into(), stack.clone());
    }
    // A request's ask for re-reviews, or for one review (crate::request::REREVIEW), which holds at
    // later heads too.
    if let Some(rereview) = item
        .get(crate::request::REREVIEW)
        .filter(|v| v.is_boolean())
    {
        work.insert(crate::request::REREVIEW.into(), rereview.clone());
    }
    // The review a follow-up checks, which holds at any later head too.
    if let Some(review) = item.get("follow_up").filter(|v| !v.is_null()) {
        work.insert("follow_up".into(), review.clone());
    }
    // The parent's head a request reviews against, with how a refresh of the base changed it
    // (src/base_change.rs), and Review anyway's full review, hold for the head they were asked at, so
    // new commits drop them: after a restack the PR's new head may not descend
    // from the parent's old head, and its diff from there would hold the parent's changes too. The
    // review then diffs against base_ref, as a poll's item does.
    if str_of(item, "head_sha") == Some(head) {
        for field in ["base_sha", crate::base_change::FIELD] {
            if let Some(base) = item.get(field).filter(|v| !v.is_null()) {
                work.insert(field.into(), base.clone());
            }
        }
        if item.get("force_full") == Some(&json!(true)) {
            work.insert("force_full".into(), json!(true));
        }
    }
    work.insert("head_sha".into(), json!(head));
    let asked = asked_at(item)
        .filter(|_| str_of(item, "head_sha") == Some(head))
        .unwrap_or_else(|| jiff::Timestamp::now().as_second());
    work.insert(ASKED_AT.into(), json!(asked));
    let _lock = crate::lock::folder(folder)?;
    let listed = read_object(&path);
    if path.exists() && !replace(listed.as_ref()) {
        return Ok(false);
    }
    if let Some(listed) = &listed {
        keep_earliest(&mut work, listed);
    }
    eevee_os::fs::write_atomic(&path, (serde_json::to_string(&work)?).as_bytes(), 0o600)?;
    Ok(true)
}

/// The file that asks for the recheck list's item of a PR to start now: start-now/<owner>-<repo>-<pr>.json,
/// with the item's head_sha and kind and when the user asked, which a manual sync and whooper start write.
pub fn start_path(state: &Path, item: &Object) -> PathBuf {
    let listed = recheck_path(state, item);
    state.join("start-now").join(listed.file_name().unwrap())
}

/// Asks for item, the recheck list's item of its PR, to start now (start_asked). Unlike a rerun's retry
/// record, it lifts no hold: select still drops the item of a PR the user parked, marked done, or
/// removed. With
/// skips_settle, as for Start now and a drag into the running round, the review does not wait for its
/// PR to settle either (src/settle.rs); a sync the user runs leaves that wait.
pub fn ask_start(state: &Path, item: &Object, skips_settle: bool) -> Result<()> {
    let mut mark = json!({"head_sha": item.get("head_sha"), "kind": item.get("kind"),
                          "at": fsx::iso(&fsx::now_utc())});
    if skips_settle {
        mark[crate::settle::SKIPS] = json!(true);
    }
    let path = start_path(state, item);
    fs::create_dir_all(path.parent().unwrap())?;
    eevee_os::fs::write_atomic(&path, mark.to_string().as_bytes(), 0o600)?;
    Ok(())
}

/// Moves item, the recheck list's item of its PR, to head, a newer head GitHub has for the PR, as
/// list_again lists it there, and moves a start-now file that asks for it along; returns the item as
/// listed now.
pub fn move_listed(state: &Path, item: &Object, head: &str) -> Result<Object> {
    let asked = start_asked(state, item);
    let mark = read_object(&start_path(state, item));
    list_again(state, item, head)?;
    let moved = read_object(&recheck_path(state, item)).unwrap_or_else(|| {
        let mut moved = item.clone();
        moved.insert("head_sha".into(), json!(head));
        moved
    });
    if asked && let Some(mut mark) = mark {
        mark.insert("head_sha".into(), json!(head));
        eevee_os::fs::write_atomic(
            &start_path(state, item),
            Value::Object(mark).to_string().as_bytes(),
            0o600,
        )?;
    }
    Ok(moved)
}

/// Sets field to value in the recheck list's item of item's PR while it is item's, at its head and
/// kind, under the list folder's lock.
pub fn set_listed(state: &Path, item: &Object, field: &str, value: Value) -> Result<()> {
    change_listed(state, item, |listed| {
        listed.insert(field.into(), value);
    })
}

/// Takes field off the recheck list's item of item's PR while it is item's, as set_listed changes it.
pub fn unset_listed(state: &Path, item: &Object, field: &str) -> Result<()> {
    change_listed(state, item, |listed| {
        listed.remove(field);
    })
}

fn change_listed(state: &Path, item: &Object, change: impl FnOnce(&mut Object)) -> Result<()> {
    let path = recheck_path(state, item);
    if !path.exists() {
        return Ok(());
    }
    let _lock = crate::lock::folder(path.parent().unwrap())?;
    let Some(mut listed) = read_object(&path) else {
        return Ok(());
    };
    if listed.get("head_sha") != item.get("head_sha") || listed.get("kind") != item.get("kind") {
        return Ok(());
    }
    change(&mut listed);
    eevee_os::fs::write_atomic(&path, Value::Object(listed).to_string().as_bytes(), 0o600)?;
    Ok(())
}

/// Whether the user asked for item, a recheck-list item, to start now and no review of it started since:
/// its start-now file names its head and kind, and the record at that head is missing or last started
/// before the ask. A review's start writes the record, so the ask ends once its review starts; a file
/// for another head or kind, as after new commits replaced the item, asks nothing.
pub fn start_asked(state: &Path, item: &Object) -> bool {
    let Some(mark) = read_object(&start_path(state, item)) else {
        return false;
    };
    if mark.get("head_sha") != item.get("head_sha") || mark.get("kind") != item.get("kind") {
        return false;
    }
    let asked = str_of(&mark, "at").and_then(fsx::parse_time);
    let started = read_object(&record_path(state, item))
        .and_then(|r| str_of(&r, "started_at").and_then(fsx::parse_time));
    match (asked, started) {
        (Some(asked), Some(started)) => started < asked,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Records that a run's PR has new commits since the run: the reviewed head's record says stale, and
/// the recheck list holds the run's work item at head_now, so the next round reviews the new commits
/// whatever brought the PR in, except a review whooper request queued to run once
/// (crate::request::runs_once), as for pushes during it.
pub fn mark_new_commits(state: &Path, item: &Object, head_now: &str) -> Result<()> {
    write_record(state, item, "stale")?;
    if crate::request::runs_once(item) {
        return Ok(());
    }
    list_again(state, item, head_now)
}

/// The newest review run of repo's PR pr under runs/, with its run.json, or None. Only run.json names
/// a run's repo.
pub fn newest_run(state: &Path, repo: &str, pr: i64) -> Option<(PathBuf, Object)> {
    let suffix = format!("-{pr}");
    for run in fsx::entries(&state.join("runs")).into_iter().rev() {
        let name = fsx::name_of(&run);
        if !name.ends_with(&suffix) || parse_run_id(&name).is_none() {
            continue;
        }
        if let Some(ran) = read_object(&run.join("run.json"))
            && str_of(&ran, "repo") == Some(repo)
        {
            return Some((run, ran));
        }
    }
    None
}

fn run_to_change(state: &Path, run_id: &str, command: &str, verb: &str) -> Result<PathBuf> {
    let run = run_dir(state, run_id, command)?;
    if running_runs(state).contains_key(run_id) {
        fail!("{command}: the review is still running; {verb} it once it ends");
    }
    Ok(run)
}

/// The PR a command such as whooper done acts on, from a ref: a run ID, or owner/repo#12. run is the
/// run named, or for owner/repo#12 the PR's newest run, None while it has none, as for a review a
/// request queued.
pub struct PrRef {
    pub repo: String,
    pub pr: i64,
    pub run: Option<String>,
}

impl PrRef {
    /// Reads a ref for command; refuses a run ID that names no run folder, or a run whose PR no
    /// run.json names, such as local work's.
    pub fn resolve(state: &Path, r: &str, command: &str) -> Result<PrRef> {
        if let Some((repo, pr)) = r.rsplit_once('#')
            && let Ok(pr) = pr.parse::<i64>()
            && repo.split('/').count() == 2
        {
            let run = newest_run(state, repo, pr).map(|(run, _)| fsx::name_of(&run));
            return Ok(PrRef {
                repo: repo.to_string(),
                pr,
                run,
            });
        }
        let run = run_dir(state, r, command)?;
        let Some(item) = item_of(state, &run) else {
            fail!(
                "{command}: {} has no run.json, which names the PR, and no other run of PR {} has one",
                run.display(),
                parse_run_id(r).map_or(0, |(_, pr)| pr)
            )
        };
        Ok(PrRef {
            repo: str_of(&item, "repo").unwrap_or_default().to_string(),
            pr: item["pr"].as_i64().unwrap_or(0),
            run: Some(r.to_string()),
        })
    }

    /// The PR as a work item holds it, {repo, pr}, as recheck_path and record_path read it.
    fn key(&self) -> Object {
        json!({"repo": self.repo, "pr": self.pr})
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    /// The PR as owner/repo#12, as whooper status's queue names it.
    pub fn name(&self) -> String {
        format!("{}#{}", self.repo, self.pr)
    }

    /// The run, refused with why when the PR has none.
    fn run(&self, command: &str, what: &str) -> Result<&str> {
        match &self.run {
            Some(run) => Ok(run),
            None => fail!("{command}: {} has no review to {what}", self.name()),
        }
    }
}

/// How long whooper stop waits for a review it stopped to end: its cleanup runs the teardown script
/// and cleans its checkouts, and its agent gets 4 seconds to end before a SIGKILL (proc::stop_tree).
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// whooper stop: stops a running review, which then says the user stopped it (it leaves
/// STOPPED_BY_USER, which the review's cleanup reads), and waits up to STOP_WAIT for it to end. It
/// fails as any review does: the next round retries it, until it failed MAX_FAILURES times at its head.
pub fn stop(state: &Path, r: &str) -> Result<String> {
    // A run ID as it is, local work's too, which names no PR.
    let pr = (!crate::status::is_run_id(r))
        .then(|| PrRef::resolve(state, r, "whooper-stop"))
        .transpose()?;
    let run_id = match &pr {
        Some(pr) => pr.run("whooper-stop", "stop")?,
        None => r,
    };
    let run = run_dir(state, run_id, "whooper-stop")?;
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let name = named(run_id, &item);
    let Some(pid) = running_runs(state).get(run_id).copied() else {
        return stop_finishing(state, run_id, &name);
    };
    fs::write(run.join(STOPPED_BY_USER), "")?;
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let deadline = std::time::Instant::now() + STOP_WAIT;
    while running_runs(state).contains_key(run_id) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if running_runs(state).contains_key(run_id) {
        fail!("whooper-stop: asked {name} to stop, but it still cleans up after a minute");
    }
    Ok(format!(
        "stopped {name}; the next round retries it, as any failed review, and bin/whooper park {run_id} holds it back"
    ))
}

/// Stop for a review that wrote its findings and only cleans up (status::FINISHING): a signal then
/// stops only its teardown script, as one that hangs, and its cleanup goes on (review.rs's finish).
/// The review stays as it ended, so no STOPPED_BY_USER. Waits up to STOP_WAIT for the cleanup.
fn stop_finishing(state: &Path, run_id: &str, name: &str) -> Result<String> {
    // By the run its lock names: a local review's lock is named after its checkout, not a PR.
    let lock = fsx::entries(&state.join("locks")).into_iter().find(|lock| {
        lock.join(crate::status::FINISHING).exists()
            && fs::read_to_string(lock.join("run_id")).is_ok_and(|r| r.trim() == run_id)
    });
    let Some((lock, pid)) = lock.and_then(|lock| {
        Some((
            lock.clone(),
            crate::lock::holder(state, &lock, "whooper-review")?,
        ))
    }) else {
        return Ok(format!("{name} is not running"));
    };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let deadline = std::time::Instant::now() + STOP_WAIT;
    while crate::lock::holder(state, &lock, "whooper-review") == Some(pid)
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if crate::lock::holder(state, &lock, "whooper-review") == Some(pid) {
        fail!("whooper-stop: stopped {name}'s teardown, but it still cleans up after a minute");
    }
    Ok(format!(
        "stopped the teardown of {name}, which had ended; its cleanup is done"
    ))
}

/// Whether a running review's watchdog says it stalled (src/watch.rs).
fn stalled(run: &Path) -> bool {
    crate::watch::read(&run.join(PROGRESS))["stalled_since"].is_string()
}

fn named(run_id: &str, item: &Object) -> String {
    match (str_of(item, "repo"), item.get("pr")) {
        (Some(repo), Some(pr)) => format!("{run_id} ({repo}#{pr})"),
        _ => run_id.to_string(),
    }
}

/// A rerun whooper-rerun queued: the work item it put on the recheck list, which review it asked for,
/// "another review of owner/repo#12 at 0123456789ab", and the intent it cleared first, if any.
pub struct Rerun {
    pub item: Object,
    what: String,
    cleared: Option<Intent>,
}

/// How whooper rerun and whooper start say a review they asked for starts (crate::round::start_now),
/// what being the review, such as "another review of owner/repo#12 at 0123456789ab". The page reads
/// the start from these words.
fn start_line(what: &str, start: crate::round::Start) -> String {
    use crate::round::Start;
    match start {
        Start::Started => format!("started {what}"),
        Start::Waits(0) => format!("queued {what}; it starts when a review finishes"),
        Start::Waits(ahead) => {
            format!("queued {what}; it starts when a review finishes ({ahead} ahead)")
        }
        Start::Paused => format!("queued {what}; Whooper is paused, and whooper resume starts it"),
        Start::NotRunning => {
            format!("queued {what}; whooper run is not running, and starts it once it runs")
        }
        Start::Pending => format!("queued {what}; it starts as a slot frees"),
        // Rerun and Start now skip the wait for the PR to settle, so neither says this.
        Start::Settles(_) => format!("queued {what}; it waits for activity on the PR to settle"),
    }
}

impl Rerun {
    /// The line whooper-rerun prints once it knows how the review starts (crate::round::start_now).
    pub fn line(&self, start: crate::round::Start) -> String {
        let did = start_line(&self.what, start);
        let pr = crate::round::pr_of(&self.item);
        match &self.cleared {
            Some(Intent::Parked { .. }) => format!("unparked {pr}, and {did}"),
            Some(Intent::Done { .. }) => format!("unmarked {pr} as done, and {did}"),
            Some(Intent::Removed { .. }) => format!("put {pr} back on the list, and {did}"),
            None => did,
        }
    }
}

/// whooper-rerun: queues another review of the run's PR at the head it has now: the work item at
/// that head goes on the recheck list, and the record at that head says retry, which select lets
/// through whatever earlier reviews did there. Records keep the word retry from before the command
/// became rerun, so a record an older Whooper wrote still counts. The PR's intent is cleared: a parked
/// PR is unparked, and one marked done or removed is so no longer. With full, as Review anyway passes,
/// the item says force_full: the review reads the whole PR, not only what changed since its earlier
/// review (src/rereview.rs), and its prompt tells the agent the user asked for a full review, which it
/// may not skip; without it, a rerun asks for none. A review that still runs is refused, unless its
/// watchdog says it stalled: that one stops first, as whooper stop stops it. The caller asks whooper
/// run to start it now (crate::round::start_now). A request with no run yet, one the user parked,
/// reruns from its item on the recheck list.
pub fn rerun(state: &Path, r: &str, full: bool) -> Result<Rerun> {
    let pr = PrRef::resolve(state, r, "whooper-rerun")?;
    // A request the user parked before its review ran has no run, and reruns its item on the list.
    let listed = read_object(&recheck_path(state, &pr.key()))
        .filter(|i| pr.run.is_none() && str_of(i, "source") == Some("request"));
    let run = match &listed {
        Some(_) => None,
        None => {
            let run_id = pr.run("whooper-rerun", "rerun; whooper request queues one")?;
            Some((run_id, run_dir(state, run_id, "whooper-rerun")?))
        }
    };
    // resolve read it, or for owner/repo#12 newest_run, which only takes a run with one.
    let item = listed
        .or_else(|| run.as_ref().and_then(|(_, run)| item_of(state, run)))
        .unwrap_or_default();
    let head_now = crate::gh::head(
        str_of(&item, "repo").unwrap_or_default(),
        &item["pr"].to_string(),
    )?;
    // A stalled review stops first, as whooper stop stops it, and is then rerun.
    if let Some((run_id, run)) = &run {
        if running_runs(state).contains_key(*run_id) && stalled(run) {
            stop(state, run_id)?;
        } else {
            run_to_change(state, run_id, "whooper-rerun", "rerun")?;
        }
    }
    let mut at_head = item.clone();
    // The parent's head a request reviewed against holds only at the head it was asked at.
    if str_of(&item, "head_sha") != Some(&head_now) {
        at_head.remove("base_sha");
        at_head.remove(crate::base_change::FIELD);
    }
    at_head.insert("head_sha".into(), json!(head_now));
    at_head.remove("force_full");
    // A rerun is a new ask.
    at_head.remove(ASKED_AT);
    if full {
        at_head.insert("force_full".into(), json!(true));
    }
    write_record(state, &at_head, "retry")?;
    list_again(state, &at_head, &head_now)?;
    let what = format!(
        "{} of {}#{} at {}",
        if full {
            "a full review"
        } else {
            "another review"
        },
        str_of(&item, "repo").unwrap_or_default(),
        item["pr"],
        &head_now[..head_now.len().min(12)]
    );
    let (repo, number) = (
        str_of(&item, "repo").unwrap_or_default(),
        item["pr"].as_i64().unwrap_or(0),
    );
    let cleared = crate::intent::read(state, repo, number);
    crate::intent::clear(state, repo, number)?;
    Ok(Rerun {
        item: at_head,
        what,
        cleared,
    })
}

/// The work item of run: its run.json's, or for a run that stopped before it wrote one, the run.json of
/// the run of the same PR number nearest in time that has one, as whooper status gives such a run that
/// run's repo (status::run_folders); a rerun reviews the PR's head now either way.
fn item_of(state: &Path, run: &Path) -> Option<Object> {
    let named = |path: &Path| {
        read_object(&path.join("run.json"))
            .filter(|i| i.contains_key("repo") && i.contains_key("pr"))
    };
    if let Some(item) = named(run) {
        return Some(item);
    }
    let (started, pr) = parse_run_id(&fsx::name_of(run))?;
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter_map(|other| {
            let (at, number) = parse_run_id(&fsx::name_of(&other))?;
            (number == pr)
                .then(|| named(&other))
                .flatten()
                .map(|item| ((at.as_second() - started.as_second()).abs(), item))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, item)| item)
}

/// whooper start: starts now, whatever the [schedule] hours, the review the recheck list holds for each
/// run's PR, such as a re-review or follow-up a sync queued, as a sync the user runs does for every
/// listed item (crate::round::start_listed), keeping the list's holds. Returns each run's line, "started
/// the re-review of owner/repo#12 at 0123456789ab", or why nothing starts: the list holds nothing for
/// the PR, or select holds its item back, as for a parked PR.
pub fn start(whooper: &crate::config::Whooper, runs: &[String]) -> Result<Vec<Result<String>>> {
    let state = &whooper.state;
    let prs: Vec<Result<Object>> = runs
        .iter()
        .map(|r| {
            let pr = PrRef::resolve(state, r, "whooper-start")?;
            match read_object(&recheck_path(state, &pr.key())) {
                Some(listed) => Ok(listed),
                None => fail!("whooper-start: no review of {r}'s PR waits to start"),
            }
        })
        .collect();
    let key = |i: &Object| (i.get("repo").cloned(), i.get("pr").cloned());
    let wanted: Vec<_> = prs.iter().flatten().map(key).collect();
    // Start now starts next, ahead of the order the user set (crate::queue_order); a failed write
    // only leaves the PR at its place in that order.
    let names: Vec<String> = prs.iter().flatten().map(crate::round::pr_of).collect();
    let _ = crate::queue_order::forget(state, &names);
    let asked = crate::round::start_listed(whooper, |i| wanted.contains(&key(i)), true)?;
    Ok(prs
        .into_iter()
        .map(|listed| {
            let listed = listed?;
            let pr = format!(
                "{}#{}",
                str_of(&listed, "repo").unwrap_or_default(),
                listed["pr"]
            );
            if let Some(i) = asked.work.iter().position(|i| key(i) == key(&listed)) {
                let item = &asked.work[i];
                let head = str_of(item, "head_sha").unwrap_or_default();
                let what = format!(
                    "the {} of {pr} at {}",
                    crate::round::noun(item).0,
                    &head[..head.len().min(12)]
                );
                return Ok(start_line(&what, asked.starts[i]));
            }
            match asked.drops.iter().find(|(i, _)| key(i) == key(&listed)) {
                Some((_, why)) => {
                    fail!("whooper-start: {pr}'s queued review does not start: {why}")
                }
                None => fail!("whooper-start: no review of {pr} waits to start"),
            }
        })
        .collect())
}

/// whooper park: parks the ref's PR, so no round reviews it at any head, whatever new commits or
/// requests come, until park --undo or a rerun, and stops the PR's review that runs with a TERM to
/// its process, without waiting for it to end. With undo, unparks the PR.
pub fn park(state: &Path, r: &str, undo: bool) -> Result<String> {
    let pr = PrRef::resolve(state, r, "whooper-park")?;
    let (repo, pr, name) = (pr.repo.as_str(), pr.pr, pr.name());
    if undo {
        if !crate::intent::parked(state, repo, pr) {
            return Ok(format!("{name} is not parked"));
        }
        crate::intent::clear(state, repo, pr)?;
        return Ok(format!(
            "unparked {name}; the next round reviews it when there is work"
        ));
    }
    let suffix = format!("-{pr}");
    let pid = running_runs(state).into_iter().find_map(|(id, pid)| {
        let ran = read_object(&state.join("runs").join(&id).join("run.json"))?;
        (id.ends_with(&suffix) && str_of(&ran, "repo") == Some(repo)).then_some(pid)
    });
    if pid.is_none() && crate::intent::parked(state, repo, pr) {
        return Ok(format!("{name} is already parked"));
    }
    // The intent comes first, so the stopped review neither lists as a failure nor goes on the
    // recheck list.
    let at = jiff::Timestamp::now().as_second();
    crate::intent::write(state, repo, pr, &Intent::Parked { at })?;
    let stopped = pid.is_some_and(|pid| unsafe { libc::kill(pid as i32, libc::SIGTERM) } == 0);
    Ok(format!(
        "parked {name}{}; Whooper starts no review of it until bin/whooper park {r} --undo",
        if stopped {
            ", and stopped its review"
        } else {
            ""
        },
    ))
}

/// The head of the review run_id of pr reviewed, from its run.json, for command; refuses a review that
/// still runs, with verb, as run_to_change does. A run that stopped before it wrote run.json, which
/// names the head, takes the PR's newest head Whooper knows, at which whooper status reads such a
/// run's hold, or "" when Whooper knows none, which marks only runs that name no head.
fn ended_head(state: &Path, pr: &PrRef, run_id: &str, command: &str, verb: &str) -> Result<String> {
    let run = run_to_change(state, run_id, command, verb)?;
    Ok(read_object(&run.join("run.json"))
        .and_then(|r| str_of(&r, "head_sha").map(String::from))
        .or_else(|| crate::status::known_head(state, &pr.repo, pr.pr))
        .unwrap_or_default())
}

/// " at <the head's first 12 characters>", or nothing for "", the head of a run that names none.
fn at_head(head: &str) -> String {
    if head.is_empty() {
        String::new()
    } else {
        format!(" at {}", &head[..head.len().min(12)])
    }
}

/// whooper done: marks the ref's PR done at the head its review reviewed, without posting it: the
/// review moves to Done and no longer needs the user, and no round reviews the PR at that head, while
/// new commits bring a re-review as for any finished review. It replaces the PR's intent, a park too.
/// Refuses a review that still runs. With undo, unmarks it, and the review goes back to the section it
/// had.
pub fn done(state: &Path, r: &str, undo: bool) -> Result<String> {
    let pr = PrRef::resolve(state, r, "whooper-done")?;
    let name = pr.name();
    let marked = crate::intent::read(state, &pr.repo, pr.pr);
    if undo {
        if !matches!(marked, Some(Intent::Done { .. })) {
            return Ok(format!("{name} is not marked done"));
        }
        crate::intent::clear(state, &pr.repo, pr.pr)?;
        return Ok(format!(
            "unmarked {name} as done; its review is back in the section it had"
        ));
    }
    let run_id = pr.run("whooper-done", "mark done")?;
    let head = ended_head(state, &pr, run_id, "whooper-done", "mark it done")?;
    let short = at_head(&head);
    if matches!(&marked, Some(Intent::Done { head: at, .. }) if *at == head) {
        return Ok(format!("{name} is already marked done{short}"));
    }
    let at = jiff::Timestamp::now().as_second();
    let done = Intent::Done {
        head: head.clone(),
        at,
    };
    crate::intent::write(state, &pr.repo, pr.pr, &done)?;
    // The review's sandbox kept for its follow-ups goes (src/kept.rs).
    crate::kept::end_run_later(state, run_id);
    Ok(format!(
        "marked {name} done{short}; new commits bring a re-review, and bin/whooper done {r} --undo unmarks it"
    ))
}

/// whooper-remove: takes the ref's PR off the user's lists at a head: the run's, or for owner/repo#12,
/// the head of its review that waits to start, as whooper status lists in queued, else its newest
/// run's. No round reviews the PR at that head, while new commits or a new request bring it back. It
/// replaces the PR's intent, a park too. Refuses a review that still runs. With undo, puts it back: a
/// review that waits and is still its PR's newest run goes back on the recheck list unless the list
/// holds its PR. Local work, which has no PR, is marked in its run folder (LOCAL_REMOVED).
pub fn remove(
    state: &Path,
    r: &str,
    undo: bool,
    queued: &dyn Fn() -> Result<Vec<crate::queue_order::Waiting>>,
) -> Result<String> {
    if crate::status::parse_local_run_id(r).is_some() {
        return remove_local(state, r, undo);
    }
    let pr = PrRef::resolve(state, r, "whooper-remove")?;
    let name = pr.name();
    let marked = crate::intent::read(state, &pr.repo, pr.pr);
    let by_run = crate::status::is_run_id(r);
    if by_run {
        run_to_change(state, r, "whooper-remove", "remove")?;
    }
    if undo {
        let Some(Intent::Removed { head, .. }) = marked else {
            return Ok(format!("{name} is not marked as removed"));
        };
        crate::intent::clear(state, &pr.repo, pr.pr)?;
        if let Some((run, item)) = newest_run(state, &pr.repo, pr.pr)
            && run.join("waiting.json").exists()
            && str_of(&item, "head_sha") == Some(&head)
            && !recheck_path(state, &item).exists()
        {
            list_again(state, &item, &head)?;
            return Ok(format!(
                "put {name} back on the list, and its waiting review back on the recheck list for the next round"
            ));
        }
        return Ok(format!("put {name} back on the list"));
    }
    let waiting = if by_run {
        None
    } else {
        queued()?.into_iter().find(|w| w.pr == name)
    };
    let mut removed_run = None;
    let head = match &waiting {
        Some(waiting) => str_of(&waiting.item, "head_sha")
            .unwrap_or_default()
            .to_string(),
        None => {
            let run_id = pr.run("whooper-remove", "remove, and no review waiting to start")?;
            removed_run = Some(run_id.to_string());
            ended_head(state, &pr, run_id, "whooper-remove", "remove")?
        }
    };
    let short = at_head(&head);
    if matches!(&marked, Some(Intent::Removed { head: at, .. }) if *at == head) {
        return Ok(format!("{name} is already marked as removed{short}"));
    }
    let at = jiff::Timestamp::now().as_second();
    let removed = Intent::Removed {
        head: head.clone(),
        at,
    };
    crate::intent::write(state, &pr.repo, pr.pr, &removed)?;
    if let Some(run_id) = &removed_run {
        crate::review::env_place::delete_snapshot_later(run_id, &state.join("runs").join(run_id));
        crate::kept::end_run_later(state, run_id);
    }
    // The running round drops a review its queue holds; this waits for it, so whooper status agrees
    // once it ends.
    if waiting.is_some() {
        crate::round::wait_dropped(state, &name);
    }
    Ok(format!(
        "removed {name} from the list{short}; its files stay, and bin/whooper remove {r} --undo puts it back"
    ))
}

/// whooper-remove for local work: marks the run removed from the user's lists, or with undo unmarks it.
fn remove_local(state: &Path, run_id: &str, undo: bool) -> Result<String> {
    let run = run_to_change(state, run_id, "whooper-remove", "remove")?;
    let mark = run.join(LOCAL_REMOVED);
    if undo {
        if !mark.exists() {
            return Ok(format!("{run_id} is not marked as removed"));
        }
        fs::remove_file(mark)?;
        return Ok(format!("unmarked {run_id} as removed"));
    }
    if mark.exists() {
        return Ok(format!("{run_id} is already marked as removed"));
    }
    fs::write(&mark, "")?;
    crate::review::env_place::delete_snapshot_later(run_id, &run);
    crate::kept::end_run_later(state, run_id);
    Ok(format!(
        "marked {run_id} as removed; its files stay, and bin/whooper remove {run_id} --undo unmarks it"
    ))
}

/// Records, for whooper-round, that it did not start the review of item because an earlier review in
/// its round stopped at cause, which stops every review: a run folder whose waiting.json holds the
/// cause, or the PR's newest run when it already waits at the item's head and kind and the user did
/// not remove it at that head. The item goes on the recheck list unless the list holds the PR already.
pub fn wait_review(state: &Path, item: &Object, cause: &Value, agent: &str) -> Result<PathBuf> {
    if !recheck_path(state, item).exists() {
        list_again(state, item, str_of(item, "head_sha").unwrap_or_default())?;
    }
    let cause_text = serde_json::to_string(cause)?;
    if let Some((run, ran)) = newest_run(
        state,
        str_of(item, "repo").unwrap_or_default(),
        item["pr"].as_i64().unwrap_or(0),
    ) && run.join("waiting.json").exists()
        && crate::decide::hold_of_run(state, &run) != crate::decide::Hold::Removed
        && ran.get("head_sha") == item.get("head_sha")
        && ran.get("kind") == item.get("kind")
    {
        eevee_os::fs::write_atomic(&run.join("waiting.json"), cause_text.as_bytes(), 0o600)?;
        return Ok(run);
    }
    let runs = state.join("runs");
    fs::create_dir_all(&runs)?;
    // The folder appears whole, through a rename, so whooper-status never lists it without its files.
    // The rename takes the name only while it is free, so a review of a PR with the same number in
    // another repo that takes the same second keeps its folder, and this run takes the next second's.
    let staging = tempfile::Builder::new()
        .prefix(&format!(".{}.", item["pr"]))
        .tempdir_in(&runs)?;
    fs::write(staging.path().join("waiting.json"), cause_text)?;
    let mut now = crate::status::run_clock();
    loop {
        let run_id = format!("{}-{}", now.strftime("%Y%m%dT%H%M%SZ"), item["pr"]);
        let run = runs.join(&run_id);
        let mut ran = item.clone();
        ran.insert("run_id".into(), json!(run_id));
        ran.insert("agent".into(), json!(agent));
        fs::write(
            staging.path().join("run.json"),
            fsx::pretty(&Value::Object(ran)),
        )?;
        match fsx::rename_new(staging.path(), &run) {
            Ok(()) => {
                let _ = staging.keep();
                return Ok(run);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                now += jiff::SignedDuration::from_secs(1);
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(ts: &str) -> Object {
        json!({"kind": "first_review", "repo": "example-org/example-repo", "pr": 13, "head_sha": "h7",
               "base_ref": "master", "source": "slack_ask", "reason": "Alex asked for a review.",
               "slack": {"ts": ts, "tagged_user": true, "permalink": "p"}})
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn a_review_that_waits_at_a_head_the_user_removed_waits_in_a_run_of_its_own() {
        let state = tempfile::tempdir().unwrap();
        let cause =
            json!({"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"});
        let waits = wait_review(state.path(), &ask("1943194837.000100"), &cause, "claude").unwrap();
        assert!(recheck_path(state.path(), &ask("1")).exists());
        // A round that waits again reuses the run that waits.
        assert_eq!(
            wait_review(state.path(), &ask("1943194837.000100"), &cause, "claude").unwrap(),
            waits
        );
        let removed = Intent::Removed {
            head: "h7".into(),
            at: 1,
        };
        crate::intent::write(state.path(), "example-org/example-repo", 13, &removed).unwrap();
        let again_ask = ask("1943198437.000200");
        let again = wait_review(state.path(), &again_ask, &cause, "claude").unwrap();
        assert_ne!(again, waits);
        assert_eq!(
            read_object(&again.join("run.json")).unwrap()["slack"],
            again_ask["slack"]
        );
        // Put back on the list, the newest run that waits is reused again.
        crate::intent::clear(state.path(), "example-org/example-repo", 13).unwrap();
        assert_eq!(
            wait_review(state.path(), &again_ask, &cause, "claude").unwrap(),
            again
        );
    }

    #[test]
    fn new_commits_to_a_review_requested_once_mark_it_stale_and_list_nothing() {
        let state = tempfile::tempdir().unwrap();
        let mut item = ask("1");
        item.insert("source".into(), json!("request"));
        item.insert(crate::request::REREVIEW.into(), json!(false));
        mark_new_commits(state.path(), &item, "h8").unwrap();
        assert_eq!(
            read_object(&record_path(state.path(), &item)).unwrap()["status"],
            "stale"
        );
        assert!(!recheck_path(state.path(), &item).exists());
        // Asked with --rereview, the new commits get their review.
        item.insert(crate::request::REREVIEW.into(), json!(true));
        mark_new_commits(state.path(), &item, "h8").unwrap();
        assert!(recheck_path(state.path(), &item).exists());
    }

    #[test]
    fn new_commits_keep_a_requests_stack_but_not_the_parents_head_it_was_reviewed_against() {
        let state = tempfile::tempdir().unwrap();
        let mut item = ask("1");
        item.insert("base_sha".into(), json!("p1"));
        item.insert("stack".into(), json!({"position": 2, "size": 2, "prs": []}));
        item.insert("force_full".into(), json!(true));
        mark_new_commits(state.path(), &item, "h8").unwrap();
        let listed = read_object(&recheck_path(state.path(), &item)).unwrap();
        assert_eq!(listed["head_sha"], "h8");
        assert_eq!(listed["stack"], item["stack"]);
        assert!(!listed.contains_key("base_sha"));
        assert!(!listed.contains_key("force_full"));
        // A failed review's retry at its own head keeps both.
        fs::remove_file(recheck_path(state.path(), &item)).unwrap();
        list_failed(state.path(), &item).unwrap();
        let listed = read_object(&recheck_path(state.path(), &item)).unwrap();
        assert_eq!(
            (&listed["base_sha"], &listed["force_full"]),
            (&json!("p1"), &json!(true))
        );
    }
}
