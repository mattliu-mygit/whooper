//! whooper rewrite-places: rewrites a finished review's places to look in today's plain words, with
//! the agent that answers asks, without running the review again.
//!
//! A review from before each place said what the code is for, what the PR changes, what could go
//! wrong, and what to check has a short title and one reason per place, which a reader new to the
//! code can't follow. The rewrite gives the agent those places and the review's record, and takes
//! back only each place's words: its ID, file, lines, and evidence stay as the review wrote them.
//! Whooper checks each rewritten place as it checks a review's (diff::check_rewritten_place) and
//! keeps the old words of one that breaks a rule.
//!
//! The run's folder keeps the rewrite's record, places-rewrite.json, which says queued, rewriting,
//! rewritten, failed, or stopped, and which whooper show reads as interrupted once the process it
//! names is gone; places-rewrite.steps.txt, one line per tool the agent called, while a Claude agent
//! works; the prompt, transcript, and error output under places-rewrite.*; and the places as they
//! were before the first rewrite, overview.places-before-rewrite.json.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::proc::{self, Ended};

/// The rewrite's record in a run's folder.
pub const RECORD: &str = "places-rewrite.json";
/// The prefix of the rewrite's other files in a run's folder.
const PREFIX: &str = "places-rewrite";
/// The places as the review wrote them, saved before the first rewrite replaces them.
pub const BEFORE: &str = "overview.places-before-rewrite.json";
/// The words of a place the agent writes; the rest of a place stays as the review wrote it.
const WORDS: [&str; 6] = [
    "title",
    "context",
    "does",
    "risk",
    "check",
    "suggested_comment",
];

const USAGE: &str = "usage: whooper rewrite-places (<run-id> | --item <run-id>...) [--stop]";

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-rewrite-places: {}", message.into()))
}

/// whooper rewrite-places <run-id>: rewrites the places to look of a finished review in plain words
/// and prints what it did; --item <run-id> several times rewrites each, at most [review] parallel at
/// once, the rest queued, and prints one result for each. <run-id> --stop stops a rewrite that runs, or
/// one still queued.
pub fn rewrite_places(args: &[String]) -> Result<()> {
    let (mut run_id, mut items, mut stop, mut queued) = (None, Vec::new(), false, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--item" => items.push(rest.next().ok_or_else(|| die(USAGE))?.clone()),
            "--stop" => stop = true,
            // A batch's own run of one review, which takes over the record the batch queued.
            "--queued" => queued = true,
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(die(USAGE)),
        }
    }
    let whooper = Whooper::load()?;
    let runs: Vec<String> = match (run_id, items.is_empty()) {
        (Some(id), true) => vec![id],
        (None, false) => {
            let mut seen = std::collections::HashSet::new();
            items.retain(|id| seen.insert(id.clone()));
            items
        }
        _ => return Err(die(USAGE)),
    };
    if stop {
        let [id] = runs.as_slice() else {
            return Err(die("--stop stops one review's rewrite"));
        };
        let run = crate::status::run_dir(&whooper.state, id, "whooper-rewrite-places")?;
        println!("{}", stop_rewrite(&run)?);
        return Ok(());
    }
    proc::catch_signals();
    if let [id] = runs.as_slice() {
        // One --item prints a result, as Prompting Time's row actions read it.
        let line = rewrite_one(&whooper, id, queued);
        return if args.iter().any(|a| a == "--item") {
            crate::print_each(&runs, vec![line])
        } else {
            println!("{}", line?);
            Ok(())
        };
    }
    let done = batch(&whooper, &runs)?;
    crate::print_each(&runs, done)
}

fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// The rewrite's record in run, with its status interrupted when it says queued or rewriting but the
/// process it names is gone, and, while it rewrites, `steps`, what its agent did so far, such as
/// "Reading places.patch" (Claude's only). None when the review's places were never rewritten.
pub fn read_rewrite(run: &Path) -> Option<Value> {
    let mut record = fsx::read_json(&run.join(RECORD))?;
    let status = record["status"].as_str().unwrap_or_default().to_string();
    let live = record["pid"]
        .as_i64()
        .is_some_and(|pid| crate::lock::runs(pid, "whooper-rewrite-places"));
    let object = record.as_object_mut()?;
    if matches!(status.as_str(), "queued" | "rewriting") && !live {
        object.insert("status".into(), json!("interrupted"));
    } else if status == "rewriting"
        && let Some(text) = fsx::read_text(&run.join(format!("{PREFIX}.steps.txt")))
        && !text.is_empty()
    {
        object.insert("steps".into(), json!(text.lines().collect::<Vec<_>>()));
    }
    Some(record)
}

/// Whether a review's places are from before does, risk, and check: one at least has none of them.
pub fn old_places(overview: &Value) -> bool {
    overview["places"]
        .as_array()
        .is_some_and(|places| places.iter().any(|p| p.get("does").is_none()))
}

fn write_record(run: &Path, record: &Value) -> Result<()> {
    Ok(fsx::write_file(
        &run.join(RECORD),
        &fsx::pretty(record),
        false,
    )?)
}

/// Rewrites several reviews' places, each in a whooper rewrite-places of its own, so --stop stops
/// one without the rest: each is queued first, and at most [review] parallel run at once. A review
/// whose places are already being rewritten, or stopped while queued, is left alone with why.
fn batch(whooper: &Whooper, runs: &[String]) -> Result<Vec<Result<String>>> {
    let mut done: Vec<Option<Result<String>>> = runs.iter().map(|_| None).collect();
    let mut todo = Vec::new();
    for (i, id) in runs.iter().enumerate() {
        let queued =
            crate::status::run_dir(&whooper.state, id, "whooper-rewrite-places").and_then(|run| {
                let _held = fsx::folder_lock(&run)?;
                refuse_busy(&run)?;
                write_record(
                    &run,
                    &json!({"status": "queued", "pid": std::process::id(), "queued_at": now()}),
                )
            });
        match queued {
            Ok(()) => todo.push(i),
            Err(e) => done[i] = Some(Err(e)),
        }
    }
    let next = std::sync::Mutex::new(todo.into_iter());
    let results = std::sync::Mutex::new(Vec::new());
    let me = fsx::me()?;
    std::thread::scope(|scope| {
        for _ in 0..whooper.limits.parallel.max(1) {
            scope.spawn(|| {
                loop {
                    if proc::stopping() {
                        return;
                    }
                    let Some(i) = next.lock().unwrap().next() else {
                        return;
                    };
                    let outcome = run_queued(&me, &runs[i]);
                    results.lock().unwrap().push((i, outcome));
                }
            });
        }
    });
    for (i, outcome) in results.into_inner().unwrap() {
        done[i] = Some(outcome);
    }
    Ok(done
        .into_iter()
        .map(|d| d.unwrap_or_else(|| Err(proc::stopped())))
        .collect())
}

/// Runs whooper rewrite-places --queued on one review a batch queued, and returns the line it printed
/// or why it failed.
fn run_queued(me: &Path, id: &str) -> Result<String> {
    let out = tempfile::tempdir()?;
    let (stdout, stderr) = (out.path().join("out"), out.path().join("err"));
    let mut command = std::process::Command::new(me);
    command
        .args(["rewrite-places", id, "--queued"])
        .stdin(std::process::Stdio::null())
        .stdout(fs::File::create(&stdout)?)
        .stderr(fs::File::create(&stderr)?);
    let mut child = proc::spawn(&mut command)?;
    let ended = proc::wait(&mut child, None);
    let text = |path: &Path| fsx::read_text(path).unwrap_or_default().trim().to_string();
    match ended {
        Ended::Exited(0) => Ok(text(&stdout)),
        Ended::Exited(code) => Err(Exit::new(code, text(&stderr))),
        _ => Err(proc::stopped()),
    }
}

/// Refuses a review whose places a live whooper rewrite-places rewrites, or has queued.
fn refuse_busy(run: &Path) -> Result<()> {
    match read_rewrite(run) {
        Some(r) if matches!(r["status"].as_str(), Some("queued" | "rewriting")) => {
            Err(die(format!(
                "the places of {} are already {} by process {}",
                fsx::name_of(run),
                if r["status"] == "queued" {
                    "queued to be rewritten"
                } else {
                    "being rewritten"
                },
                r["pid"]
            )))
        }
        _ => Ok(()),
    }
}

/// Rewrites the places of the review run_id and returns what it did, saving the outcome in its
/// record. With queued, it takes over the record its batch, its parent process, queued.
fn rewrite_one(whooper: &Whooper, run_id: &str, queued: bool) -> Result<String> {
    let run = crate::status::run_dir(&whooper.state, run_id, "whooper-rewrite-places")?;
    let started = now();
    // The checks and the claim go under the run folder's lock, so of two rewrites only one starts,
    // and a stop of a queued rewrite either comes first or finds it rewriting.
    let (agent, overview, patch) = {
        let _held = fsx::folder_lock(&run)?;
        let record = fsx::read_json(&run.join(RECORD));
        let parent = i64::from(unsafe { libc::getppid() });
        let mine = queued
            && record
                .as_ref()
                .is_some_and(|r| r["status"] == "queued" && r["pid"].as_i64() == Some(parent));
        if queued && !mine {
            return Err(die(match record {
                Some(r) if r["status"] == "stopped" => "stopped before it started".to_string(),
                _ => "its queued record is gone".to_string(),
            }));
        }
        if !mine {
            refuse_busy(&run)?;
        }
        let checked = check_ready(whooper, &run, run_id);
        let (agent, overview, patch) = match checked {
            Ok(ready) => ready,
            Err(e) => {
                // A batch's queued record says why it never started.
                if mine {
                    write_record(
                        &run,
                        &json!({"status": "failed", "started_at": started, "ended_at": now(),
                                "error": e.message.strip_prefix("whooper-rewrite-places: ").unwrap_or(&e.message)}),
                    )?;
                }
                return Err(e);
            }
        };
        write_record(
            &run,
            &json!({"status": "rewriting", "agent": agent, "pid": std::process::id(),
                    "started_at": started}),
        )?;
        (agent, overview, patch)
    };
    let marker = run.join(format!("{PREFIX}.stop"));
    let _ = fs::remove_file(&marker);
    let outcome = rewrite(whooper, &agent, &run, &overview, &patch);
    let stopped_by_user =
        matches!(&outcome, Err(e) if e.code == proc::stopped().code) && marker.is_file();
    let _ = fs::remove_file(run.join(format!("{PREFIX}.steps.txt")));
    let mut record = json!({"agent": agent, "started_at": started, "ended_at": now()});
    match &outcome {
        Ok((line, rewritten, problems)) => {
            record["status"] = json!("rewritten");
            record["rewritten"] = json!(rewritten);
            record["problems"] = json!(problems);
            record["line"] = json!(line);
        }
        Err(_) if stopped_by_user => record["status"] = json!("stopped"),
        // Another signal leaves the record rewriting, which whooper show reads as interrupted once
        // this process is gone.
        Err(e) if e.code == proc::stopped().code => return Err(proc::stopped()),
        Err(e) => {
            record["status"] = json!("failed");
            record["error"] = json!(
                e.message
                    .strip_prefix("whooper-rewrite-places: ")
                    .unwrap_or(&e.message)
            );
        }
    }
    write_record(&run, &record)?;
    let _ = fs::remove_file(&marker);
    if stopped_by_user {
        return Err(die("stopped; its places are as they were"));
    }
    outcome.map(|(line, ..)| line)
}

/// The agent that rewrites a review's places, its overview as the review wrote it, and its diff;
/// refuses a review that still runs, one with no overview Whooper keeps, and one with no places.
fn check_ready(whooper: &Whooper, run: &Path, run_id: &str) -> Result<(String, Value, String)> {
    let Some(ran) = fsx::read_object(&run.join("run.json")) else {
        return Err(die(format!(
            "{run_id} has no run.json, so it has no places"
        )));
    };
    if let Some(pid) = crate::status::running_runs(&whooper.state).get(run_id) {
        return Err(die(format!(
            "the review is still running, in process {pid}; rewrite its places once it ends"
        )));
    }
    let reviewed_by = fsx::str_of(&ran, "agent").unwrap_or("null").to_string();
    let agent = whooper.agent_on_review("rewrite_places", &reviewed_by);
    if crate::agent::Agent::from_name(&agent).is_none() {
        return Err(die(format!(
            "{} ran on {agent}, which Whooper cannot run",
            run.display()
        )));
    }
    let Some(overview) = fsx::read_json(&run.join("overview.json")) else {
        return Err(die(format!(
            "{run_id} has no overview.json Whooper can read"
        )));
    };
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    if let Err(reason) = crate::diff::check_overview(
        overview.clone(),
        &patch,
        crate::follow_up::ids(run).as_ref(),
    ) {
        return Err(die(format!(
            "Whooper drops the overview of {run_id}, so it shows no places: {reason}"
        )));
    }
    if overview["places"].as_array().is_none_or(Vec::is_empty) {
        return Err(die(format!("the overview of {run_id} has no places")));
    }
    Ok((agent, overview, patch))
}

/// One place Whooper kept the old words of, or one the agent named that the review has not: its ID,
/// the place's title, and why.
fn problem(id: &Value, title: &Value, reason: impl Into<String>) -> Value {
    json!({"id": id, "title": title, "reason": reason.into()})
}

/// Runs the agent on the review's places and saves what it wrote that keeps the rules: the line to
/// print, how many places it rewrote, and each it did not, with why.
fn rewrite(
    whooper: &Whooper,
    agent: &str,
    run: &Path,
    overview: &Value,
    patch: &str,
) -> Result<(String, usize, Vec<Value>)> {
    let old: Vec<Value> = overview["places"].as_array().cloned().unwrap_or_default();
    let prefix = run.join(PREFIX);
    let prompt = run.join(format!("{PREFIX}.prompt.md"));
    fsx::write_file(
        &prompt,
        &crate::prompt::rewrite_places(whooper, run, &old)?,
        false,
    )?;
    let work = tempfile::tempdir()?;
    let answer = work.path().join("answer.md");
    // Claude's and Codex's transcripts name each tool the agent calls as it calls it; Devin's has
    // them only at the end.
    let streaming = crate::agent::streams(agent, false).then(|| {
        crate::ask::Streaming::start(
            agent,
            PathBuf::from(format!("{}.transcript.jsonl", prefix.display())),
            work.path().join("partial.md"),
            run.join(format!("{PREFIX}.steps.txt")),
            vec![run.to_path_buf()],
            Vec::new(),
        )
    });
    let env = vec![
        ("GIT_SSH_COMMAND".to_string(), "false".to_string()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("WHOOPER_RUN".into(), run.display().to_string()),
    ];
    let minutes = whooper.limits.ask;
    let ended = crate::agent::run(
        whooper,
        agent,
        &crate::agent::Job::Read {
            prompt: &prompt,
            answer: &answer,
            prefix: &prefix,
            run,
        },
        Duration::from_secs_f64(minutes * 60.0),
        None,
        &env,
    );
    if let Some(streaming) = streaming {
        streaming.stop();
    }
    let code = match ended? {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => {
            return Err(die(format!(
                "the agent passed its {}-minute limit, [ask] timeout_minutes; see {}.*",
                fsx::number(minutes),
                prefix.display()
            )));
        }
        Ended::Exited(code) => code,
    };
    let text = fsx::read_text(&answer).unwrap_or_default();
    if code != 0 || text.trim().is_empty() {
        return Err(die(format!(
            "the agent exited {code} without an answer; see {}.*",
            prefix.display()
        )));
    }
    let written = parse_answer(&text)?;
    let (places, rewritten, problems) = merge(&old, &written, patch);
    if rewritten == 0 {
        let why: Vec<String> = problems
            .iter()
            .map(|p| p["reason"].as_str().unwrap_or_default().to_string())
            .collect();
        return Err(die(format!(
            "no rewritten place keeps the rules, so the places are as they were: {}",
            why.join("; ")
        )));
    }
    let mut new = overview.clone();
    new["places"] = Value::Array(places);
    // A last check of the whole overview, which the checks of each place should make certain.
    if let Err(reason) =
        crate::diff::check_overview(new.clone(), patch, crate::follow_up::ids(run).as_ref())
    {
        return Err(die(format!(
            "the rewritten overview would be dropped, so the places are as they were: {reason}"
        )));
    }
    // The first rewrite keeps the places as the review wrote them; a later one keeps that copy.
    let before = run.join(BEFORE);
    if !before.exists() {
        fsx::write_file(
            &before,
            &fsx::pretty(&json!({"places": old, "saved_at": now()})),
            true,
        )?;
    }
    fsx::write_file(&run.join("overview.json"), &fsx::pretty(&new), false)?;
    let line = if problems.is_empty() {
        format!(
            "Rewrote {} in plain words.",
            fsx::plural(rewritten, "place", "places")
        )
    } else {
        let kept: Vec<String> = problems
            .iter()
            .map(|p| match p["title"].as_str() {
                Some(title) => format!("“{title}”: {}", p["reason"].as_str().unwrap_or_default()),
                None => format!(
                    "{}: {}",
                    p["id"].as_str().unwrap_or_default(),
                    p["reason"].as_str().unwrap_or_default()
                ),
            })
            .collect();
        format!(
            "Rewrote {rewritten} of {} places in plain words. {}",
            old.len(),
            kept.join(" ")
        )
    };
    Ok((line, rewritten, problems))
}

/// The places in the agent's answer: the JSON object it holds, around which it may have put a
/// Markdown fence or a line of text.
fn parse_answer(text: &str) -> Result<Vec<Value>> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Err(die("the agent's answer holds no JSON object"));
    };
    let answer: Value = serde_json::from_str(&text[start..=end.max(start)])
        .map_err(|e| die(format!("the agent's answer is not JSON: {e}")))?;
    match answer["places"].as_array() {
        Some(places) => Ok(places.clone()),
        None => Err(die("the agent's answer has no list of places")),
    }
}

/// The review's places with the words the agent wrote for each that keeps the rules, in the review's
/// order; how many it rewrote; and each place whose old words stay, or that the agent named and the
/// review has not, with why. Only the words come from the agent: the ID, file, lines, and evidence
/// stay, and an old reason goes, with an older run's context, which the new context replaces.
fn merge(old: &[Value], written: &[Value], patch: &str) -> (Vec<Value>, usize, Vec<Value>) {
    let mut places = old.to_vec();
    // The places the answer named, and those whose new words Whooper keeps.
    let (mut taken, mut done) = (vec![false; old.len()], vec![false; old.len()]);
    let mut problems = Vec::new();
    for new in written {
        let id = &new["id"];
        let Some(i) = (0..old.len()).find(|&i| !taken[i] && old[i]["id"] == *id) else {
            let reason = if old.iter().any(|p| p["id"] == *id) {
                "the answer names this place twice; Whooper used the first"
            } else {
                "the answer names a place the review has not"
            };
            problems.push(problem(id, &new["title"], reason));
            continue;
        };
        taken[i] = true;
        let mut place = old[i].clone();
        let Some(fields) = place.as_object_mut() else {
            continue;
        };
        for key in ["reason", "context", "suggested_comment"] {
            fields.remove(key);
        }
        for key in WORDS {
            if let Some(value) = new.get(key).filter(|v| !v.is_null()) {
                fields.insert(key.into(), value.clone());
            }
        }
        let at = format!("places[{i}]");
        match crate::diff::check_rewritten_place(&place, &at, patch) {
            Ok((place, dropped)) => {
                if let Some(reason) = dropped {
                    problems.push(problem(
                        id,
                        &place["title"],
                        format!("its suggested comment was left out: {reason}"),
                    ));
                }
                places[i] = place;
                done[i] = true;
            }
            Err(reason) => {
                problems.push(problem(
                    id,
                    &old[i]["title"],
                    format!("kept the old words: {reason}"),
                ));
            }
        }
    }
    for (i, place) in old.iter().enumerate() {
        if !taken[i] {
            problems.push(problem(
                &place["id"],
                &place["title"],
                "kept the old words: the answer left this place out",
            ));
        }
    }
    let rewritten = done.iter().filter(|d| **d).count();
    (places, rewritten, problems)
}

/// whooper rewrite-places <run-id> --stop: stops the review's rewrite, keeping its places as they
/// were. A queued one is marked stopped, so its batch skips it. A running one gets TERM, after a
/// marker that says the user stopped it, and is killed with its agent's process tree when it has not
/// saved its record ask::STOP_WAIT later.
fn stop_rewrite(run: &Path) -> Result<String> {
    let path = run.join(RECORD);
    let marker = run.join(format!("{PREFIX}.stop"));
    let pid = {
        let _held = fsx::folder_lock(run)?;
        let record = read_rewrite(run)
            .ok_or_else(|| die(format!("{} has no rewrite to stop", fsx::name_of(run))))?;
        match record["status"].as_str() {
            Some("queued") => {
                let mut record = fsx::read_json(&path).unwrap_or(record);
                record["status"] = json!("stopped");
                record["ended_at"] = json!(now());
                write_record(run, &record)?;
                return Ok("stopped the queued rewrite".into());
            }
            Some("rewriting") => {}
            status => {
                return Err(die(format!(
                    "the rewrite is not running; it is {}",
                    status.unwrap_or("unknown")
                )));
            }
        }
        let pid = record["pid"].as_i64().unwrap_or_default();
        fsx::write_file(&marker, &pid.to_string(), false)?;
        pid
    };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let rewriting = || fsx::read_json(&path).is_some_and(|r| r["status"] == "rewriting");
    let deadline = std::time::Instant::now() + crate::ask::STOP_WAIT;
    while rewriting()
        && crate::lock::runs(pid, "whooper-rewrite-places")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    if rewriting() {
        if crate::lock::runs(pid, "whooper-rewrite-places") {
            let groups = crate::ask::child_groups(pid);
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            for group in groups {
                proc::stop_tree(group);
            }
        }
        if let Some(mut record) = fsx::read_json(&path).filter(|r| r["status"] == "rewriting") {
            record["status"] = json!("stopped");
            record["ended_at"] = json!(now());
            if let Some(fields) = record.as_object_mut() {
                fields.remove("pid");
            }
            write_record(run, &record)?;
        }
        let _ = fs::remove_file(run.join(format!("{PREFIX}.steps.txt")));
    }
    let _ = fs::remove_file(&marker);
    Ok("stopped the rewrite; the places are as they were".into())
}
