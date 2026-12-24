//! whooper round and whooper run.
//!
//! A round syncs (src/sync.rs), fetches, polls, and selects, then reviews the selected items, up to
//! [review] local_parallel at once, or provider_parallel on a provider, or fewer (parallel_for),
//! starting them in the order select chose them, or the order the user set (src/queue_order.rs),
//! which it reads again before each start, and runs [schedule] notify
//! as <notify> <title> <message> when a review finishes or fails, unless whooper park stopped it; a
//! finished follow-up (src/follow_up.rs) says so, with how many of the user's comments were addressed.
//! When a review stops at a cause that stops every review, such as a setup script that cannot reach Docker,
//! the round starts none of its remaining reviews: each waits, with that cause, and goes on the recheck
//! list, while the reviews already running go on to their end. So does a review on a provider that had
//! no room for it (env_place::QUOTA), which is no failure: it waits, as do the rest, with the cause
//! provider_full, whose rows say "held: the provider has no room", and a later round tries again.
//! Right before reviews start, it asks
//! GitHub in one read whether their PRs are still open, and what each one's base is now (look_now): a
//! merged or closed PR's review does not start, which is no failure and sends no notification, and a
//! review whose base changed since it was queued, as after its parent PR merged, fetches the base
//! GitHub has now (src/base_change.rs), and a re-review or follow-up a sync queued waits, off the
//! round's queue, until its PR had no activity for [sync] settle_minutes (src/settle.rs). Only one
//! round runs at a time: it holds <state>/round.lock, whose round.json holds when the round started and the PRs it reviews now. When
//! the round ends it writes last-round.json and adds the round to rounds.jsonl with a reason. It exits
//! 0 when the poll steps succeeded and 1 when one failed.
//!
//! whooper run runs rounds on the config's [schedule] until stopped: the first at once, each later one
//! interval_minutes after the last poll started, or as the last round ends when that time passed, moved
//! to the next start outside the configured hours and days. While a round runs its reviews past that
//! time, whooper run asks it to check beside them (Polls), so a round of long reviews holds back no
//! poll.
//! Before each wait it writes the next round's Unix time to <state>/next-round. While <state>/paused
//! exists it skips each round it comes to and adds it to the history as skipped; a pause does not
//! survive a restart. Every [sync] interval_minutes it also syncs, during waits and rounds alike,
//! whatever the hours and a pause, in a whooper sync process of its own, so a restart request stops the
//! sync instead of waiting for it; within the hours and while not paused it starts the re-reviews and
//! follow-ups syncs queued, and otherwise those wait for a round. Only
//! one copy runs at a time, holding <state>/run.lock. A stop ends the round it runs, with the round's
//! reviews, and waits for it to end. whooper restart asks it to restart in place
//! with bin/whooper as it is now, as after an update: it replaces its program (exec) and keeps its
//! process ID, so Prompting Time sees no stop, and the round it runs goes on with its reviews while the
//! new program waits for it, as it waits for a round it starts, a stop included.
//!
//! whooper check (src/check.rs) asks whooper run for a whole round now, whatever the hours and a pause,
//! by writing <state>/check-now, which whooper run takes while no round runs; round.json's step says
//! how far the round got (sync, fetch, poll, start, then reviews once it started the reviews that may
//! start now), and its settling lists the PRs whose reviews wait for their PR to settle. A round that
//! runs its reviews takes the ask itself and checks beside them (check_apart), its step back at sync
//! until it added the new work to its queue (add_checked) and started what may start, then writes
//! LAST_CHECK; it ends only once its check did.
//!
//! Reviews the user asks for start now (start_now): whooper rerun and whooper request --queue write
//! <state>/run-now, as do a sync the user runs and whooper start for the recheck list's items, which
//! keep its holds (start_listed), and whooper run, which looks every 200 ms, starts whooper round
//! --user, a round of those reviews alone with no poll, whatever the hours, while no round runs and
//! Whooper is not paused; a round that runs adds them to its queue instead, ahead of the reviews that
//! wait, and starts each in its next free slot (add_user_work).
//!
//! Each round, before its sync, and whooper run, as it starts, remove what reviews that no longer run
//! left: their checkouts, tmp/ and other scratch folders, refs, and the clones' stale worktree entries
//! (src/clean.rs). After each review it sees end, and after the reviews, a round trims the reviews' Go
//! build cache once it holds more than [review] go_cache_gb.
//!
//! whooper run also backfills the repos' clones (src/backfill.rs) as it starts and every
//! BACKFILL_EVERY after, in a whooper backfill process it does not wait for, and logs what it did;
//! and runs whooper store sync (src/stores.rs) as it starts and every STORE_SYNC_EVERY after, the
//! same way, which runs eevee's sync: eevee builds the repos' dependency stores when their default
//! branches' lockfiles change, and evicts.
//!
//! Fetch, poll, each review, and each round run as processes of their own, in sessions of their own, so
//! a stop of a round or a review stops all it started.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::proc::{self, Ended};
use crate::{clean, lock, status, sync, work};
use eevee_os::run_lock;
use eevee_os::signals;
use eevee_os::spawn::Spawn;

/// Runs whooper <args> in a session of its own with no input, and returns its exit code; a stop of
/// this command stops it.
fn child(args: &[&str], stdout: Stdio) -> Result<Ended> {
    let mut command = Command::new(crate::fsx::me()?);
    command.args(args).stdin(Stdio::null()).stdout(stdout);
    let mut child = eevee_os::process::spawn_in_session(&mut command)?;
    Ok(proc::wait(&mut child, None))
}

/// What a review's thread sends once the review ended: its place in the round's selection, how it
/// ended, and what it printed on its output, the run directory's path, and on its error output. A
/// review whose findings and record are written sends with finishing true and what it printed so far,
/// then, once its teardown and cleanup end, again with finishing false and only the rest of its error
/// output.
struct Finished {
    index: usize,
    ended: Ended,
    out: String,
    err: String,
    finishing: bool,
}

/// Starts whooper review <file> of item in a session of its own, as child does, and a thread that waits
/// for it and sends done what it printed once it ends, and before that, once the review wrote its
/// findings and only cleans up (status::FINISHING in its lock, which names it), what it printed so far.
/// Each thread watches the stop flag itself, so a stop stops every review the round runs at the same
/// moment, within the bounds of one review's stop. The review's output goes to files with no name,
/// which a round killed meanwhile cannot leave behind.
fn start_review(
    state: &Path,
    item: &Object,
    file: &Path,
    index: usize,
    done: mpsc::Sender<Finished>,
) -> Result<()> {
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    let mut command = Command::new(crate::fsx::me()?);
    command
        .arg("review")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = eevee_os::process::spawn_in_session(&mut command)?;
    let lock = work::lock_path(state, item);
    std::thread::spawn(move || {
        let pid = child.id() as i64;
        // How much of its error output the review had printed when it began to finish.
        let mut sent: Option<usize> = None;
        let ended = proc::wait_ticking(&mut child, None, &mut || {
            // The lock's pid tells this review's mark from one a review killed in its cleanup left.
            if sent.is_none()
                && lock.join(status::FINISHING).exists()
                && eevee_os::run_lock::pid_in(&lock).map(i64::from) == Some(pid)
            {
                let so_far = printed(&err);
                sent = Some(so_far.len());
                let _ = done.send(Finished {
                    index,
                    ended: Ended::Exited(0),
                    out: printed(&out),
                    err: so_far,
                    finishing: true,
                });
            }
        });
        let err = printed(&err);
        let _ = done.send(Finished {
            index,
            ended,
            out: printed(&out),
            err: err.get(sent.unwrap_or(0)..).unwrap_or_default().to_string(),
            finishing: false,
        });
    });
    Ok(())
}

/// What a child wrote so far to file, a file with no name that it has as its output. pread reads it
/// without moving the offset the child writes at, which the two share.
fn printed(file: &fs::File) -> String {
    use std::os::unix::fs::FileExt;
    let mut bytes = vec![0; file.metadata().map_or(0, |m| m.len() as usize)];
    let read = file.read_at(&mut bytes, 0).unwrap_or(0);
    bytes.truncate(read);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether item's PR's last review wrote its findings and still holds its lock while it cleans up
/// (status::FINISHING), so a new review of the PR cannot take the lock yet and waits for it.
fn finishing(state: &Path, item: &Object) -> bool {
    let lock = work::lock_path(state, item);
    lock.join(status::FINISHING).exists() && lock::holder(state, &lock, "whooper-review").is_some()
}

/// How many reviews a round runs at once while a busy Mac holds it lower.
const LIGHT_PARALLEL: usize = 2;

/// How many reviews may run now, with why when that is fewer than the limit: [review]
/// provider_parallel when eevee's config runs reviews on a provider, whose environments hold their
/// load; else [review] local_parallel, or at most LIGHT_PARALLEL when the 1-minute load average is
/// above [review] busy_load_per_cpu times the CPU cores, since then reviews running at once slow each
/// other down, and the connections step's language servers run out of time.
fn parallel_for(whooper: &Whooper, on_provider: bool) -> (usize, Option<String>) {
    if on_provider {
        return (whooper.limits.provider_parallel, None);
    }
    let parallel = whooper.limits.local_parallel;
    if parallel <= LIGHT_PARALLEL {
        return (parallel, None);
    }
    let mut load = [0.0f64; 1];
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let busy = whooper.limits.busy_load_per_cpu * cpus as f64;
    if unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1 && load[0] > busy {
        return (
            LIGHT_PARALLEL,
            Some(format!("the Mac is busy (load {:.1})", load[0])),
        );
    }
    (parallel, None)
}

/// How many of the round's review slots the fix agents reviews started on their own hold
/// (fixing::running). They run on this Mac, so they count toward [review] local_parallel only; with
/// reviews on a provider they take none of provider_parallel, and the swarm checkout folders, 6 per
/// repo, bound them instead.
fn fixers(whooper: &Whooper, on_provider: bool) -> usize {
    match on_provider {
        true => 0,
        false => crate::fixing::running(&whooper.state),
    }
}

/// Why the queue waits when fixers automatic fix agents hold review slots, whether or not reviews
/// alone would fill the limit; none when no fixer runs.
fn fixers_hold(fixers: usize) -> Option<String> {
    match fixers {
        0 => None,
        1 => Some("an automatic fix agent runs".to_string()),
        n => Some(format!("{n} automatic fix agents run")),
    }
}

fn local_clock() -> String {
    fsx::now().strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn notify(whooper: &Whooper, title: &str, message: &str) {
    if let Some(script) = whooper.notify()
        && !run_notify(&script, title, message)
    {
        println!("notify failed: {title}");
    }
}

/// Runs the [schedule] notify script as <script> <title> <message>, and says whether it succeeded.
pub fn run_notify(script: &Path, title: &str, message: &str) -> bool {
    Command::new(script)
        .args([title, message])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_locked()
        .is_ok_and(|s| s.success())
}

fn save(path: &Path, value: &Value) -> Result<()> {
    eevee_os::fs::write_atomic(path, (fsx::pretty(value) + "\n").as_bytes(), 0o600)?;
    Ok(())
}

/// Removes what reviews that no longer run left (clean::sweep) and says what it removed. A failure only
/// says so, and a stop fails.
fn sweep(state: &Path) -> Result<()> {
    match clean::sweep(state, true) {
        Ok(swept) => {
            if let Some(line) = swept.removed_line() {
                println!("=== {} {line}", local_clock());
            }
            Ok(())
        }
        Err(_) if signals::stopping() => Err(proc::stopped()),
        Err(e) => {
            println!("=== {} the cleanup failed: {}", local_clock(), e.message);
            Ok(())
        }
    }
}

/// Trims the reviews' Go build cache once it holds more than [review] go_cache_gb (clean::trim_go_cache)
/// and says so: after each review the round sees end, and at the round's end, so a round of many
/// reviews does not fill the disk before it ends.
fn trim_go_cache(whooper: &Whooper) {
    let cache = whooper.go_cache();
    let trim = clean::trim_go_cache(&whooper.state, &cache, clean::go_cache_cap(whooper), true);
    if trim.before <= clean::go_cache_cap(whooper) {
        return;
    }
    println!(
        "=== {} trimmed the Go build cache {} from {} to {}{}",
        local_clock(),
        cache.display(),
        clean::size(trim.before),
        clean::size(trim.after),
        trim.held_back
            .map(|why| format!(", as {why}; the next trim goes on"))
            .unwrap_or_default()
    );
}

/// Deletes what idle checkout folders and killed go builds in TMPDIR hold (clean::trim_idle) and says
/// how much of each, at the round's end.
fn trim_idle(whooper: &Whooper) {
    let freed = clean::trim_idle(whooper.limits.local_parallel, &std::env::temp_dir());
    let parts: Vec<String> = [
        (
            freed.trees,
            "the worktrees of checkout folders unused for 3 days",
        ),
        (
            freed.builds,
            "node_modules and Rust target folders in checkout folders unused for a day",
        ),
        (
            freed.go_work,
            "go-build folders in TMPDIR unchanged for a day",
        ),
    ]
    .iter()
    .filter(|(bytes, _)| *bytes > 0)
    .map(|(bytes, what)| format!("{} of {what}", clean::size(*bytes)))
    .collect();
    if !parts.is_empty() {
        println!(
            "=== {} freed {}: {}",
            local_clock(),
            clean::size(freed.trees + freed.builds + freed.go_work),
            parts.join(", ")
        );
    }
}

/// Trims the node_modules folders the checkout folders keep once they hold more than [review]
/// node_modules_gb (clean::trim_node_modules) and says so, at the round's end.
fn trim_node_modules(whooper: &Whooper) {
    let cap = clean::node_modules_cap(whooper);
    let trim = clean::trim_node_modules(cap, true);
    if trim.before <= cap {
        return;
    }
    println!(
        "=== {} trimmed the checkouts' node_modules from {} to {}{}",
        local_clock(),
        clean::size(trim.before),
        clean::size(trim.after),
        trim.held_back
            .map(|why| format!(", as {why}; the next trim goes on"))
            .unwrap_or_default()
    );
}

/// The file whooper rerun, whooper request --queue, a sync the user runs, and whooper start write in the
/// state folder once they queued reviews or asked for listed ones, to ask whooper run to start them now
/// (start_now).
pub const RUN_NOW: &str = "run-now";

/// Whether the user queued reviews that wait to start now: RUN_NOW is there and Whooper is not paused.
/// While Whooper is paused, RUN_NOW stays, so whooper resume starts them.
fn user_queued(state: &Path) -> bool {
    state.join(RUN_NOW).exists() && !state.join("paused").exists()
}

/// The PR of a work item, as owner/repo#123.
pub fn pr_of(item: &Object) -> String {
    format!("{}#{}", str_of(item, "repo").unwrap_or(""), item["pr"])
}

/// Whether the user asked for item's review (crate::select::asked_by_user).
pub fn asked(state: &Path, item: &Object) -> bool {
    let record = read_object(&work::record_path(state, item));
    crate::select::asked_by_user(item, record.as_ref().and_then(|r| str_of(r, "status")))
}

/// Adds to the round's queue, whose items from next on wait to start, the reviews the user queued
/// since the round last looked, when user_queued says so: it takes RUN_NOW, then reads them
/// (crate::select::select_user), so a review queued after it took RUN_NOW asks again. Each goes after
/// the waiting reviews the user asked for and before the rest, as select orders them. A PR whose review
/// runs is left out; a PR the queue already holds keeps its place when the user asked for it, with the
/// item the user queued now, and otherwise moves up. Returns how many it added or moved.
fn add_user_work(
    whooper: &Whooper,
    queue: &mut Vec<Object>,
    next: usize,
    running: &BTreeMap<usize, String>,
) -> usize {
    let state = &whooper.state;
    if !user_queued(state) || fs::remove_file(state.join(RUN_NOW)).is_err() {
        return 0;
    }
    let found = match crate::select::select_user(state, &config::Reviewed::of(&whooper.values)) {
        Ok(found) => found,
        Err(e) => {
            println!(
                "=== {} could not read the reviews you queued: {}",
                local_clock(),
                e.message
            );
            return 0;
        }
    };
    let mut added = 0;
    for item in found {
        let pr = pr_of(&item);
        if running.values().any(|p| *p == pr) {
            continue;
        }
        if let Some(at) = (next..queue.len()).find(|&i| pr_of(&queue[i]) == pr) {
            if asked(state, &queue[at]) {
                queue[at] = item;
                continue;
            }
            queue.remove(at);
        }
        let at = (next..queue.len())
            .find(|&i| !asked(state, &queue[i]))
            .unwrap_or(queue.len());
        println!(
            "--- {pr} {}: you queued it, so it starts next",
            str_of(&item, "kind").unwrap_or("")
        );
        queue.insert(at, item);
        added += 1;
    }
    added
}

/// What GitHub says now of the PR of items[next], whose review is about to start: its state, head, and
/// base, with settles its activity for those that wait for their PR to settle (sync::Look), or None
/// when GitHub couldn't say. Unless looked holds the PR already, it asks, in one
/// read (sync::look), about the PRs of the free items from next on, the reviews that start now, and
/// notes what it found in looked; a read that fails says why once and lets their reviews start as
/// before.
fn look_now(
    whooper: &Whooper,
    items: &[Object],
    next: usize,
    free: usize,
    settles: bool,
    looked: &mut BTreeMap<String, Option<sync::Look>>,
) -> Option<sync::Look> {
    let pr = pr_of(&items[next]);
    if !looked.contains_key(&pr) {
        let batch: Vec<sync::Asked> = items[next..(next + free.max(1)).min(items.len())]
            .iter()
            .map(|i| sync::Asked {
                repo: str_of(i, "repo").unwrap_or("").to_string(),
                pr: i["pr"].as_i64().unwrap_or(0),
                base_ref: str_of(i, "base_ref").unwrap_or("").to_string(),
                activity: settles && crate::settle::applies(&whooper.state, i),
            })
            .collect();
        let found = config::read_sync(&whooper.values)
            .map_err(|e| e.message)
            .and_then(|settings| sync::look(&whooper.state, &settings, &batch));
        let found = found.unwrap_or_else(|why| {
            println!(
                "=== {} could not check on GitHub that {} still open, so {} as before: {why}",
                local_clock(),
                if batch.len() == 1 {
                    format!("{pr} is")
                } else {
                    format!("{} PRs are", batch.len())
                },
                if batch.len() == 1 {
                    "its review starts"
                } else {
                    "their reviews start"
                },
            );
            vec![]
        });
        for asked in &batch {
            let look = found
                .iter()
                .find(|l| l.repo == asked.repo && l.pr == asked.pr)
                .cloned();
            looked.insert(format!("{}#{}", asked.repo, asked.pr), look);
        }
    }
    looked.get(&pr).cloned().flatten()
}

/// When item, a sync's re-review or follow-up, may start once its PR settled (crate::settle::check),
/// or None when it starts now; a list write that fails says so and lets it start.
fn settle_at(
    state: &Path,
    item: &mut Object,
    look: Option<&sync::Look>,
    minutes: i64,
) -> Option<i64> {
    let now = jiff::Timestamp::now().as_second();
    crate::settle::check(state, item, look, minutes, now).unwrap_or_else(|e| {
        println!(
            "=== {} could not save that {} waits for its PR to settle, so it starts now: {}",
            local_clock(),
            pr_of(item),
            e.message
        );
        None
    })
}

/// Writes the round's queue to items/selected.jsonl, which whooper status reads for the PRs the round
/// reviews.
fn write_selected(items: &Path, queue: &[Object]) -> Result<()> {
    let text: String = queue
        .iter()
        .map(|i| serde_json::to_string(i).unwrap() + "\n")
        .collect();
    eevee_os::fs::write_atomic(&items.join("selected.jsonl"), text.as_bytes(), 0o600)?;
    Ok(())
}

/// Notes in round.json the reviews that run and the PRs that wait to start, in the order they start,
/// which whooper status and start_now read.
fn note(record: &mut Object, queue: &[Object], next: usize, running: &BTreeMap<usize, String>) {
    record.insert(
        "reviewing".into(),
        json!(running.values().collect::<Vec<_>>()),
    );
    record.insert(
        "queued".into(),
        json!(
            queue[next.min(queue.len())..]
                .iter()
                .map(pr_of)
                .collect::<Vec<_>>()
        ),
    );
}

/// What the thread of a check beside the round's reviews says (check_apart): the step it reached, as
/// round.json names it, then the work it selected, or why it failed.
enum Checked {
    Step(&'static str),
    Done(std::result::Result<Vec<Object>, String>),
}

/// Takes whooper check's ask (CHECK_NOW), and returns when whooper check asked and who asked, as the
/// round logs it, or None without one. whooper run's own ask (Polls) says schedule after its time.
fn take_check(state: &Path) -> Option<(i64, &'static str)> {
    let ask = state.join(CHECK_NOW);
    let asked = fsx::read_text(&ask)?;
    fs::remove_file(&ask).ok()?;
    let mut words = asked.split_whitespace();
    let at = words
        .next()
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| jiff::Timestamp::now().as_second());
    let by = match words.next() {
        Some("schedule") => "as [schedule] interval_minutes passed since the last poll started",
        _ => "as whooper check asked",
    };
    Some((at, by))
}

/// Starts, in a thread of its own, a check beside the round's reviews, the steps a whole round takes
/// before its reviews: a sync (sync_apart), the fetch, and the poll, each a process of its own, as the
/// round's are, so a stop stops them, then select. The round's loop reads what the thread says and adds
/// the work to its queue itself (add_checked), so the queue, the review locks, and the parallel limit
/// stay the round's alone.
fn check_apart(state: &Path, repos: config::Reviewed) -> mpsc::Receiver<Checked> {
    let (tell, said) = mpsc::channel();
    let state = state.to_path_buf();
    std::thread::spawn(move || {
        let found = (|| {
            match sync_apart(&state, false) {
                Ok(Some(line)) => println!("=== {} {line}", local_clock()),
                Ok(None) => return Err("stopped".to_string()),
                Err(e) => println!("=== {} sync failed: {e}", local_clock()),
            }
            println!("=== {} poll", local_clock());
            for (step, command) in [("The GitHub fetch", "fetch"), ("The Slack poll", "poll")] {
                let _ = tell.send(Checked::Step(command));
                match child(&[command], Stdio::inherit()) {
                    Ok(Ended::Exited(0)) => {}
                    Ok(Ended::Exited(_)) => return Err(format!("{step} failed")),
                    Ok(_) => return Err("stopped".to_string()),
                    Err(e) => return Err(format!("{step} failed: {}", e.message)),
                }
            }
            let _ = tell.send(Checked::Step("start"));
            crate::select::select(&state, &repos).map_err(|e| {
                if !e.message.is_empty() {
                    eprintln!("{}", e.message);
                }
                "Selecting the work failed".to_string()
            })
        })();
        let _ = tell.send(Checked::Done(found));
    });
    said
}

/// Adds to the end of the round's queue, whose items from next on wait to start, the work a check
/// beside the round selected (check_apart), in select's order, and returns the PRs it added. A PR whose
/// review runs, that the queue holds, or whose review waits for its PR to settle is left out, so no PR
/// gets a second review; select already leaves out the reviews this round ended.
fn add_checked(
    queue: &mut Vec<Object>,
    next: usize,
    running: &BTreeMap<usize, String>,
    settling: Option<&Value>,
    found: Vec<Object>,
) -> Vec<String> {
    let settling = settling.and_then(Value::as_array);
    let mut added = vec![];
    for item in found {
        let pr = pr_of(&item);
        if running.values().any(|p| *p == pr)
            || settling.is_some_and(|prs| prs.iter().any(|p| *p == *pr))
            || queue[next.min(queue.len())..]
                .iter()
                .any(|i| pr_of(i) == pr)
        {
            continue;
        }
        println!(
            "--- {pr} {}: the check found it, so it joins the round's queue",
            str_of(&item, "kind").unwrap_or("")
        );
        queue.push(item);
        added.push(pr);
    }
    added
}

/// The file a round writes in the state folder once a check beside its reviews started the reviews that
/// may start now, which whooper check reads: when whooper check asked, the check's result and why it
/// failed, and of the PRs it added, those whose reviews run, wait in the queue, wait for their PR to
/// settle, or ended, as round.json's fields of those names give them.
pub const LAST_CHECK: &str = "last-check.json";

/// Writes LAST_CHECK from the round's record and what the check that ended found (check_ended).
fn write_last_check(state: &Path, record: &Object, ended: &Value) -> Result<()> {
    let added = ended["added"].as_array().cloned().unwrap_or_default();
    let list = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let only = |key: &str| {
        json!(
            list(key)
                .into_iter()
                .filter(|pr| added.contains(pr))
                .collect::<Vec<_>>()
        )
    };
    let from = ended["reviews_from"].as_u64().unwrap_or(0) as usize;
    let reviews: Vec<Value> = list("reviews")
        .into_iter()
        .skip(from)
        .filter(|r| added.contains(&r["pr"]))
        .collect();
    save(
        &state.join(LAST_CHECK),
        &json!({"asked_at": ended["asked_at"], "result": ended["result"], "reason": ended["reason"],
                "reviewing": only("reviewing"), "queued": only("queued"),
                "settling": only("settling"), "reviews": reviews}),
    )
}

/// How a review the user just queued starts, as start_now finds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// It started.
    Started,
    /// It waits in the running round's queue for a review to finish, behind this many.
    Waits(usize),
    /// It waits for activity on its PR to settle, until this Unix time (src/settle.rs).
    Settles(i64),
    /// Whooper is paused; whooper resume starts it.
    Paused,
    /// whooper run is not running; it starts once whooper run does.
    NotRunning,
    /// Neither started nor in a queue yet, as while a round polls.
    Pending,
}

/// How long start_now waits for the reviews to start or wait in a round's queue.
const START_WAIT: Duration = Duration::from_secs(3);

/// Asks whooper run to start the reviews of items, which the user just queued, now, and says how each
/// starts. It writes RUN_NOW, which whooper run takes within 200 ms to start a round of the user's
/// reviews alone while no round runs, and which the round that runs takes to add them to its queue
/// (add_user_work). It waits up to START_WAIT for each review to start, as its record leaving retry, a
/// start-now ask ending (crate::select::start_waits), or round.json listing it as reviewing shows, to
/// wait in the round's queue, or to wait for its PR to settle (src/settle.rs). Whatever the [schedule]
/// hours, but not while Whooper is paused.
pub fn start_now(state: &Path, items: &[Object]) -> Vec<Start> {
    let _ = eevee_os::fs::write_atomic(
        &state.join(RUN_NOW),
        format!("{}\n", jiff::Timestamp::now().as_second()).as_bytes(),
        0o600,
    );
    if state.join("paused").exists() {
        return vec![Start::Paused; items.len()];
    }
    if lock::holder(state, &state.join("run.lock"), "whooper-run").is_none() {
        return vec![Start::NotRunning; items.len()];
    }
    let deadline = std::time::Instant::now() + START_WAIT;
    loop {
        let round_lock = state.join("round.lock");
        let round = eevee_os::run_lock::pid_in(&round_lock)
            .and_then(|_| fsx::read_json(&round_lock.join("round.json")))
            .unwrap_or(Value::Null);
        let listed = |key: &str, pr: &str| {
            round[key]
                .as_array()
                .and_then(|prs| prs.iter().position(|p| p == pr))
        };
        let starts: Vec<Start> = items
            .iter()
            .map(|item| {
                let pr = pr_of(item);
                if !crate::select::start_waits(state, item) || listed("reviewing", &pr).is_some() {
                    Start::Started
                } else if let Some(ahead) = listed("queued", &pr) {
                    Start::Waits(ahead)
                } else if let Some(at) =
                    crate::settle::until(state, item, jiff::Timestamp::now().as_second())
                {
                    Start::Settles(at)
                } else {
                    Start::Pending
                }
            })
            .collect();
        if !starts.contains(&Start::Pending) || std::time::Instant::now() > deadline {
            return starts;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The file in the running round's lock folder that says whooper unqueue took item off that round's
/// queue: unqueued/<owner>-<repo>-<pr>.json, holding the item. It goes with the round's lock, so it
/// holds back nothing in a later round.
fn unqueued_path(state: &Path, item: &Object) -> std::path::PathBuf {
    let name = work::recheck_path(state, item);
    state
        .join("round.lock")
        .join("unqueued")
        .join(name.file_name().unwrap_or_default())
}

/// Takes item, a review the running round's queue holds, off that queue, which drops it before it
/// starts (dropped); with no round running, there is nothing to take it off.
pub fn unqueue(state: &Path, item: &Object) -> Result<()> {
    let path = unqueued_path(state, item);
    let folder = path.parent().unwrap();
    // Not create_dir_all: a round that ended has no lock folder, which this must not make again.
    if let Err(e) = fs::create_dir(folder)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Ok(());
    }
    eevee_os::fs::write_atomic(&path, (serde_json::to_string(item)?).as_bytes(), 0o600)?;
    Ok(())
}

/// Why the running round drops item from its queue before it starts it, or None when nothing does: the
/// user's hold on the PR at the item's head (crate::decide::hold), or whooper unqueue took this very
/// item off the round's queue (unqueue).
pub fn dropped(state: &Path, item: &Object) -> Option<&'static str> {
    let hold = crate::decide::hold_at(
        state,
        str_of(item, "repo").unwrap_or_default(),
        item["pr"].as_i64().unwrap_or(0),
        str_of(item, "head_sha").unwrap_or_default(),
    );
    match hold {
        crate::decide::Hold::Parked => Some("you parked it"),
        crate::decide::Hold::Done => Some("you marked it done"),
        crate::decide::Hold::Removed => Some("you took it off the list"),
        crate::decide::Hold::None => read_object(&unqueued_path(state, item))
            .is_some_and(|unqueued| &unqueued == item)
            .then_some("you took it off the queue"),
    }
}

/// Waits up to START_WAIT for the running round's queue, as round.json lists it, to no longer hold pr,
/// as once the round dropped a review the user took off the queue or held back.
pub fn wait_dropped(state: &Path, pr: &str) {
    let deadline = std::time::Instant::now() + START_WAIT;
    while std::time::Instant::now() < deadline {
        let round_lock = state.join("round.lock");
        let holds = eevee_os::run_lock::pid_in(&round_lock)
            .and_then(|_| fsx::read_json(&round_lock.join("round.json")))
            .is_some_and(|round| {
                round["queued"]
                    .as_array()
                    .is_some_and(|prs| prs.iter().any(|p| p == pr))
            });
        if !holds {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The recheck list's items a sync the user ran or whooper start asked to start now (start_listed):
/// those select would start, each with how it starts, and those it holds back, with why.
pub struct Asked {
    pub work: Vec<Object>,
    pub starts: Vec<Start>,
    pub drops: Vec<(Object, String)>,
}

/// Starts now, whatever the [schedule] hours, the recheck list's items that keep and that a round would
/// start (crate::select::select_listed): it asks for each to start (crate::work::ask_start), then asks
/// whooper run to start them (start_now). The list's holds stay, unlike a rerun's: select drops a
/// skipped or removed review's item; a pause holds them until whooper resume. Without skips_settle, as for a sync the user runs, a sync's
/// re-reviews and follow-ups still wait for their PRs to settle (src/settle.rs); whooper start passes
/// it.
pub fn start_listed(
    whooper: &Whooper,
    keep: impl Fn(&Object) -> bool,
    skips_settle: bool,
) -> Result<Asked> {
    let state = &whooper.state;
    let selection =
        crate::select::select_listed(state, &config::Reviewed::of(&whooper.values), keep)?;
    for item in &selection.work {
        work::ask_start(state, item, skips_settle)?;
    }
    let starts = if selection.work.is_empty() {
        vec![]
    } else {
        start_now(state, &selection.work)
    };
    Ok(Asked {
        work: selection.work,
        starts,
        drops: selection.drops,
    })
}

/// What a listed item's review is, as the page and a sync name it: a follow-up, or else a re-review.
pub fn noun(item: &Object) -> (&'static str, &'static str) {
    if str_of(item, "kind") == Some(crate::follow_up::KIND) {
        ("follow-up", "follow-ups")
    } else {
        ("re-review", "re-reviews")
    }
}

/// whooper round, and with user, whooper round --user: a round of the reviews the user queued alone
/// (crate::select::select_user), which whooper run starts once the user queues one, whatever the
/// [schedule] hours. It skips the cleanup, the sync, and the poll, so the reviews start at once; it
/// leaves last-round.json to the scheduled rounds, and adds itself to the history only when it
/// reviewed something.
pub fn round(user: bool) -> Result<()> {
    let whooper = Whooper::load()?;
    let state = whooper.state.clone();
    let items = state.join("items");
    fs::create_dir_all(&items)?;
    signals::catch();
    let lock_dir = state.join("round.lock");
    let record_path = lock_dir.join("round.json");
    let started = jiff::Timestamp::now().as_second();
    let held = match run_lock::take(&state, "round.lock", &lock::program("whooper-round"), |l| {
        save(
            &l.join("round.json"),
            &json!({"started_at": started, "step": if user { "start" } else { "sync" }, "selected": null,
                    "reviewing": [], "queued": [], "settling": [], "reviews": [], "user": user}),
        )
        .map_err(|e| std::io::Error::other(e.message))
    }) {
        Ok(held) => held,
        Err(run_lock::Taken::Held { pid }) => crate::fail!(
            "whooper-round: a round is already running, in process {pid}; see {}/pid",
            lock_dir.display()
        ),
        Err(run_lock::Taken::Io(e)) => return Err(e.into()),
    };
    let mut record: Object = read_object(&record_path).unwrap_or_default();
    let mut result = "interrupted";
    let mut reason: Option<String> = None;
    let outcome = (|| -> Result<()> {
        let mut selected_items = vec![];
        if user {
            println!("=== {} the reviews you queued", local_clock());
            selected_items =
                crate::select::select_user(&state, &config::Reviewed::of(&whooper.values))?;
            write_selected(&items, &selected_items)?;
        } else {
            sweep(&state)?;
            // Sandboxes kept for follow-ups past their time go, in a process of their own.
            crate::kept::sweep_later(&state, false);
            // Each round starts with a sync, so select sees merged PRs' reviews skipped. A sync that fails
            // only logs: the round goes on without it.
            match config::read_sync(&whooper.values).and_then(|s| sync::sync(&state, &s)) {
                Ok(saved) => println!("=== {} {}", local_clock(), sync::log_line(&saved)),
                Err(e) if e.code == 130 || signals::stopping() => return Err(proc::stopped()),
                Err(e) => println!("=== {} sync failed: {}", local_clock(), e.message),
            }
            println!("=== {} poll", local_clock());
            let steps: [(&str, &str); 3] = [
                ("The GitHub fetch", "fetch"),
                ("The Slack poll", "poll"),
                ("Selecting the work", "select"),
            ];
            for (step, command) in steps {
                record.insert(
                    "step".into(),
                    json!(if command == "select" {
                        "start"
                    } else {
                        command
                    }),
                );
                save(&record_path, &Value::Object(record.clone()))?;
                let ok = if command == "select" {
                    match crate::select::select(&state, &config::Reviewed::of(&whooper.values)) {
                        Ok(work) => {
                            selected_items = work;
                            write_selected(&items, &selected_items)?;
                            true
                        }
                        Err(e) => {
                            if !e.message.is_empty() {
                                eprintln!("{}", e.message);
                            }
                            false
                        }
                    }
                } else {
                    match child(&[command], Stdio::inherit())? {
                        Ended::Exited(0) => true,
                        Ended::Exited(_) => false,
                        _ => return Err(proc::stopped()),
                    }
                };
                proc::check()?;
                if !ok {
                    println!("a poll step failed; trying again next round");
                    result = "poll_failed";
                    reason = Some(format!("{step} failed"));
                    return Err(fsx::Exit::new(1, ""));
                }
            }
        }
        println!("selected: {} item(s)", selected_items.len());
        record.insert("selected".into(), json!(selected_items.len()));
        save(&record_path, &Value::Object(record.clone()))?;
        let push = |record: &mut Object, pr: &str, outcome: &str| {
            if let Some(Value::Array(reviews)) = record.get_mut("reviews") {
                reviews.push(json!({"pr": pr, "outcome": outcome}));
            }
        };
        // Reviews that would fail for want of a review model wait for the round after Settings sets one.
        let mut blocked: Option<Value> =
            config::review_model_missing(&whooper.values).map(status::no_review_model);
        let mut waited = 0;
        // [sync] settle_minutes, which a config the sync could not read leaves at 0.
        let settle_minutes = config::read_sync(&whooper.values).map_or(0, |s| s.settle_minutes);
        // The reviews running now, by their place in the selection, each with its PR, and those that
        // wrote their findings and only clean up (status::FINISHING), which no longer count.
        let mut running: BTreeMap<usize, String> = BTreeMap::new();
        let mut cleaning: BTreeMap<usize, String> = BTreeMap::new();
        let (done, finished) = mpsc::channel::<Finished>();
        let mut next = 0;
        // The item whose start the round said it holds back, so it says so once.
        let mut announced: Option<usize> = None;
        // The order the user set as the round last read it.
        let mut last_order: Vec<String> = vec![];
        // What GitHub said, as reviews were about to start, of each PR it was asked about since the
        // round last looked for a free slot: its state and base, else None (look_now).
        let mut looked: BTreeMap<String, Option<sync::Look>> = BTreeMap::new();
        // The check whooper check asked for while the round runs its reviews (check_apart): when it
        // asked, and what the check's thread says.
        let mut checking: Option<(i64, mpsc::Receiver<Checked>)> = None;
        // What the check that just ended found, which LAST_CHECK gets once its reviews started.
        let mut check_ended: Option<Value> = None;
        // Whether the round's reviews run on a provider, which the config the round read settles.
        let on_provider = config::provider_for("review").is_ok_and(|p| p.is_some());
        loop {
            looked.clear();
            // whooper check asked for a check while the round runs its reviews: the round syncs,
            // fetches, polls, and selects beside them, round.json's step saying which, and adds what
            // it selected to its queue, so no second round starts.
            if checking.is_none()
                && !signals::stopping()
                && record.get("step") == Some(&json!("reviews"))
                && let Some((asked, by)) = take_check(&state)
            {
                println!(
                    "=== {} checking now beside the round's reviews, {by}",
                    local_clock()
                );
                record.insert("step".into(), json!("sync"));
                record.insert("check".into(), json!({"asked_at": asked}));
                save(&record_path, &Value::Object(record.clone()))?;
                let repos = config::Reviewed::of(&whooper.values);
                checking = Some((asked, check_apart(&state, repos)));
            }
            let said: Vec<Checked> = checking
                .as_ref()
                .map(|(_, said)| said.try_iter().collect())
                .unwrap_or_default();
            let mut checked = false;
            for said in said {
                match said {
                    Checked::Step(step) => {
                        record.insert("step".into(), json!(step));
                        save(&record_path, &Value::Object(record.clone()))?;
                    }
                    Checked::Done(found) => {
                        let asked = checking.take().map_or(0, |(asked, _)| asked);
                        let reviews_from = record
                            .get("reviews")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        let (result, reason, added) = match found {
                            Ok(found) => {
                                let added = add_checked(
                                    &mut selected_items,
                                    next,
                                    &running,
                                    record.get("settling"),
                                    found,
                                );
                                ("done", None, added)
                            }
                            Err(reason) => {
                                println!("the check beside the round failed: {reason}");
                                ("poll_failed", Some(reason), vec![])
                            }
                        };
                        checked = !added.is_empty();
                        check_ended = Some(json!({"asked_at": asked, "result": result,
                                                  "reason": reason, "added": added,
                                                  "reviews_from": reviews_from}));
                    }
                }
            }
            // The reviews the user queued since the round started go ahead of the rest that wait.
            // round.json lists them once they started or wait for a slot, below, so start_now never
            // reads one as waiting that starts at once.
            let added = (!signals::stopping()
                && add_user_work(&whooper, &mut selected_items, next, &running) > 0)
                || checked;
            // The reviews that wait start in the order the user set (crate::queue_order), which the
            // round reads again each time it looks, so a move counts from the next free slot on.
            let order = crate::queue_order::read(&state);
            let mut reordered = false;
            if added || order != last_order {
                let waiting = selected_items.split_off(next.min(selected_items.len()));
                let arranged = crate::queue_order::arrange_items(&state, &order, waiting.clone());
                reordered = arranged != waiting;
                selected_items.extend(arranged);
                last_order = order;
            }
            // A review the user took off the queue, or held back, leaves it before it starts.
            let mut dropped = false;
            let mut at = next;
            while at < selected_items.len() {
                if let Some(why) = self::dropped(&state, &selected_items[at]) {
                    let item = selected_items.remove(at);
                    println!(
                        "--- {} {} not started: {why}",
                        pr_of(&item),
                        str_of(&item, "kind").unwrap_or("")
                    );
                    dropped = true;
                } else {
                    at += 1;
                }
            }
            if added || reordered || dropped {
                announced = None;
                write_selected(&items, &selected_items)?;
                record.insert("selected".into(), json!(selected_items.len()));
            }
            if dropped {
                note(&mut record, &selected_items, next, &running);
                save(&record_path, &Value::Object(record.clone()))?;
            }
            // Reviews start in the queue's order, while fewer than parallel_for run. Once one
            // stopped at a cause that stops every review, the rest wait; those running go on.
            // fixer_held says the next one waited for a slot a fix agent held, which may have ended
            // since: the round then looks again rather than end with it unstarted.
            let mut fixer_held = false;
            while next < selected_items.len() && !signals::stopping() {
                if blocked.is_none() {
                    // A PR whose last review wrote its findings and still cleans up holds its lock
                    // until the cleanup ends, so its next review waits, and a later one goes first.
                    if finishing(&state, &selected_items[next]) {
                        let Some(later) = (next + 1..selected_items.len())
                            .find(|&i| !finishing(&state, &selected_items[i]))
                        else {
                            break;
                        };
                        let item = selected_items.remove(later);
                        selected_items.insert(next, item);
                    }
                    let (limit, why) = parallel_for(&whooper, on_provider);
                    // The fix agents reviews started on their own hold slots too while they run
                    // (fixers). A review holds its fixer's slot right before it begins to finish, so
                    // until the round sees it finishing, it counts twice for a moment.
                    let fixers = fixers(&whooper, on_provider);
                    // `whooper sandbox run`'s sandboxes share provider_parallel with the reviews.
                    let checks = match on_provider {
                        true => crate::kept::checks(&state),
                        false => 0,
                    };
                    let busy = running.len() + fixers + checks;
                    let why = why.or_else(|| fixers_hold(fixers)).or_else(|| {
                        (checks > 0).then(|| {
                            format!(
                                "{} hold provider slots",
                                fsx::plural(checks, "check sandbox", "check sandboxes")
                            )
                        })
                    });
                    // How many reviews may start now, the next one among them.
                    let free = limit.saturating_sub(busy);
                    if busy >= limit {
                        fixer_held = fixers > 0;
                        // round.json's held says why the queue waits, which its rows show.
                        let now = json!(why);
                        if record.get("held").unwrap_or(&Value::Null) != &now {
                            record.insert("held".into(), now);
                            save(&record_path, &Value::Object(record.clone()))?;
                        }
                        if let Some(why) = why.filter(|_| announced != Some(next)) {
                            let item = &selected_items[next];
                            println!(
                                "--- {}#{} waits until fewer than {limit} reviews run: {why}",
                                str_of(item, "repo").unwrap_or(""),
                                item["pr"]
                            );
                            announced = Some(next);
                        }
                        break;
                    }
                    // A sync's re-review or follow-up waits for its PR to settle (src/settle.rs): one
                    // whose settles_at is still to come waits without a look at GitHub.
                    let settling =
                        settle_minutes > 0 && crate::settle::applies(&state, &selected_items[next]);
                    let mut settles = if settling {
                        settle_at(&state, &mut selected_items[next], None, settle_minutes)
                    } else {
                        None
                    };
                    let look = if settles.is_some() {
                        None
                    } else {
                        look_now(
                            &whooper,
                            &selected_items,
                            next,
                            free,
                            settle_minutes > 0,
                            &mut looked,
                        )
                    };
                    // A review of a PR GitHub merged or closed since the round's data was read does
                    // not start: there is nothing left to review, which is no failure.
                    if let Some(state_on_github) = look
                        .as_ref()
                        .map(|l| l.state.clone())
                        .filter(|s| s != "open")
                    {
                        let item = selected_items.remove(next);
                        let pr = pr_of(&item);
                        println!(
                            "--- {pr} {} not started: {state_on_github} on GitHub, so there is nothing to review",
                            str_of(&item, "kind").unwrap_or("")
                        );
                        if let Err(e) = work::unlist(&state, &item) {
                            println!(
                                "=== {} could not take {pr} off the recheck list: {}",
                                local_clock(),
                                e.message
                            );
                        }
                        announced = None;
                        push(&mut record, &pr, "not_reviewed");
                        write_selected(&items, &selected_items)?;
                        record.insert("selected".into(), json!(selected_items.len()));
                        note(&mut record, &selected_items, next, &running);
                        save(&record_path, &Value::Object(record.clone()))?;
                        continue;
                    }
                    if settling && settles.is_none() {
                        settles = settle_at(
                            &state,
                            &mut selected_items[next],
                            look.as_ref(),
                            settle_minutes,
                        );
                    }
                    // It stays on the recheck list, and whooper run asks for a round once it may
                    // start (settle::Wake).
                    if let Some(at) = settles {
                        let item = selected_items.remove(next);
                        if let Some(Value::Array(prs)) = record.get_mut("settling") {
                            prs.push(json!(pr_of(&item)));
                        }
                        println!(
                            "--- {} {} waits for activity on the PR to settle: starts after {}",
                            pr_of(&item),
                            str_of(&item, "kind").unwrap_or(""),
                            jiff::Timestamp::from_second(at)
                                .map(|t| t
                                    .to_zoned(jiff::tz::TimeZone::system())
                                    .strftime("%H:%M:%S")
                                    .to_string())
                                .unwrap_or_default()
                        );
                        announced = None;
                        write_selected(&items, &selected_items)?;
                        record.insert("selected".into(), json!(selected_items.len()));
                        note(&mut record, &selected_items, next, &running);
                        save(&record_path, &Value::Object(record.clone()))?;
                        continue;
                    }
                    // A review reads the head GitHub has now, as after a push while it waited.
                    if let Some(look) = look.as_ref().filter(|l| l.state == "open")
                        && let Some(note) =
                            work::move_to_head(&state, &mut selected_items[next], &look.head)?
                    {
                        println!("--- {} {note}", pr_of(&selected_items[next]));
                    }
                    // A review fetches the base GitHub has now, as after its parent PR merged and
                    // GitHub deleted the branch it was queued against.
                    if let Some(look) = &look
                        && let Some(note) =
                            crate::base_change::refresh(&mut selected_items[next], &look.base)
                    {
                        println!("--- {} {note}", pr_of(&selected_items[next]));
                    }
                    if signals::stopping() {
                        break;
                    }
                }
                let index = next;
                next += 1;
                let item = &selected_items[index];
                let pr = format!("{}#{}", str_of(item, "repo").unwrap_or(""), item["pr"]);
                let kind = str_of(item, "kind").unwrap_or("");
                let file = items.join(format!(
                    "{}-{}-{kind}.json",
                    str_of(item, "repo").unwrap_or("").replacen('/', "-", 1),
                    item["pr"]
                ));
                eevee_os::fs::write_atomic(
                    &file,
                    (serde_json::to_string(item)? + "\n").as_bytes(),
                    0o600,
                )?;
                if let Some(cause) = &blocked {
                    println!(
                        "--- {pr} {kind} waits for the next round: {}",
                        cause["summary"].as_str().unwrap_or("")
                    );
                    let cause = json!({"id": cause["id"], "summary": cause["summary"], "scope": cause["scope"]});
                    work::wait_review(&state, item, &cause, &whooper.agent("review"))?;
                    push(&mut record, &pr, "waiting");
                    note(&mut record, &selected_items, next, &running);
                    save(&record_path, &Value::Object(record.clone()))?;
                    waited += 1;
                    continue;
                }
                println!("--- review {pr} {kind}");
                start_review(&state, item, &file, index, done.clone())?;
                if let Err(e) = crate::queue_order::forget(&state, std::slice::from_ref(&pr)) {
                    println!(
                        "=== {} could not take {pr} off the queue's order: {}",
                        local_clock(),
                        e.message
                    );
                }
                running.insert(index, pr);
                record.remove("held");
                note(&mut record, &selected_items, next, &running);
                save(&record_path, &Value::Object(record.clone()))?;
            }
            // The round started every review that may start now, as did a check that ended; whooper
            // check reports from here.
            let first_pass = checking.is_none() && record.get("step") != Some(&json!("reviews"));
            if first_pass {
                record.insert("step".into(), json!("reviews"));
            }
            if added || reordered || first_pass {
                note(&mut record, &selected_items, next, &running);
                save(&record_path, &Value::Object(record.clone()))?;
            }
            if let Some(ended) = check_ended.take() {
                write_last_check(&state, &record, &ended)?;
            }
            // A check that runs keeps the round going, so what it selects joins this round, as does a
            // review that waits for its PR's last review to finish cleaning up, or for a slot an
            // automatic fix agent holds. The round ends once every review it started ended, its cleanup
            // included, so whatever follows, such as a restart in place or the trims at its end, finds
            // them done.
            let rest = selected_items.get(next..).unwrap_or_default();
            let waits = blocked.is_none()
                && !signals::stopping()
                && (rest.iter().any(|item| finishing(&state, item))
                    || (!rest.is_empty() && (fixer_held || fixers(&whooper, on_provider) > 0)));
            if running.is_empty()
                && cleaning.is_empty()
                && !waits
                && (checking.is_none() || signals::stopping())
            {
                break;
            }
            // Each review's thread sends once its review ended, or once a stop ended it. Meanwhile the
            // round looks every 200 ms whether the user queued reviews, which may start in a free slot.
            let ended = match finished.recv_timeout(Duration::from_millis(200)) {
                Ok(ended) => ended,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            // A review that counted as ended once it began to finish ended its teardown and cleanup:
            // the rest of its error output comes out.
            if !ended.finishing
                && let Some(pr) = cleaning.remove(&ended.index)
            {
                for line in ended.err.lines() {
                    eprintln!("[{pr}] {line}");
                }
                if !signals::stopping() {
                    trim_go_cache(&whooper);
                }
                continue;
            }
            let pr = running.remove(&ended.index).unwrap_or_default();
            if ended.finishing {
                cleaning.insert(ended.index, pr.clone());
            }
            // The review's error output, which went to a file so that reviews running at once do not
            // mix their lines, comes out whole, each line marked with its PR.
            for line in ended.err.lines() {
                eprintln!("[{pr}] {line}");
            }
            let run = ended.out.lines().next().unwrap_or("").to_string();
            let run = Path::new(&run);
            // A stop leaves the review listed as reviewing, which the round's end reports as
            // interrupted, as it does a stop during the notification below.
            if signals::stopping() {
                continue;
            }
            let outcome = match ended.ended {
                // GitHub merged or closed the PR while the review fetched it (whooper-review's
                // not_reviewed), which is no failure.
                Ended::Exited(_)
                    if !run.as_os_str().is_empty() && run.join(status::NOT_REVIEWED).exists() =>
                {
                    println!(
                        "review of {pr} ended: {}",
                        status::nothing_to_review(run).unwrap_or_default()
                    );
                    "not_reviewed"
                }
                // The head only rebased, so the PR's newest review carried forward to it, as select
                // carries one, and no review ran (crate::rebase::carry_asked).
                Ended::Exited(0)
                    if !run.as_os_str().is_empty() && crate::rebase::carried_by_review(run) =>
                {
                    println!(
                        "review of {pr} ended: {}",
                        crate::rebase::still_applies(run)
                    );
                    "rebased"
                }
                Ended::Exited(0) => {
                    let findings =
                        fsx::read_json(&run.join("findings.json")).unwrap_or(Value::Null);
                    let reason: String = findings["approval"]["reason"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect();
                    // A follow-up says so, with how many of the user's comments the author addressed.
                    let follow_up =
                        crate::follow_up::read(run).map(|_| crate::follow_up::addressed(run));
                    let (title, addressed) = match follow_up {
                        Some(Some(a)) => (
                            format!("Whooper followed up on {pr}"),
                            format!("Your comments: {}. ", a.words()),
                        ),
                        Some(None) => (format!("Whooper followed up on {pr}"), String::new()),
                        None => (format!("Whooper reviewed {pr}"), String::new()),
                    };
                    // A re-review that found nothing new may still carry earlier drafts that
                    // apply, which the message says beside its findings.
                    let carried = match crate::carried::still_apply(run) {
                        0 => String::new(),
                        n => format!(", {}", status::drafts_apply(n)),
                    };
                    notify(
                        &whooper,
                        &title,
                        &format!(
                            "{addressed}{}, {} finding(s){carried}. {reason}",
                            findings["approval"]["verdict"]
                                .as_str()
                                .unwrap_or("")
                                .replace('_', " "),
                            findings["findings"].as_array().map_or(0, Vec::len)
                        ),
                    );
                    "reviewed"
                }
                Ended::Exited(_)
                    if pr.rsplit_once('#').is_some_and(|(repo, n)| {
                        crate::intent::parked(&state, repo, n.parse().unwrap_or(0))
                    }) =>
                {
                    println!("review of {pr} stopped: parked by the user");
                    "failed"
                }
                // The provider had no room for it, which is no failure: it waits for a later round,
                // as the rest of the queue does, with the cause provider_full.
                Ended::Exited(crate::review::env_place::QUOTA) => {
                    println!("review of {pr} held: {}", status::NO_ROOM);
                    blocked = blocked.or_else(|| Some(status::failure_cause("quota", "")));
                    "waiting"
                }
                Ended::Exited(_) => {
                    println!("review of {pr} failed");
                    // The review page shows the end of the review's error output, and where it all is.
                    if !run.as_os_str().is_empty() {
                        crate::review::keep_error_output(run, &ended.err);
                    }
                    let failure = (!run.as_os_str().is_empty())
                        .then(|| fsx::read_json(&run.join("failure.json")))
                        .flatten();
                    let summary = failure
                        .as_ref()
                        .and_then(|f| f["summary"].as_str())
                        .unwrap_or("The review stopped unexpectedly");
                    notify(
                        &whooper,
                        &format!("Whooper: {pr} review failed"),
                        &format!("{summary}. Its review page says more."),
                    );
                    if let Some(failure) = failure
                        && failure["scope"] == "all"
                        && blocked.is_none()
                    {
                        blocked = Some(failure);
                    }
                    "failed"
                }
                _ => continue,
            };
            if signals::stopping() {
                continue;
            }
            push(&mut record, &pr, outcome);
            note(&mut record, &selected_items, next, &running);
            save(&record_path, &Value::Object(record.clone()))?;
            // A review that still cleans up trims once it ended, below: while it runs, the trim spares
            // what its builds may use.
            if !ended.finishing {
                trim_go_cache(&whooper);
            }
        }
        proc::check()?;
        result = "done";
        if waited > 0 {
            reason = Some(format!(
                "{}, so {waited} review(s) wait for the next round",
                blocked
                    .as_ref()
                    .and_then(|b| b["summary"].as_str())
                    .unwrap_or("")
            ));
        }
        Ok(())
    })();
    // Before the signals are ignored, so a stop ends the trim.
    if !signals::stopping() {
        trim_idle(&whooper);
        trim_go_cache(&whooper);
        trim_node_modules(&whooper);
    }
    // However the round ends, round.json becomes last-round.json, with each review still running listed
    // as interrupted, and the history gets the round.
    signals::ignore();
    if eevee_os::run_lock::pid_in(&lock_dir) == Some(std::process::id()) {
        let ended = jiff::Timestamp::now().as_second();
        let mut reviews = record
            .get("reviews")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for pr in record
            .get("reviewing")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            reviews.push(json!({"pr": pr, "outcome": "interrupted"}));
        }
        let selected = record.get("selected").cloned().unwrap_or(Value::Null);
        let last = json!({"started_at": record.get("started_at").cloned().unwrap_or(json!(started)),
                          "ended_at": ended, "result": result, "selected": selected, "reviews": reviews,
                          "settling": record.get("settling").cloned().unwrap_or(json!([]))});
        if !user {
            save(&state.join("last-round.json"), &last)?;
        }
        let reviewed = selected.as_u64().unwrap_or(0) > 0;
        if !user || reviewed {
            let reason = reason.or_else(|| user.then(|| "reviews you queued".to_string()));
            status::add_round(
                &state,
                &json!({"started_at": last["started_at"], "ended_at": ended, "result": result,
                        "selected": if selected.is_null() { json!(0) } else { selected }, "reason": reason}),
            )?;
        }
        drop(held);
    }
    match outcome {
        Err(e) if e.code == 130 || signals::stopping() => Err(proc::stopped()),
        other => other,
    }
}

/// How often whooper run looks for asks' checkout folders whose conversation went idle.
const ASK_LOOK: Duration = Duration::from_secs(60);

/// Lets go the asks' checkout folders whose conversation went idle, with their setup scripts' services
/// (ask_workspace::free_idle), once ASK_LOOK passed since the last look. A teardown script it runs
/// holds up whooper run's loop while it runs, a few seconds for a docker rm.
fn free_idle_asks(looked: &mut Option<std::time::Instant>) {
    if looked.is_some_and(|l| l.elapsed() < ASK_LOOK) || signals::stopping() {
        return;
    }
    *looked = Some(std::time::Instant::now());
    if let Ok(whooper) = Whooper::load() {
        crate::ask_workspace::free_idle(&whooper);
    }
}

/// How often whooper run looks whether a sync is due.
const SYNC_LOOK: Duration = Duration::from_secs(2);

/// whooper run's syncs beside its rounds: one once [sync] interval_minutes passed since the last sync
/// started, whoever ran it, and since the last round started, which synced first; none while the
/// interval is 0. They run whatever the schedule's hours and a pause, since a sync only reads GitHub.
/// Within the hours and while not paused, each starts the re-reviews and follow-ups syncs queued, as a
/// sync the user runs does, so new commits need not wait for the next round; otherwise those wait for
/// a round within the hours.
struct Syncs {
    state: std::path::PathBuf,
    round_started: i64,
    looked: Option<std::time::Instant>,
}

impl Syncs {
    /// Syncs when one is due, in a whooper sync process of its own (sync_apart), and logs its line. A
    /// failure logs and leaves the next try to the next interval, since the failed sync's start counts;
    /// a stop returns at once and the caller sees it.
    fn tick(&mut self) {
        if self.looked.is_some_and(|l| l.elapsed() < SYNC_LOOK) || signals::stopping() {
            return;
        }
        self.looked = Some(std::time::Instant::now());
        let Ok(settings) = config::load().and_then(|c| config::read_sync(&c.values)) else {
            return;
        };
        if settings.interval_minutes == 0 {
            return;
        }
        let last = sync::last(&self.state)
            .and_then(|l| str_of(&l, "started_at").and_then(fsx::parse_time))
            .map_or(0, |t| t.as_second())
            .max(self.round_started);
        if jiff::Timestamp::now().as_second() < last + settings.interval_minutes * 60 {
            return;
        }
        let start = !self.state.join("paused").exists()
            && config::load()
                .and_then(|c| config::read_schedule(&c.values))
                .is_ok_and(|s| in_hours(&s));
        match sync_apart(&self.state, start) {
            Ok(Some(line)) => println!("=== {} {line}", local_clock()),
            Ok(None) => {}
            Err(e) => println!("=== {} sync failed: {e}", local_clock()),
        }
    }
}

/// Whether now is within schedule's hours and days, when whooper run starts rounds.
fn in_hours(schedule: &config::Schedule) -> bool {
    let now = fsx::now().datetime();
    config::next_round(schedule, now) <= now
}

/// The file in the state folder that holds the Unix time of whooper run's next poll while a round runs:
/// interval_minutes after the round's or its last check's poll started (Polls).
pub const NEXT_CHECK: &str = "next-check";

/// How often whooper run looks whether the round that runs is due a check.
const CHECK_LOOK: Duration = Duration::from_secs(2);

/// whooper run's polls while a round runs: once [schedule] interval_minutes passed since the round's
/// poll, or its last check's, started, within the hours and while not paused, whooper run asks the
/// round to check beside its reviews (CHECK_NOW), as whooper check does, so a Slack ask or a review
/// request waits for no long round to end. It asks only while the round runs its reviews (step
/// reviews), so a round's own poll and a check that runs count as the poll; a check the user asked for
/// counts too. The time of the next one is in NEXT_CHECK, which it reads each look, and polled, the
/// start of the last poll, sets when the next whole round is due.
struct Polls {
    state: std::path::PathBuf,
    polled: Option<i64>,
    looked: Option<std::time::Instant>,
}

impl Polls {
    /// Notes a poll that started at, and that the next is due interval_minutes after it.
    fn polled(&mut self, at: i64) {
        self.polled = Some(at);
        let interval = config::load()
            .and_then(|c| config::read_schedule(&c.values))
            .map_or(15, |s| s.interval_minutes);
        let _ = eevee_os::fs::write_atomic(
            &self.state.join(NEXT_CHECK),
            format!("{}\n", at + interval * 60).as_bytes(),
            0o600,
        );
    }

    /// Takes back an ask the round ended before it took, so the next whole round, due by then, starts as
    /// a scheduled one rather than as whooper check's.
    fn round_ended(&self) {
        let ask = self.state.join(CHECK_NOW);
        if fsx::read_text(&ask).is_some_and(|t| t.contains("schedule")) {
            let _ = fs::remove_file(ask);
        }
    }

    fn tick(&mut self) {
        if self.looked.is_some_and(|l| l.elapsed() < CHECK_LOOK) || signals::stopping() {
            return;
        }
        self.looked = Some(std::time::Instant::now());
        let state = self.state.clone();
        let state = &state;
        let Some(round) = round_runs(state)
            .then(|| fsx::read_json(&state.join("round.lock").join("round.json")))
            .flatten()
        else {
            return;
        };
        let now = jiff::Timestamp::now().as_second();
        // A check the user asked for polled too.
        if let Some(asked) = round["check"]["asked_at"].as_i64()
            && self.polled.is_none_or(|p| asked > p)
        {
            self.polled(asked);
        }
        let due = fsx::read_text(&state.join(NEXT_CHECK))
            .and_then(|t| t.trim().parse::<i64>().ok())
            .is_some_and(|at| at <= now);
        if !due
            || round["step"] != "reviews"
            || state.join(CHECK_NOW).exists()
            || state.join("paused").exists()
            || !config::load()
                .and_then(|c| config::read_schedule(&c.values))
                .is_ok_and(|s| in_hours(&s))
        {
            return;
        }
        if eevee_os::fs::write_atomic(
            &state.join(CHECK_NOW),
            format!("{now} schedule\n").as_bytes(),
            0o600,
        )
        .is_ok()
        {
            self.polled(now);
        }
    }
}

/// How often whooper run starts a backfill (src/backfill.rs): as it starts, then this long after the
/// last one started. A backfill of a clone that lacks nothing takes about 2 s.
const BACKFILL_EVERY: Duration = Duration::from_secs(30 * 60);
/// How often whooper run starts whooper store sync (src/stores.rs), which runs eevee's sync: it
/// reads each default branch on its remote and starts a dependency store's build where its
/// lockfiles changed.
const STORE_SYNC_EVERY: Duration = Duration::from_secs(15 * 60);

/// whooper run's work beside its rounds and syncs: a whooper backfill --quiet process, and a whooper
/// store sync --quiet process, each started every while, which it never waits for, so neither delays
/// a round, sync, or restart, and whose lines it logs once each ends. Only one of each runs at a
/// time.
struct Backfills {
    jobs: Vec<Beside>,
}

impl Default for Backfills {
    fn default() -> Self {
        Backfills {
            jobs: vec![
                Beside::new("backfill", &["backfill", "--quiet"], BACKFILL_EVERY),
                Beside::new("store", &["store", "sync", "--quiet"], STORE_SYNC_EVERY),
            ],
        }
    }
}

impl Backfills {
    fn tick(&mut self) {
        for job in &mut self.jobs {
            job.tick();
        }
    }

    fn stop(&mut self) {
        for job in &mut self.jobs {
            job.stop();
        }
    }
}

/// One process whooper run starts beside its rounds every while.
struct Beside {
    name: &'static str,
    args: &'static [&'static str],
    every: Duration,
    running: Option<(std::process::Child, fs::File)>,
    started: Option<std::time::Instant>,
}

impl Beside {
    fn new(name: &'static str, args: &'static [&'static str], every: Duration) -> Beside {
        Beside {
            name,
            args,
            every,
            running: None,
            started: None,
        }
    }

    /// Logs the running process's lines once it ended, and starts one when none runs and one is due.
    fn tick(&mut self) {
        if let Some((child, _)) = &self.running {
            if !eevee_os::process::exited(child.id()) {
                return;
            }
            let (mut child, out) = self.running.take().unwrap();
            proc::wait(&mut child, None);
            for line in printed(&out).lines().filter(|l| !l.is_empty()) {
                println!("=== {} {} {line}", local_clock(), self.name);
            }
        }
        if self.started.is_some_and(|s| s.elapsed() < self.every) || signals::stopping() {
            return;
        }
        self.started = Some(std::time::Instant::now());
        let started = (|| -> std::io::Result<_> {
            let out = tempfile::tempfile()?;
            let mut command = Command::new(crate::fsx::me()?);
            command
                .args(self.args)
                .stdin(Stdio::null())
                .stdout(out.try_clone()?)
                .stderr(out.try_clone()?);
            Ok((eevee_os::process::spawn_in_session(&mut command)?, out))
        })();
        match started {
            Ok(running) => self.running = Some(running),
            Err(e) => println!("=== {} {} failed to start: {e}", local_clock(), self.name),
        }
    }

    /// Stops the running process, as whooper run does before it stops or restarts in place; the next
    /// one goes on from what it did. A store's build runs in a session of its own, which stays.
    fn stop(&mut self) {
        if let Some((mut child, _)) = self.running.take() {
            proc::stop_tree(child.id() as i32);
            let _ = child.wait();
        }
    }
}

/// Runs whooper sync in a process of its own and returns the line whooper run logs for it, or None when
/// a stop ended it. A sync can read GitHub for READ_SECONDS, and whooper run keeps looking for a restart
/// request and whooper check's ask meanwhile: either stops the sync, which then saved nothing, so the
/// restarted whooper run syncs again as soon as it looks, and the round whooper check asked for syncs
/// first. With start, the sync starts the re-reviews and follow-ups syncs queued (whooper sync
/// --start-synced), and the line says how they start.
fn sync_apart(state: &Path, start: bool) -> std::io::Result<Option<String>> {
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    let mut command = Command::new(crate::fsx::me()?);
    command
        .args([
            "sync",
            if start {
                "--start-synced"
            } else {
                "--no-start"
            },
        ])
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = eevee_os::process::spawn_in_session(&mut command)?;
    let group = child.id() as i32;
    let (restart, check) = (state.join(RESTART), state.join(CHECK_NOW));
    let mut abandoned: Option<&str> = None;
    let ended = proc::wait_ticking(&mut child, None, &mut || {
        if abandoned.is_some() {
            return;
        }
        abandoned = if restart.exists() {
            Some("sync stopped for the restart; the restarted whooper run syncs again")
        } else if check.exists() {
            Some("sync stopped for the round whooper check asked for, which syncs first")
        } else {
            None
        };
        if abandoned.is_some() {
            proc::stop_tree(group);
        }
    });
    if ended == Ended::Stopped {
        return Ok(None);
    }
    if let Some(line) = abandoned {
        return Ok(Some(line.into()));
    }
    let saved = serde_json::from_str::<Value>(printed(&out).trim()).ok();
    let err = printed(&err);
    let mut said: Vec<&str> = err.lines().collect();
    // When whooper sync fails, its last line says why, which the logged line says instead.
    let why = if ended == Ended::Exited(0) {
        None
    } else {
        said.pop()
    };
    for line in said {
        eprintln!("{line}");
    }
    Ok(Some(match saved {
        Some(saved) => match saved["start"]["words"].as_str() {
            Some(words) => format!("{}; {words}", sync::log_line(&saved)),
            None => sync::log_line(&saved),
        },
        None => format!(
            "sync failed: {}",
            why.unwrap_or("whooper sync ended without saying why")
        ),
    }))
}

/// The file whooper restart writes in the state folder to ask whooper run to restart in place.
const RESTART: &str = "restart";

/// Restarts whooper run in place when whooper restart asked for it: it deletes the request and replaces
/// its program with bin/whooper run as the file is now (exec), keeping its process ID, its process group,
/// and its output, so Prompting Time, which watches that process, sees no stop. A round it runs is its
/// child in a session of its own, so the round and its reviews go on, and the new program waits for the
/// round (run). A stop that comes during the exec waits for the new program's handler. When the exec
/// fails, whooper run goes on as it was and says why. It stops the running backfill first, which the new
/// program would not know of, and which the new program starts again at once.
fn restart_if_asked(state: &Path, backfills: &mut Backfills) {
    if fs::remove_file(state.join(RESTART)).is_err() {
        return;
    }
    backfills.stop();
    let Ok(me) = crate::fsx::me() else { return };
    // A restart in place ends each Ask conversation's running turn with a note; the new process's
    // host runs the messages waiting.
    crate::ask_chat::stop_host();
    println!(
        "=== {} restarting in place with {}",
        local_clock(),
        me.display()
    );
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(me.as_os_str().as_bytes()).unwrap_or_default();
    let run = c"run";
    let argv = [path.as_ptr(), run.as_ptr(), std::ptr::null()];
    // A stop sent across the exec waits, pending, for the new program's handler.
    let blocked = eevee_os::signals::blocked();
    unsafe { libc::execv(path.as_ptr(), argv.as_ptr()) };
    let error = std::io::Error::last_os_error();
    drop(blocked);
    println!("=== {} could not restart: {error}", local_clock());
}

/// The file whooper run writes in run.lock to say it takes restart requests whatever it does, since it
/// syncs in a process of its own (sync_apart). A whooper run from before that syncs in its own process
/// and takes a request only between syncs; one from before whooper restart takes none.
const TAKES_RESTART: &str = "takes-restart";

/// How long whooper restart waits for whooper run to take its request.
const RESTART_WAIT: Duration = Duration::from_secs(5);

/// whooper restart: asks the whooper run that holds run.lock to restart in place with bin/whooper as it
/// is now (restart_if_asked), and waits up to RESTART_WAIT for it to take the request. For a whooper run
/// that does not say it takes requests whatever it does (TAKES_RESTART), it also waits while a sync
/// runs, up to sync::LONGEST, and only once no sync runs does it say that run is too old to take any.
pub fn restart(state: &Path) -> Result<()> {
    let lock_dir = state.join("run.lock");
    let Some(pid) = lock::holder(state, &lock_dir, "whooper-run") else {
        crate::fail!(
            "whooper-restart: whooper run is not running, so nothing restarts; Start in Prompting Time, or bin/whooper run, starts it with bin/whooper as it is now"
        )
    };
    let request = state.join(RESTART);
    eevee_os::fs::write_atomic(
        &request,
        format!("{}\n", jiff::Timestamp::now().as_second()).as_bytes(),
        0o600,
    )?;
    let takes_any = lock_dir.join(TAKES_RESTART).exists();
    let asked = std::time::Instant::now();
    let mut deadline = asked + RESTART_WAIT;
    let mut said = false;
    while request.exists() {
        let now = std::time::Instant::now();
        let syncing = !takes_any && sync::running(state);
        if syncing && now < asked + sync::LONGEST {
            if !said && now >= asked + RESTART_WAIT {
                eprintln!(
                    "whooper-restart: a sync runs, and whooper run, process {pid}, may take the request only once it ends; waiting up to {} seconds",
                    sync::LONGEST.as_secs()
                );
                said = true;
            }
            deadline = deadline.max(now + RESTART_WAIT);
        }
        if now > deadline {
            let _ = fs::remove_file(&request);
            let waited = asked.elapsed().as_secs();
            if takes_any {
                crate::fail!(
                    "whooper-restart: whooper run, process {pid}, did not take the request within {waited} seconds; its output says what it does, and whooper restart can try again"
                );
            }
            if syncing {
                crate::fail!(
                    "whooper-restart: whooper run, process {pid}, still syncs after {waited} seconds, and takes the request only once its sync ends; try again in a minute"
                );
            }
            crate::fail!(
                "whooper-restart: whooper run, process {pid}, did not restart within {waited} seconds while no sync ran, as a whooper run from before whooper restart existed does not look for it; stop and start Whooper in Prompting Time once no review runs"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!(
        "whooper run, process {pid}, restarted with {}; the round it runs and the round's reviews go on",
        crate::fsx::me()?.display()
    );
    Ok(())
}

/// Whether a round runs: a live process in round.lock counts as one without a ps call, since whooper
/// run and whooper check look every 200 ms or less.
pub fn round_runs(state: &Path) -> bool {
    eevee_os::run_lock::pid_in(&state.join("round.lock"))
        .map(i64::from)
        .is_some_and(|pid| unsafe { libc::kill(pid as i32, 0) } == 0)
}

/// Whether whooper run starts a round of the reviews the user queued: user_queued says they wait, and
/// no round runs, which would add them to its queue itself (add_user_work).
fn user_round_due(state: &Path) -> bool {
    user_queued(state) && !round_runs(state)
}

/// The file whooper check writes in the state folder to ask whooper run for a whole round now
/// (crate::check). whooper run deletes it as it starts any whole round, which answers the ask, and a
/// round that runs its reviews takes it to check beside them (take_check).
pub const CHECK_NOW: &str = "check-now";

/// Whether whooper run starts the round whooper check asked for: CHECK_NOW is there and no round runs.
fn check_due(state: &Path) -> bool {
    state.join(CHECK_NOW).exists() && !round_runs(state)
}

/// Whether the recheck list holds an item the user asked to start now that no review started since
/// (crate::select::start_waits).
fn user_work_waits(state: &Path) -> bool {
    fsx::entries(&state.join("rechecks"))
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| read_object(p))
        .any(|item| crate::select::start_waits(state, &item))
}

/// whooper run.
pub fn run() -> Result<()> {
    config::load_checked()?;
    let state = config::state_dir()?;
    signals::catch();
    let lock_dir = state.join("run.lock");
    let held = match run_lock::take(
        &state,
        "run.lock",
        &lock::program("whooper-run"),
        |_| Ok(()),
    ) {
        Ok(held) => held,
        Err(run_lock::Taken::Held { pid }) => crate::fail!(
            "whooper-run: process {pid} is already running Whooper; see {}/pid",
            lock_dir.display()
        ),
        Err(run_lock::Taken::Io(e)) => return Err(e.into()),
    };
    // The lock this process took before it restarted in place, since no other live process can have
    // this process ID.
    let restarted = held.resumed();
    let _ = fs::remove_file(state.join(RESTART));
    // whooper check deletes its ask when no whooper run takes it, so one left here is stale.
    let _ = fs::remove_file(state.join(CHECK_NOW));
    eevee_os::fs::write_atomic(&lock_dir.join(TAKES_RESTART), b"", 0o600)?;
    // Reviews the user queued while no whooper run ran, or with a Whooper that left them for the next
    // round, start now.
    if user_work_waits(&state) {
        let _ = eevee_os::fs::write_atomic(&state.join(RUN_NOW), b"", 0o600);
    }
    // A pause does not survive a restart: Prompting Time starts whooper run each time it opens. A
    // restart in place, as after an update, keeps it.
    if !restarted {
        let _ = fs::remove_file(state.join("paused"));
    }
    let mut syncs = Syncs {
        state: state.clone(),
        round_started: 0,
        looked: None,
    };
    let mut asks_looked: Option<std::time::Instant> = None;
    // The host of the Ask conversations (src/ask_chat.rs).
    crate::ask_chat::start_host(&state);
    // And `whooper sandbox` for agents, which have no Forge key (src/sandbox_host.rs).
    crate::sandbox_host::serve(&state);
    let mut polls = Polls {
        state: state.clone(),
        polled: None,
        looked: None,
    };
    let mut backfills = Backfills::default();
    // Asks for a round once a review's wait for its PR to settle ends (src/settle.rs).
    let mut settles = crate::settle::Wake::new();
    let outcome = (|| -> Result<()> {
        // What reviews killed with an earlier whooper run left; the reviews of a round this process
        // started before it restarted in place go on, and keep their files.
        sweep(&state)?;
        // And the sandboxes kept for follow-ups whose keepers a restart or a crash ended.
        crate::kept::sweep_later(&state, true);
        if restarted {
            println!("=== {} restarted in place", local_clock());
            // The round this process started before the exec, still its child, goes on with its reviews:
            // this waits for it as it waits for a round it starts, and the round records its reviews and
            // itself. A stop stops it.
            let round = lock::holder(&state, &state.join("round.lock"), "whooper-round")
                .map(|pid| pid as i32)
                .filter(|&pid| eevee_os::process::is_child(pid as u32));
            match round {
                Some(pid) => {
                    println!(
                        "=== {} waiting for the round in process {pid}",
                        local_clock()
                    );
                    syncs.round_started = jiff::Timestamp::now().as_second();
                    polls.polled(syncs.round_started);
                    let how = proc::wait_pid_ticking(pid, &mut || {
                        syncs.tick();
                        polls.tick();
                        restart_if_asked(&state, &mut backfills);
                        backfills.tick();
                        free_idle_asks(&mut asks_looked);
                        settles.tick(&state);
                    });
                    if how == Ended::Stopped {
                        return Err(proc::stopped());
                    }
                    polls.round_ended();
                }
                // A round that ended as the exec came is a child to reap.
                None => {
                    while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
                }
            }
        }
        let mut said_login = false;
        loop {
            // The schedule is read each time, so a change applies from the next round.
            let values = config::load()?.values;
            // No round polls until the settings give a GitHub login; whooper status says so.
            if config::github_login(&values).is_empty() {
                if !said_login {
                    println!(
                        "=== {} waiting for your GitHub login in Settings",
                        local_clock()
                    );
                    said_login = true;
                }
                proc::check()?;
                restart_if_asked(&state, &mut backfills);
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let schedule = config::read_schedule(&values)?;
            let zone = jiff::tz::TimeZone::system();
            // The next whole round polls interval_minutes after the last poll started, or at once.
            let earliest = match polls.polled {
                Some(t) => {
                    jiff::Timestamp::from_second(t)?
                        .to_zoned(zone.clone())
                        .datetime()
                        + jiff::Span::new().minutes(schedule.interval_minutes)
                }
                None => fsx::now().datetime().round(jiff::Unit::Second)?,
            };
            let when = config::next_round(&schedule, earliest);
            if when > earliest {
                eprintln!(
                    "whooper-run: outside the [schedule] hours; next round at {}",
                    when.strftime("%a %Y-%m-%d %H:%M")
                );
            }
            let next = when.to_zoned(zone)?.timestamp().as_second();
            eevee_os::fs::write_atomic(
                &state.join("next-round"),
                format!("{next}\n").as_bytes(),
                0o600,
            )?;
            // A round of the user's reviews that runs past it checks beside them then (Polls).
            eevee_os::fs::write_atomic(
                &state.join(NEXT_CHECK),
                format!("{next}\n").as_bytes(),
                0o600,
            )?;
            // Sleep counts only time the computer is awake, so short naps, each followed by a look at
            // the clock, start a round that came due during sleep within moments of waking.
            let mut user = false;
            let mut checked = false;
            while jiff::Timestamp::now().as_second() < next {
                proc::check()?;
                syncs.tick();
                restart_if_asked(&state, &mut backfills);
                backfills.tick();
                free_idle_asks(&mut asks_looked);
                settles.tick(&state);
                // whooper check asked for a whole round now, whatever the hours and a pause.
                if check_due(&state) {
                    checked = true;
                    break;
                }
                if user_round_due(&state) {
                    user = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            // The user queued reviews: a round of those alone starts now, whatever the hours, and the
            // scheduled round keeps its time, or starts once this round ends when that time passed.
            if user {
                let _ = fs::remove_file(state.join(RUN_NOW));
                println!("=== {} starting the reviews you queued", local_clock());
                let mut command = Command::new(crate::fsx::me()?);
                command.args(["round", "--user"]).stdin(Stdio::null());
                let mut round = eevee_os::process::spawn_in_session(&mut command)?;
                let mut tick = || {
                    syncs.tick();
                    polls.tick();
                    restart_if_asked(&state, &mut backfills);
                    backfills.tick();
                    free_idle_asks(&mut asks_looked);
                    settles.tick(&state);
                };
                if proc::wait_ticking(&mut round, None, &mut tick) == Ended::Stopped {
                    return Err(proc::stopped());
                }
                polls.round_ended();
                proc::check()?;
                continue;
            }
            let _ = fs::remove_file(state.join("next-round"));
            if state.join("paused").exists() && !checked {
                println!(
                    "=== {} skipped this round: Whooper is paused; whooper resume resumes it",
                    local_clock()
                );
                status::add_round(
                    &state,
                    &json!({"started_at": jiff::Timestamp::now().as_second(), "ended_at": null,
                            "result": "skipped", "selected": 0, "reason": "Whooper is paused"}),
                )?;
                polls.polled(jiff::Timestamp::now().as_second());
            } else {
                // Any whole round answers whooper check's ask, which then follows this round.
                let _ = fs::remove_file(state.join(CHECK_NOW));
                if checked {
                    println!("=== {} checking now, as whooper check asked", local_clock());
                }
                // The round syncs first, so the next sync is due an interval after it started, and
                // it polls, so the next poll is too.
                syncs.round_started = jiff::Timestamp::now().as_second();
                polls.polled(syncs.round_started);
                let mut command = Command::new(crate::fsx::me()?);
                command.arg("round").stdin(Stdio::null());
                let mut round = eevee_os::process::spawn_in_session(&mut command)?;
                let mut tick = || {
                    syncs.tick();
                    polls.tick();
                    restart_if_asked(&state, &mut backfills);
                    backfills.tick();
                    free_idle_asks(&mut asks_looked);
                    settles.tick(&state);
                };
                if proc::wait_ticking(&mut round, None, &mut tick) == Ended::Stopped {
                    return Err(proc::stopped());
                }
                polls.round_ended();
            }
            proc::check()?;
        }
    })();
    signals::ignore();
    backfills.stop();
    // Each Ask conversation's running turn ends with a note, its queue held (src/ask_chat.rs).
    crate::ask_chat::stop_host();
    drop(held);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_says_fixers_hold_slots_whenever_one_runs() {
        assert_eq!(fixers_hold(0), None);
        assert_eq!(
            fixers_hold(1).as_deref(),
            Some("an automatic fix agent runs")
        );
        assert_eq!(
            fixers_hold(3).as_deref(),
            Some("3 automatic fix agents run")
        );
    }
}
