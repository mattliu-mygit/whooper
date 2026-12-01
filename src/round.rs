//! whooper round and whooper run.
//!
//! A round syncs (src/sync.rs), fetches, polls, and selects, then reviews the selected items, up to
//! [review] parallel at once, or fewer (parallel_for), starting them in the order select chose them, and runs [schedule] notify
//! as <notify> <title> <message> when a review finishes or fails, unless whooper skip stopped it. When a
//! review stops at a cause that stops every review, such as a setup script that cannot reach Docker,
//! the round starts none of its remaining reviews: each waits, with that cause, and goes on the recheck
//! list, while the reviews already running go on to their end. Only one round runs at a time: it holds
//! <state>/round.lock, whose round.json holds when the round started and the PRs it reviews now. When
//! the round ends it writes last-round.json and adds the round to rounds.jsonl with a reason. It exits
//! 0 when the poll steps succeeded and 1 when one failed.
//!
//! whooper run runs rounds on the config's [schedule] until stopped: the first at once, each later one
//! interval_minutes after the last ended, moved to the next start outside the configured hours and days.
//! Before each wait it writes the next round's Unix time to <state>/next-round. While <state>/paused
//! exists it skips each round it comes to and adds it to the history as skipped; a pause does not
//! survive a restart. Every [sync] interval_minutes it also syncs, during waits and rounds alike,
//! whatever the hours and a pause. Only one copy runs at a time, holding <state>/run.lock. A stop ends the round it
//! runs, with the round's reviews, and waits for it to end. whooper restart asks it to restart in place
//! with bin/whooper as it is now, as after an update: it replaces its program (exec) and keeps its
//! process ID, so Prompting Time sees no stop, and the round it runs goes on with its reviews while the
//! new program waits for it, as it waits for a round it starts, a stop included.
//!
//! Each round, before its sync, and whooper run, as it starts, remove what reviews that no longer run
//! left: their checkouts, tmp/ folders, refs, and the clones' stale worktree entries (src/clean.rs).
//! After the reviews, a round trims the reviews' Go build cache once it holds more than [review]
//! go_cache_gb.
//!
//! Fetch, poll, each review, and each round run as processes of their own, in sessions of their own, so
//! a stop of a round or a review stops all it started.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::proc::{self, Ended};
use crate::{clean, lock, status, sync, work};

/// Runs whooper <args> in a session of its own with no input, and returns its exit code; a stop of
/// this command stops it.
fn child(args: &[&str], stdout: Stdio) -> Result<Ended> {
    let mut command = Command::new(crate::fsx::me()?);
    command.args(args).stdin(Stdio::null()).stdout(stdout);
    let mut child = proc::spawn(&mut command)?;
    Ok(proc::wait(&mut child, None))
}

/// What a review's thread sends once the review ended: its place in the round's selection, how it
/// ended, and what it printed on its output, the run directory's path, and on its error output.
struct Finished {
    index: usize,
    ended: Ended,
    out: String,
    err: String,
}

/// Starts whooper review <file> in a session of its own, as child does, and a thread that waits for it
/// and sends done what it printed once it ends. Each thread watches the stop flag itself, so a stop
/// stops every review the round runs at the same moment, within the bounds of one review's stop.
/// The review's output goes to files with no name, which a round killed meanwhile cannot leave behind.
fn start_review(file: &Path, index: usize, done: mpsc::Sender<Finished>) -> Result<()> {
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    let mut command = Command::new(crate::fsx::me()?);
    command
        .arg("review")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = proc::spawn(&mut command)?;
    std::thread::spawn(move || {
        let ended = proc::wait(&mut child, None);
        let read = |mut file: fs::File| {
            let mut bytes = vec![];
            let _ = file.rewind().and_then(|()| file.read_to_end(&mut bytes));
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let _ = done.send(Finished {
            index,
            ended,
            out: read(out),
            err: read(err),
        });
    });
    Ok(())
}

/// How many reviews a round runs at once while the user's own request or a busy Mac holds it lower.
const LIGHT_PARALLEL: usize = 2;

/// How many reviews may run while item waits to start, with why when that is fewer than [review]
/// parallel: at most LIGHT_PARALLEL when the user asked for item's review (crate::select::asked_by_user),
/// so it shares the Mac with fewer reviews and ends sooner, or when the 1-minute load average is above
/// [review] busy_load_per_cpu times the CPU cores, since then reviews running at once slow each other
/// down, and the connections step's language servers run out of time.
fn parallel_for(whooper: &Whooper, state: &Path, item: &Object) -> (usize, Option<String>) {
    let parallel = whooper.limits.parallel;
    if parallel <= LIGHT_PARALLEL {
        return (parallel, None);
    }
    let status = read_object(&work::record_path(state, item));
    let status = status.as_ref().and_then(|r| str_of(r, "status"));
    if crate::select::asked_by_user(item, status) {
        return (LIGHT_PARALLEL, Some("you asked for this review".into()));
    }
    let mut load = [0.0f64; 1];
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let busy = whooper.limits.busy_load_per_cpu * cpus as f64;
    if unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1 && load[0] > busy {
        return (
            LIGHT_PARALLEL,
            Some(format!(
                "the 1-minute load average is {:.1}, above {busy:.1} for {cpus} CPU cores",
                load[0]
            )),
        );
    }
    (parallel, None)
}

fn local_clock() -> String {
    fsx::now().strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn notify(whooper: &Whooper, title: &str, message: &str) {
    if let Some(script) = whooper.notify() {
        let ok = Command::new(&script)
            .args([title, message])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            println!("notify failed: {title}");
        }
    }
}

fn save(path: &Path, value: &Value) -> Result<()> {
    fsx::write_file(path, &(fsx::pretty(value) + "\n"), false)?;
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
        Err(_) if proc::stopping() => Err(proc::stopped()),
        Err(e) => {
            println!("=== {} the cleanup failed: {}", local_clock(), e.message);
            Ok(())
        }
    }
}

/// Trims the reviews' Go build cache once it holds more than [review] go_cache_gb (clean::trim_go_cache)
/// and says so.
fn trim_go_cache(whooper: &Whooper) {
    let cache = whooper.go_cache();
    let trim = clean::trim_go_cache(&whooper.state, &cache, clean::go_cache_cap(whooper), true);
    if trim.before <= clean::go_cache_cap(whooper) {
        return;
    }
    match trim.held_back {
        Some(why) => println!(
            "=== {} the Go build cache {} holds {}, above [review] go_cache_gb, but {why}, so the next round trims it",
            local_clock(),
            cache.display(),
            clean::size(trim.before)
        ),
        None => println!(
            "=== {} trimmed the Go build cache {} from {} to {}",
            local_clock(),
            cache.display(),
            clean::size(trim.before),
            clean::size(trim.after)
        ),
    }
}

/// whooper round.
pub fn round() -> Result<()> {
    let whooper = Whooper::load()?;
    let state = whooper.state.clone();
    let items = state.join("items");
    fs::create_dir_all(&items)?;
    proc::catch_signals();
    let lock_dir = state.join("round.lock");
    let record_path = lock_dir.join("round.json");
    let started = jiff::Timestamp::now().as_second();
    match lock::take(&state, &lock_dir, "whooper-round", |l| {
        save(
            &l.join("round.json"),
            &json!({"started_at": started, "selected": null, "reviewing": [], "reviews": []}),
        )
        .map_err(|e| std::io::Error::other(e.message))
    })? {
        lock::Taken::Mine => {}
        lock::Taken::HeldBy(pid) => crate::fail!(
            "whooper-round: a round is already running, in process {pid}; see {}/pid",
            lock_dir.display()
        ),
    }
    let mut record: Object = read_object(&record_path).unwrap_or_default();
    let mut result = "interrupted";
    let mut reason: Option<String> = None;
    let outcome = (|| -> Result<()> {
        sweep(&state)?;
        // Each round starts with a sync, so select sees merged PRs' reviews skipped. A sync that fails
        // only logs: the round goes on without it.
        match config::read_sync(&whooper.values).and_then(|s| sync::sync(&state, &s)) {
            Ok(saved) => println!("=== {} {}", local_clock(), sync::log_line(&saved)),
            Err(e) if e.code == 130 || proc::stopping() => return Err(proc::stopped()),
            Err(e) => println!("=== {} sync failed: {}", local_clock(), e.message),
        }
        println!("=== {} poll", local_clock());
        let steps: [(&str, &str); 3] = [
            ("The GitHub fetch", "fetch"),
            ("The Slack poll", "poll"),
            ("Selecting the work", "select"),
        ];
        let mut selected_items = vec![];
        for (step, command) in steps {
            let ok = if command == "select" {
                match crate::select::select(&state, config::table(&whooper.values, "repos")) {
                    Ok(work) => {
                        selected_items = work;
                        let text: String = selected_items
                            .iter()
                            .map(|i| serde_json::to_string(i).unwrap() + "\n")
                            .collect();
                        fsx::write_file(&items.join("selected.jsonl"), &text, false)?;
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
        println!("selected: {} item(s)", selected_items.len());
        record.insert("selected".into(), json!(selected_items.len()));
        save(&record_path, &Value::Object(record.clone()))?;
        let push = |record: &mut Object, pr: &str, outcome: &str| {
            if let Some(Value::Array(reviews)) = record.get_mut("reviews") {
                reviews.push(json!({"pr": pr, "outcome": outcome}));
            }
        };
        let mut blocked: Option<Value> = None;
        let mut waited = 0;
        // The reviews running now, by their place in the selection, each with its PR.
        let mut running: BTreeMap<usize, String> = BTreeMap::new();
        let (done, finished) = mpsc::channel::<Finished>();
        let mut next = 0;
        // The item whose start the round said it holds back, so it says so once.
        let mut held: Option<usize> = None;
        loop {
            // Reviews start in the order select chose them, while fewer than parallel_for run. Once one
            // stopped at a cause that stops every review, the rest wait; those running go on.
            while next < selected_items.len() && !proc::stopping() {
                if blocked.is_none() {
                    let (limit, why) = parallel_for(&whooper, &state, &selected_items[next]);
                    if running.len() >= limit {
                        if let Some(why) = why.filter(|_| held != Some(next)) {
                            let item = &selected_items[next];
                            println!(
                                "--- {}#{} waits until fewer than {limit} reviews run: {why}",
                                str_of(item, "repo").unwrap_or(""),
                                item["pr"]
                            );
                            held = Some(next);
                        }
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
                fsx::write_file(&file, &(serde_json::to_string(item)? + "\n"), false)?;
                if let Some(cause) = &blocked {
                    println!(
                        "--- {pr} {kind} waits for the next round: {}",
                        cause["summary"].as_str().unwrap_or("")
                    );
                    let cause = json!({"id": cause["id"], "summary": cause["summary"], "scope": cause["scope"]});
                    work::wait_review(&state, item, &cause, &whooper.agent("review"))?;
                    push(&mut record, &pr, "waiting");
                    save(&record_path, &Value::Object(record.clone()))?;
                    waited += 1;
                    continue;
                }
                println!("--- review {pr} {kind}");
                start_review(&file, index, done.clone())?;
                running.insert(index, pr);
                record.insert(
                    "reviewing".into(),
                    json!(running.values().collect::<Vec<_>>()),
                );
                save(&record_path, &Value::Object(record.clone()))?;
            }
            if running.is_empty() {
                break;
            }
            // Each review's thread sends once its review ended, or once a stop ended it.
            let Ok(ended) = finished.recv() else { break };
            let pr = running.remove(&ended.index).unwrap_or_default();
            // The review's error output, which went to a file so that reviews running at once do not
            // mix their lines, comes out whole, each line marked with its PR.
            for line in ended.err.lines() {
                eprintln!("[{pr}] {line}");
            }
            let run = ended.out.lines().next().unwrap_or("").to_string();
            let run = Path::new(&run);
            // A stop leaves the review listed as reviewing, which the round's end reports as
            // interrupted, as it does a stop during the notification below.
            if proc::stopping() {
                continue;
            }
            let outcome = match ended.ended {
                Ended::Exited(0) => {
                    let findings =
                        fsx::read_json(&run.join("findings.json")).unwrap_or(Value::Null);
                    let reason: String = findings["approval"]["reason"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect();
                    notify(
                        &whooper,
                        &format!("Whooper reviewed {pr}"),
                        &format!(
                            "{}, {} finding(s). {reason}",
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
                    if !run.as_os_str().is_empty()
                        && run.join(status::SKIPPED_BY_USER).exists() =>
                {
                    println!("review of {pr} stopped: skipped by the user");
                    "failed"
                }
                Ended::Exited(_) => {
                    println!("review of {pr} failed");
                    notify(
                        &whooper,
                        &format!("Whooper: {pr} review failed"),
                        "See whooper-round's output.",
                    );
                    if !run.as_os_str().is_empty()
                        && let Some(failure) = fsx::read_json(&run.join("failure.json"))
                        && failure["scope"] == "all"
                        && blocked.is_none()
                    {
                        blocked = Some(failure);
                    }
                    "failed"
                }
                _ => continue,
            };
            if proc::stopping() {
                continue;
            }
            push(&mut record, &pr, outcome);
            record.insert(
                "reviewing".into(),
                json!(running.values().collect::<Vec<_>>()),
            );
            save(&record_path, &Value::Object(record.clone()))?;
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
    if !proc::stopping() {
        trim_go_cache(&whooper);
    }
    // However the round ends, round.json becomes last-round.json, with each review still running listed
    // as interrupted, and the history gets the round.
    proc::ignore_signals();
    if lock::pid_in(&lock_dir) == Some(std::process::id() as i64) {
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
                          "ended_at": ended, "result": result, "selected": selected, "reviews": reviews});
        save(&state.join("last-round.json"), &last)?;
        status::add_round(
            &state,
            &json!({"started_at": last["started_at"], "ended_at": ended, "result": result,
                    "selected": if selected.is_null() { json!(0) } else { selected }, "reason": reason}),
        )?;
        let _ = fs::remove_dir_all(&lock_dir);
    }
    match outcome {
        Err(e) if e.code == 130 || proc::stopping() => Err(proc::stopped()),
        other => other,
    }
}

/// How often whooper run looks whether a sync is due.
const SYNC_LOOK: Duration = Duration::from_secs(2);

/// whooper run's syncs beside its rounds: one once [sync] interval_minutes passed since the last sync
/// started, whoever ran it, and since the last round started, which synced first; none while the
/// interval is 0. They run whatever the schedule's hours and a pause, since a sync only reads GitHub.
struct Syncs {
    state: std::path::PathBuf,
    round_started: i64,
    looked: Option<std::time::Instant>,
}

impl Syncs {
    /// Syncs when one is due, and logs its line. A failure logs and leaves the next try to the next
    /// interval, since the failed sync's start counts; a stop returns at once and the caller sees it.
    fn tick(&mut self) {
        if self.looked.is_some_and(|l| l.elapsed() < SYNC_LOOK) || proc::stopping() {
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
        match sync::sync(&self.state, &settings) {
            Ok(saved) => println!("=== {} {}", local_clock(), sync::log_line(&saved)),
            Err(_) if proc::stopping() => {}
            Err(e) => println!("=== {} sync failed: {}", local_clock(), e.message),
        }
    }
}

/// The file whooper restart writes in the state folder to ask whooper run to restart in place.
const RESTART: &str = "restart";

/// Restarts whooper run in place when whooper restart asked for it: it deletes the request and replaces
/// its program with bin/whooper run as the file is now (exec), keeping its process ID, its process group,
/// and its output, so Prompting Time, which watches that process, sees no stop. A round it runs is its
/// child in a session of its own, so the round and its reviews go on, and the new program waits for the
/// round (run). A stop that comes during the exec waits for the new program's handler. When the exec
/// fails, whooper run goes on as it was and says why.
fn restart_if_asked(state: &Path) {
    if fs::remove_file(state.join(RESTART)).is_err() {
        return;
    }
    let Ok(me) = crate::fsx::me() else { return };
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
    proc::block_signals();
    unsafe { libc::execv(path.as_ptr(), argv.as_ptr()) };
    let error = std::io::Error::last_os_error();
    proc::catch_signals();
    println!("=== {} could not restart: {error}", local_clock());
}

/// whooper restart: asks the whooper run that holds run.lock to restart in place with bin/whooper as it
/// is now (restart_if_asked), and waits up to 5 seconds for it to take the request.
pub fn restart(state: &Path) -> Result<()> {
    let lock_dir = state.join("run.lock");
    let Some(pid) = lock::holder(&lock_dir, "whooper-run") else {
        crate::fail!(
            "whooper-restart: whooper run is not running, so nothing restarts; Start in Prompting Time, or bin/whooper run, starts it with bin/whooper as it is now"
        )
    };
    let request = state.join(RESTART);
    fsx::write_file(
        &request,
        &format!("{}\n", jiff::Timestamp::now().as_second()),
        false,
    )?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while request.exists() {
        if std::time::Instant::now() > deadline {
            let _ = fs::remove_file(&request);
            crate::fail!(
                "whooper-restart: whooper run, process {pid}, did not restart within 5 seconds, as a whooper run from before whooper restart existed does not look for it; stop and start Whooper in Prompting Time once no review runs"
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

/// whooper run.
pub fn run() -> Result<()> {
    let whooper = Whooper::load()?;
    let state = whooper.state.clone();
    proc::catch_signals();
    let lock_dir = state.join("run.lock");
    let restarted = match lock::take(&state, &lock_dir, "whooper-run", |_| Ok(()))? {
        lock::Taken::Mine => false,
        // The lock this process took before it restarted in place, since no other live process can
        // have this process ID.
        lock::Taken::HeldBy(pid) if pid == std::process::id() as i64 => true,
        lock::Taken::HeldBy(pid) => crate::fail!(
            "whooper-run: process {pid} is already running Whooper; see {}/pid",
            lock_dir.display()
        ),
    };
    let _ = fs::remove_file(state.join(RESTART));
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
    let outcome = (|| -> Result<()> {
        // What reviews killed with an earlier whooper run left; the reviews of a round this process
        // started before it restarted in place go on, and keep their files.
        sweep(&state)?;
        let mut ended: Option<i64> = None;
        if restarted {
            println!("=== {} restarted in place", local_clock());
            // The round this process started before the exec, still its child, goes on with its reviews:
            // this waits for it as it waits for a round it starts, and the round records its reviews and
            // itself. A stop stops it.
            let round = lock::holder(&state.join("round.lock"), "whooper-round")
                .map(|pid| pid as i32)
                .filter(|&pid| proc::is_child(pid));
            match round {
                Some(pid) => {
                    println!(
                        "=== {} waiting for the round in process {pid}",
                        local_clock()
                    );
                    syncs.round_started = jiff::Timestamp::now().as_second();
                    let how = proc::wait_pid_ticking(pid, &mut || {
                        syncs.tick();
                        restart_if_asked(&state);
                    });
                    if how == Ended::Stopped {
                        return Err(proc::stopped());
                    }
                    ended = Some(jiff::Timestamp::now().as_second());
                }
                // A round that ended as the exec came is a child to reap.
                None => {
                    while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
                }
            }
        }
        loop {
            // The schedule is read each time, so a change applies from the next round.
            let schedule = config::read_schedule(&config::load()?.values)?;
            let zone = jiff::tz::TimeZone::system();
            let earliest = match ended {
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
            fsx::write_file(&state.join("next-round"), &format!("{next}\n"), false)?;
            // Sleep counts only time the computer is awake, so short naps, each followed by a look at
            // the clock, start a round that came due during sleep within moments of waking.
            while jiff::Timestamp::now().as_second() < next {
                proc::check()?;
                syncs.tick();
                restart_if_asked(&state);
                std::thread::sleep(Duration::from_millis(200));
            }
            let _ = fs::remove_file(state.join("next-round"));
            if state.join("paused").exists() {
                println!(
                    "=== {} skipped this round: Whooper is paused; whooper resume resumes it",
                    local_clock()
                );
                status::add_round(
                    &state,
                    &json!({"started_at": jiff::Timestamp::now().as_second(), "ended_at": null,
                            "result": "skipped", "selected": 0, "reason": "Whooper is paused"}),
                )?;
            } else {
                // The round syncs first, so the next sync is due an interval after it started.
                syncs.round_started = jiff::Timestamp::now().as_second();
                let mut command = Command::new(crate::fsx::me()?);
                command.arg("round").stdin(Stdio::null());
                let mut round = proc::spawn(&mut command)?;
                let mut tick = || {
                    syncs.tick();
                    restart_if_asked(&state);
                };
                if proc::wait_ticking(&mut round, None, false, &mut tick) == Ended::Stopped {
                    return Err(proc::stopped());
                }
            }
            proc::check()?;
            ended = Some(jiff::Timestamp::now().as_second());
        }
    })();
    proc::ignore_signals();
    lock::release(&lock_dir);
    outcome
}
