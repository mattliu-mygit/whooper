//! whooper rewrite-places and whooper explain: rewrite a finished review's places to look in today's
//! plain words, or write its About this PR, with the agent that answers asks, without running the
//! review again.
//!
//! A review from before each place said what the code is for, what the PR changes, what could go
//! wrong, and what to check has a short title and one reason per place, which a reader new to the
//! code can't follow. The rewrite gives the agent those places and the review's record, and takes
//! back only each place's words: its ID, file, lines, and evidence stay as the review wrote them.
//! Whooper checks each rewritten place as it checks a review's (diff::check_rewritten_place) and
//! keeps the old words of one that breaks a rule.
//!
//! A review from before the overview's explainer had a point, how, and decisions shows About this PR
//! from the parts it has, which may be only a summary. whooper explain gives the agent the review's
//! record and the PR's head, where it reads the key code and the repository's docs, and takes back
//! only the explainer: the point of the PR, why, what it does, how, its design decisions, where it
//! fits, and its terms. Whooper checks it part by part (diff::check_written_explainer).
//!
//! Each job's record is in the run's folder: places-rewrite.json or explain.json, which says queued,
//! rewriting or explaining, rewritten or explained, failed, or stopped, and which whooper show reads
//! as interrupted once the process it names is gone; <prefix>.steps.txt, one line per tool the agent
//! called, while a Claude or Codex agent works; and the prompt, transcript, and error output under
//! <prefix>.*. A rewrite also keeps the places as they were before the first rewrite,
//! overview.places-before-rewrite.json.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::proc::{self, Ended};

/// What a run of this module writes into a finished review's overview: its places in plain words
/// (whooper rewrite-places), or its explainer (whooper explain).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    Places,
    Explain,
}

impl Job {
    /// The subcommand, as whooper takes it.
    fn command(self) -> &'static str {
        match self {
            Job::Places => "rewrite-places",
            Job::Explain => "explain",
        }
    }

    /// The name its messages start with and its record's process runs as, such as
    /// whooper-rewrite-places.
    fn tag(self) -> &'static str {
        match self {
            Job::Places => "whooper-rewrite-places",
            Job::Explain => "whooper-explain",
        }
    }

    /// Its record in a run's folder.
    pub fn record(self) -> &'static str {
        match self {
            Job::Places => "places-rewrite.json",
            Job::Explain => "explain.json",
        }
    }

    /// The prefix of its other files in a run's folder.
    fn prefix(self) -> &'static str {
        match self {
            Job::Places => "places-rewrite",
            Job::Explain => "explain",
        }
    }

    /// Its record's status while its agent runs, and once it saved what the agent wrote.
    fn statuses(self) -> (&'static str, &'static str) {
        match self {
            Job::Places => ("rewriting", "rewritten"),
            Job::Explain => ("explaining", "explained"),
        }
    }

    /// What its messages call one run of it.
    fn noun(self) -> &'static str {
        match self {
            Job::Places => "rewrite",
            Job::Explain => "explanation",
        }
    }

    /// What a run that saved nothing leaves, as its messages say it.
    fn unchanged(self) -> &'static str {
        match self {
            Job::Places => "the places are as they were",
            Job::Explain => "the walkthrough is as it was",
        }
    }

    fn usage(self) -> String {
        format!(
            "usage: whooper {} (<run-id> | --item <run-id>...) [--stop]",
            self.command()
        )
    }

    fn die(self, message: impl Into<String>) -> Exit {
        Exit::new(1, format!("{}: {}", self.tag(), message.into()))
    }

    /// message without the tag the job's errors start with.
    fn untagged(self, message: &str) -> String {
        message
            .strip_prefix(&format!("{}: ", self.tag()))
            .unwrap_or(message)
            .to_string()
    }
}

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

/// whooper rewrite-places <run-id>: rewrites the places to look of a finished review in plain words
/// and prints what it did; --item <run-id> several times rewrites each, at most [review] parallel at
/// once, the rest queued, and prints one result for each. <run-id> --stop stops a rewrite that runs, or
/// one still queued.
pub fn rewrite_places(args: &[String]) -> Result<()> {
    command(Job::Places, args)
}

/// whooper explain <run-id>: writes About this PR for a finished review, and prints what it did;
/// --item and --stop as for whooper rewrite-places.
pub fn explain(args: &[String]) -> Result<()> {
    command(Job::Explain, args)
}

fn command(job: Job, args: &[String]) -> Result<()> {
    let (mut run_id, mut items, mut stop, mut queued) = (None, Vec::new(), false, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--item" => items.push(rest.next().ok_or_else(|| job.die(job.usage()))?.clone()),
            "--stop" => stop = true,
            // A batch's own run of one review, which takes over the record the batch queued.
            "--queued" => queued = true,
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(job.die(job.usage())),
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
        _ => return Err(job.die(job.usage())),
    };
    if stop {
        let [id] = runs.as_slice() else {
            return Err(job.die(format!("--stop stops one review's {}", job.noun())));
        };
        let run = crate::status::run_dir(&whooper.state, id, job.tag())?;
        println!("{}", stop_job(job, &run)?);
        return Ok(());
    }
    proc::catch_signals();
    if let [id] = runs.as_slice() {
        // One --item prints a result, as Prompting Time's row actions read it.
        let line = run_one(job, &whooper, id, queued);
        return if args.iter().any(|a| a == "--item") {
            crate::print_each(&runs, vec![line])
        } else {
            println!("{}", line?);
            Ok(())
        };
    }
    let done = batch(job, &whooper, &runs)?;
    crate::print_each(&runs, done)
}

fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// The job's record in run, with its status interrupted when it says queued or still working but the
/// process it names is gone, and, while it works, `steps`, what its agent did so far, such as
/// "Reading places.patch" (Claude's and Codex's only). None when the job never ran on the review.
pub fn read_record(job: Job, run: &Path) -> Option<Value> {
    let mut record = fsx::read_json(&run.join(job.record()))?;
    let status = record["status"].as_str().unwrap_or_default().to_string();
    let (working, _) = job.statuses();
    let live = record["pid"]
        .as_i64()
        .is_some_and(|pid| crate::lock::runs(pid, job.tag()));
    let object = record.as_object_mut()?;
    if (status == "queued" || status == working) && !live {
        object.insert("status".into(), json!("interrupted"));
    } else if status == working
        && let Some(text) = fsx::read_text(&run.join(format!("{}.steps.txt", job.prefix())))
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

fn write_record(job: Job, run: &Path, record: &Value) -> Result<()> {
    Ok(fsx::write_file(
        &run.join(job.record()),
        &fsx::pretty(record),
        false,
    )?)
}

/// Runs the job on several reviews, each in a whooper <command> of its own, so --stop stops one
/// without the rest: each is queued first, and at most [review] parallel run at once. A review the job
/// already runs on, or stopped while queued, is left alone with why.
fn batch(job: Job, whooper: &Whooper, runs: &[String]) -> Result<Vec<Result<String>>> {
    let mut done: Vec<Option<Result<String>>> = runs.iter().map(|_| None).collect();
    let mut todo = Vec::new();
    for (i, id) in runs.iter().enumerate() {
        let queued = crate::status::run_dir(&whooper.state, id, job.tag()).and_then(|run| {
            let _held = fsx::folder_lock(&run)?;
            refuse_busy(job, &run)?;
            write_record(
                job,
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
                    let outcome = run_queued(job, &me, &runs[i]);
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

/// Runs whooper <command> --queued on one review a batch queued, and returns the line it printed or
/// why it failed.
fn run_queued(job: Job, me: &Path, id: &str) -> Result<String> {
    let out = tempfile::tempdir()?;
    let (stdout, stderr) = (out.path().join("out"), out.path().join("err"));
    let mut command = std::process::Command::new(me);
    command
        .args([job.command(), id, "--queued"])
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

/// Refuses a review the job runs on in a live process, or has queued.
fn refuse_busy(job: Job, run: &Path) -> Result<()> {
    let (working, _) = job.statuses();
    let Some(r) = read_record(job, run) else {
        return Ok(());
    };
    let queued = r["status"] == "queued";
    if !queued && r["status"] != working {
        return Ok(());
    }
    let name = fsx::name_of(run);
    Err(job.die(match job {
        Job::Places => format!(
            "the places of {name} are already {} by process {}",
            if queued {
                "queued to be rewritten"
            } else {
                "being rewritten"
            },
            r["pid"]
        ),
        Job::Explain => format!(
            "{name} is already {} by process {}",
            if queued {
                "queued to be explained"
            } else {
                "being explained"
            },
            r["pid"]
        ),
    }))
}

/// What check_ready found: the agent that runs the job, the review's run.json, its overview as the
/// review wrote it, and its diff.
struct Ready {
    agent: String,
    ran: Value,
    overview: Value,
    patch: String,
}

/// Runs the job on the review run_id and returns what it did, saving the outcome in its record. With
/// queued, it takes over the record its batch, its parent process, queued.
fn run_one(job: Job, whooper: &Whooper, run_id: &str, queued: bool) -> Result<String> {
    let run = crate::status::run_dir(&whooper.state, run_id, job.tag())?;
    let started = now();
    let (working, done) = job.statuses();
    // The checks and the claim go under the run folder's lock, so of two runs only one starts, and a
    // stop of a queued run either comes first or finds it working.
    let ready = {
        let _held = fsx::folder_lock(&run)?;
        let record = fsx::read_json(&run.join(job.record()));
        let parent = i64::from(unsafe { libc::getppid() });
        let mine = queued
            && record
                .as_ref()
                .is_some_and(|r| r["status"] == "queued" && r["pid"].as_i64() == Some(parent));
        if queued && !mine {
            return Err(job.die(match record {
                Some(r) if r["status"] == "stopped" => "stopped before it started".to_string(),
                _ => "its queued record is gone".to_string(),
            }));
        }
        if !mine {
            refuse_busy(job, &run)?;
        }
        let ready = match check_ready(job, whooper, &run, run_id) {
            Ok(ready) => ready,
            Err(e) => {
                // A batch's queued record says why it never started.
                if mine {
                    write_record(
                        job,
                        &run,
                        &json!({"status": "failed", "started_at": started, "ended_at": now(),
                                "error": job.untagged(&e.message)}),
                    )?;
                }
                return Err(e);
            }
        };
        write_record(
            job,
            &run,
            &json!({"status": working, "agent": ready.agent, "pid": std::process::id(),
                    "started_at": started}),
        )?;
        ready
    };
    let marker = run.join(format!("{}.stop", job.prefix()));
    let _ = fs::remove_file(&marker);
    let outcome = match job {
        Job::Places => rewrite(whooper, &run, &ready),
        Job::Explain => write_explainer(whooper, &run, &ready),
    };
    let stopped_by_user =
        matches!(&outcome, Err(e) if e.code == proc::stopped().code) && marker.is_file();
    let _ = fs::remove_file(run.join(format!("{}.steps.txt", job.prefix())));
    let mut record = json!({"agent": ready.agent, "started_at": started, "ended_at": now()});
    match &outcome {
        Ok((line, saved)) => {
            record["status"] = json!(done);
            if let (Some(fields), Some(saved)) = (record.as_object_mut(), saved.as_object()) {
                fields.extend(saved.clone());
            }
            record["line"] = json!(line);
        }
        Err(_) if stopped_by_user => record["status"] = json!("stopped"),
        // Another signal leaves the record working, which whooper show reads as interrupted once this
        // process is gone.
        Err(e) if e.code == proc::stopped().code => return Err(proc::stopped()),
        Err(e) => {
            record["status"] = json!("failed");
            record["error"] = json!(job.untagged(&e.message));
        }
    }
    write_record(job, &run, &record)?;
    let _ = fs::remove_file(&marker);
    if stopped_by_user {
        return Err(job.die(match job {
            Job::Places => "stopped; its places are as they were",
            Job::Explain => "stopped; its walkthrough is as it was",
        }));
    }
    outcome.map(|(line, _)| line)
}

/// What the job needs to run on a review; refuses a review that still runs, one with no overview
/// Whooper keeps, and for a rewrite, one with no places.
fn check_ready(job: Job, whooper: &Whooper, run: &Path, run_id: &str) -> Result<Ready> {
    let Some(ran) = fsx::read_object(&run.join("run.json")) else {
        return Err(job.die(format!(
            "{run_id} has no run.json, so it has no {}",
            match job {
                Job::Places => "places",
                Job::Explain => "walkthrough to explain",
            }
        )));
    };
    if let Some(pid) = crate::status::running_runs(&whooper.state).get(run_id) {
        return Err(job.die(format!(
            "the review is still running, in process {pid}; {} once it ends",
            match job {
                Job::Places => "rewrite its places",
                Job::Explain => "explain it",
            }
        )));
    }
    let reviewed_by = fsx::str_of(&ran, "agent").unwrap_or("null").to_string();
    let agent = whooper.agent_on_review("rewrite_places", &reviewed_by);
    if crate::agent::Agent::from_name(&agent).is_none() {
        return Err(job.die(format!(
            "{} ran on {agent}, which Whooper cannot run",
            run.display()
        )));
    }
    let Some(overview) = fsx::read_json(&run.join("overview.json")) else {
        return Err(job.die(format!("{run_id} has no overview.json Whooper can read")));
    };
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    if let Err(reason) = crate::diff::check_overview(
        overview.clone(),
        &patch,
        crate::follow_up::ids(run).as_ref(),
    ) {
        return Err(job.die(format!(
            "Whooper drops the overview of {run_id}, so it shows no {}: {reason}",
            match job {
                Job::Places => "places",
                Job::Explain => "walkthrough",
            }
        )));
    }
    if job == Job::Places && overview["places"].as_array().is_none_or(Vec::is_empty) {
        return Err(job.die(format!("the overview of {run_id} has no places")));
    }
    Ok(Ready {
        agent,
        ran: Value::Object(ran),
        overview,
        patch,
    })
}

/// Runs the job's agent on prompt_text with an ask's read-only tools, and returns its answer.
fn ask_agent(
    job: Job,
    whooper: &Whooper,
    agent: &str,
    run: &Path,
    prompt_text: &str,
) -> Result<String> {
    read_agent(
        whooper,
        agent,
        run,
        &run.join(job.prefix()),
        false,
        job.tag(),
        prompt_text,
    )
}

/// Runs agent on prompt_text with an ask's read-only tools, on its ask model with ask_model, and
/// returns its answer. Its files go beside prefix: <prefix>.prompt.md, the transcript, the error
/// output, and while a Claude or Codex agent works, <prefix>.steps.txt, one line per tool it called.
/// tag starts its errors, such as whooper-explain.
pub(crate) fn read_agent(
    whooper: &Whooper,
    agent: &str,
    run: &Path,
    prefix: &Path,
    ask_model: bool,
    tag: &str,
    prompt_text: &str,
) -> Result<String> {
    let die = |message: String| Exit::new(1, format!("{tag}: {message}"));
    let with = |suffix: &str| PathBuf::from(format!("{}{suffix}", prefix.display()));
    let prompt = with(".prompt.md");
    fsx::write_file(&prompt, prompt_text, false)?;
    let work = tempfile::tempdir()?;
    let answer = work.path().join("answer.md");
    // Claude's and Codex's transcripts name each tool the agent calls as it calls it; Devin's has
    // them only at the end.
    let streaming = crate::agent::streams(agent, false).then(|| {
        crate::ask::Streaming::start(
            agent,
            with(".transcript.jsonl"),
            work.path().join("partial.md"),
            with(".steps.txt"),
            vec![run.to_path_buf()],
            Vec::new(),
            None,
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
            prefix,
            run,
            ask_model,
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
    Ok(text)
}

/// The JSON object in the agent's answer, around which it may have put a Markdown fence or a line of
/// text.
fn answer_object(job: Job, text: &str) -> Result<Value> {
    json_in(text).map_err(|e| job.die(e))
}

/// The JSON object in an agent's answer, around which it may have put a Markdown fence or a line of
/// text, or why there is none.
pub(crate) fn json_in(text: &str) -> std::result::Result<Value, String> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Err("the agent's answer holds no JSON object".into());
    };
    serde_json::from_str(&text[start..=end.max(start)])
        .map_err(|e| format!("the agent's answer is not JSON: {e}"))
}

/// Saves part, the agent's places or explainer, as key of the run's overview.json, read again under
/// the run folder's lock so a rewrite and an explanation that end together each keep what the other
/// saved; refuses when Whooper would drop the overview it makes.
fn save_part(job: Job, run: &Path, key: &str, part: Value, patch: &str) -> Result<()> {
    let _held = fsx::folder_lock(run)?;
    let mut new = fsx::read_json(&run.join("overview.json"))
        .ok_or_else(|| job.die("overview.json went away while the agent worked"))?;
    new[key] = part;
    // A last check of the whole overview, which the checks of each part should make certain.
    if let Err(reason) =
        crate::diff::check_overview(new.clone(), patch, crate::follow_up::ids(run).as_ref())
    {
        return Err(job.die(format!(
            "the new overview would be dropped, so {}: {reason}",
            job.unchanged()
        )));
    }
    fsx::write_file(&run.join("overview.json"), &fsx::pretty(&new), false)?;
    Ok(())
}

/// One place Whooper kept the old words of, or one the agent named that the review has not: its ID,
/// the place's title, and why.
fn problem(id: &Value, title: &Value, reason: impl Into<String>) -> Value {
    json!({"id": id, "title": title, "reason": reason.into()})
}

/// Runs the agent on the review's places and saves what it wrote that keeps the rules: the line to
/// print, and for the record how many places it rewrote and each it did not, with why.
fn rewrite(whooper: &Whooper, run: &Path, ready: &Ready) -> Result<(String, Value)> {
    let job = Job::Places;
    let old: Vec<Value> = ready.overview["places"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let prompt = crate::prompt::rewrite_places(whooper, run, &old)?;
    let text = ask_agent(job, whooper, &ready.agent, run, &prompt)?;
    let written = match answer_object(job, &text)?["places"].as_array() {
        Some(places) => places.clone(),
        None => return Err(job.die("the agent's answer has no list of places")),
    };
    let (places, rewritten, problems) = merge(&old, &written, &ready.patch);
    if rewritten == 0 {
        let why: Vec<String> = problems
            .iter()
            .map(|p| p["reason"].as_str().unwrap_or_default().to_string())
            .collect();
        return Err(job.die(format!(
            "no rewritten place keeps the rules, so the places are as they were: {}",
            why.join("; ")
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
    save_part(job, run, "places", Value::Array(places), &ready.patch)?;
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
    Ok((line, json!({"rewritten": rewritten, "problems": problems})))
}

/// Runs the agent on the review's record and saves the explainer it wrote, each part that breaks a
/// rule left out: the line to print, and for the record each part Whooper left out, with why.
fn write_explainer(whooper: &Whooper, run: &Path, ready: &Ready) -> Result<(String, Value)> {
    let job = Job::Explain;
    let prompt = crate::prompt::explain(whooper, run, &ready.ran)?;
    let text = ask_agent(job, whooper, &ready.agent, run, &prompt)?;
    let answer = answer_object(job, &text)?;
    let Some(written) = answer.get("explainer").cloned() else {
        return Err(job.die("the agent's answer has no explainer"));
    };
    let (kept, problems) = crate::diff::check_written_explainer(written).map_err(|e| job.die(e))?;
    let words: Vec<String> = problems
        .iter()
        .map(|p| {
            let text = |key: &str| p[key].as_str().unwrap_or_default();
            match p["title"].as_str() {
                Some(title) => format!("{} “{title}”: {}", text("item"), text("reason")),
                None => format!("{}: {}", text("item"), text("reason")),
            }
        })
        .collect();
    let Some(kept) = kept else {
        return Err(job.die(format!(
            "the explainer breaks a rule, so {}: {}",
            job.unchanged(),
            words.join("; ")
        )));
    };
    let count = |key: &str| kept[key].as_array().map_or(0, Vec::len);
    let (decisions, terms) = (count("decisions"), count("glossary"));
    save_part(job, run, "explainer", kept, &ready.patch)?;
    let mut line = format!(
        "Wrote About this PR, with {} and {}.",
        fsx::plural(decisions, "design decision", "design decisions"),
        fsx::plural(terms, "term", "terms")
    );
    if !words.is_empty() {
        line.push_str(&format!(" Left out {}.", words.join("; ")));
    }
    Ok((line, json!({"problems": problems})))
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

/// whooper <command> <run-id> --stop: stops the job on the review, keeping its overview as it was.
/// A queued one is marked stopped, so its batch skips it. A running one gets TERM, after a marker
/// that says the user stopped it, and is killed with its agent's process tree when it has not saved
/// its record ask::STOP_WAIT later.
fn stop_job(job: Job, run: &Path) -> Result<String> {
    let path = run.join(job.record());
    let marker = run.join(format!("{}.stop", job.prefix()));
    let (working, _) = job.statuses();
    let pid = {
        let _held = fsx::folder_lock(run)?;
        let record = read_record(job, run).ok_or_else(|| {
            job.die(format!(
                "{} has no {} to stop",
                fsx::name_of(run),
                job.noun()
            ))
        })?;
        match record["status"].as_str() {
            Some("queued") => {
                let mut record = fsx::read_json(&path).unwrap_or(record);
                record["status"] = json!("stopped");
                record["ended_at"] = json!(now());
                write_record(job, run, &record)?;
                return Ok(format!("stopped the queued {}", job.noun()));
            }
            Some(status) if status == working => {}
            status => {
                return Err(job.die(format!(
                    "the {} is not running; it is {}",
                    job.noun(),
                    status.unwrap_or("unknown")
                )));
            }
        }
        let pid = record["pid"].as_i64().unwrap_or_default();
        fsx::write_file(&marker, &pid.to_string(), false)?;
        pid
    };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let working_now = || fsx::read_json(&path).is_some_and(|r| r["status"] == working);
    let deadline = std::time::Instant::now() + crate::ask::STOP_WAIT;
    while working_now() && crate::lock::runs(pid, job.tag()) && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    if working_now() {
        if crate::lock::runs(pid, job.tag()) {
            let groups = crate::ask::child_groups(pid);
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            for group in groups {
                proc::stop_tree(group);
            }
        }
        if let Some(mut record) = fsx::read_json(&path).filter(|r| r["status"] == working) {
            record["status"] = json!("stopped");
            record["ended_at"] = json!(now());
            if let Some(fields) = record.as_object_mut() {
                fields.remove("pid");
            }
            write_record(job, run, &record)?;
        }
        let _ = fs::remove_file(run.join(format!("{}.steps.txt", job.prefix())));
    }
    let _ = fs::remove_file(&marker);
    Ok(format!("stopped the {}; {}", job.noun(), job.unchanged()))
}
