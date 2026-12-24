//! A review's steps and what each did, as the page lists them while the review runs, like a CI job's
//! log: <run>/activity.jsonl, one JSON object a line, which only Whooper writes and which stays after
//! the review. A step's event is `{"at": <Unix seconds>, "step": "<phase>", "event": "start" | "end"
//! | "fail" | "skip", "summary": "<short result>"}`, by the watchdog's names of the steps
//! (src/watch.rs), with a summary only where the result is already known; a detail line is `{"at":
//! ..., "step": "<phase>", "line": "<text>"}`, such as one per tool call of the review's agent
//! (Follow), in the words an ask's steps use (src/ask.rs). Past MAX_LINES detail lines, one more
//! says so and the rest are left out; the step events are always written. A step may run more than
//! once at a time, as the examples step of each session does, so it runs while any start has no end.
//!
//! whooper show folds the file into the steps (steps), each with its newest SHOWN_LINES lines, and
//! gives the last SETUP_TAIL lines of setup.log beside them (setup_tail), which the setup step's
//! detail is, so the file holds no copy of it.

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::fsx;

pub const FILE: &str = "activity.jsonl";

/// The most detail lines a review writes: an agent that runs for an hour calls a few hundred tools.
const MAX_LINES: usize = 5000;

/// The line written in place of those past MAX_LINES.
const MORE: &str = "…more lines not shown";

/// The most lines of a step whooper show gives, its newest.
const SHOWN_LINES: usize = 300;

/// The most lines of setup.log whooper show gives, its last.
const SETUP_TAIL: usize = 40;

/// How often Follow looks for new lines in the agent's transcript.
const LOOK: Duration = Duration::from_millis(500);

/// The writer of a review's activity.jsonl, which the review's threads share.
pub struct Activity {
    file: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The detail lines written so far.
    lines: usize,
    /// The steps started and not yet ended, a step once for each start.
    open: Vec<String>,
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Activity {
    pub fn new(run: &Path) -> Activity {
        Activity {
            file: run.join(FILE),
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Appends entry as one line. A write that fails loses the line, never the review.
    fn write(&self, entry: Value) {
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
        {
            let _ = file.write_all(format!("{entry}\n").as_bytes());
        }
    }

    fn event(&self, step: &str, event: &str, summary: Option<String>) {
        let mut entry = json!({"at": now(), "step": step, "event": event});
        if let Some(summary) = summary {
            entry["summary"] = json!(summary);
        }
        self.write(entry);
    }

    pub fn start(&self, step: &str) {
        let mut s = self.lock();
        s.open.push(step.to_string());
        self.event(step, "start", None);
    }

    /// Ends one start of step, as done or as failed, with summary; nothing when step isn't running.
    fn close(&self, step: &str, event: &str, summary: Option<String>) {
        let mut s = self.lock();
        let Some(at) = s.open.iter().position(|open| open == step) else {
            return;
        };
        s.open.remove(at);
        self.event(step, event, summary);
    }

    pub fn end(&self, step: &str, summary: Option<String>) {
        self.close(step, "end", summary);
    }

    pub fn fail(&self, step: &str, summary: Option<String>) {
        self.close(step, "fail", summary);
    }

    /// Fails every step still running, as a review that failed or stopped leaves them.
    pub fn fail_open(&self, summary: &str) {
        let open = std::mem::take(&mut self.lock().open);
        for step in open {
            self.event(&step, "fail", Some(summary.to_string()));
        }
    }

    pub fn skip(&self, step: &str, summary: &str) {
        let _s = self.lock();
        self.event(step, "skip", Some(summary.to_string()));
    }

    /// Adds a detail line to step, until MAX_LINES; text is shown as text, never as HTML.
    pub fn line(&self, step: &str, text: &str) {
        let mut s = self.lock();
        s.lines += 1;
        match s.lines {
            n if n <= MAX_LINES => {
                self.write(json!({"at": now(), "step": step, "line": text}));
            }
            n if n == MAX_LINES + 1 => {
                self.write(json!({"at": now(), "step": step, "line": MORE}));
            }
            _ => {}
        }
    }
}

/// What a step found, where Whooper already knows it from the file the step saved in folder: "12 of
/// 40 changed lines untested", "3 survived, 9 caught", "4 examples", or "5 findings".
pub fn summary(step: &str, folder: &Path) -> Option<String> {
    let read = |name: &str| fsx::read_json(&folder.join(name));
    match step {
        "test-gaps" => {
            let gaps = read("test_gaps.json")?;
            if gaps["measured"] != json!(true) {
                return Some("not measured".into());
            }
            let s = &gaps["summary"];
            Some(format!(
                "{} of {} changed lines untested",
                s["not_run"].as_u64()?,
                s["changed_lines"].as_u64()?
            ))
        }
        "mutation" => {
            let s = read("test_gaps.json")?["summary"].clone();
            Some(format!(
                "{} survived, {} caught",
                s["survived"].as_u64()?,
                s["caught"].as_u64()?
            ))
        }
        "examples" => {
            let n = read("examples.json")?["rows"].as_array()?.len();
            Some(fsx::plural(n, "example", "examples"))
        }
        "agent" => {
            let n = read("findings.json")?["findings"].as_array()?.len();
            Some(fsx::plural(n, "finding", "findings"))
        }
        _ => None,
    }
}

/// One step as whooper show gives it.
struct Step {
    step: String,
    started_at: Option<i64>,
    ended_at: Option<i64>,
    open: usize,
    failed: bool,
    skipped: bool,
    summary: Option<String>,
    lines: VecDeque<Value>,
}

/// Where a review stands, which says what a step with a start and no end is.
#[derive(Clone, Copy, PartialEq)]
pub enum Run {
    /// Its whooper-review runs, its teardown and cleanup included: the step runs.
    Lives,
    /// It failed or stopped, or its process went before it ended: the step failed there.
    Failed,
    /// It ended with findings or with nothing to review: the step's end was lost as the process
    /// exited, as a cleanup's may be, so it is done, by the last thing the review wrote.
    Ended,
}

/// The steps the run's activity.jsonl lists, in the order they first appear, each with its status:
/// running while a start has no end and the review runs, else failed when one failed or the review
/// failed before it ended, skipped, or done.
pub fn steps(run: &Path, review: Run) -> Value {
    fold(&fsx::read_text(&run.join(FILE)).unwrap_or_default(), review)
}

fn fold(text: &str, review: Run) -> Value {
    let mut steps: Vec<Step> = Vec::new();
    // The time of the last entry, which a step whose end was lost ended by.
    let mut last = None;
    for entry in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let Some(name) = entry["step"].as_str() else {
            continue;
        };
        let at = entry["at"].as_i64();
        last = at.or(last);
        let i = match steps.iter().position(|s| s.step == name) {
            Some(i) => i,
            None => {
                steps.push(Step {
                    step: name.to_string(),
                    started_at: None,
                    ended_at: None,
                    open: 0,
                    failed: false,
                    skipped: false,
                    summary: None,
                    lines: VecDeque::new(),
                });
                steps.len() - 1
            }
        };
        let step = &mut steps[i];
        if let Some(line) = entry["line"].as_str() {
            if step.lines.len() == SHOWN_LINES {
                step.lines.pop_front();
            }
            step.lines.push_back(json!({"at": at, "line": line}));
            continue;
        }
        let summary = entry["summary"].as_str().map(String::from);
        match entry["event"].as_str() {
            Some("start") => {
                step.started_at = step.started_at.or(at);
                step.open += 1;
            }
            Some(event @ ("end" | "fail")) => {
                step.open = step.open.saturating_sub(1);
                step.ended_at = at;
                step.failed |= event == "fail";
                step.summary = summary.or(step.summary.take());
            }
            Some("skip") => {
                step.skipped = true;
                step.summary = summary;
            }
            _ => {}
        }
    }
    let shown: Vec<Value> = steps
        .into_iter()
        .map(|s| {
            let status = match () {
                _ if s.open > 0 && review == Run::Lives => "running",
                _ if s.failed || (s.open > 0 && review == Run::Failed) => "failed",
                _ if s.skipped && s.started_at.is_none() => "skipped",
                _ => "done",
            };
            json!({
                "step": s.step,
                "label": crate::watch::label(&s.step),
                "status": status,
                "started_at": s.started_at,
                "ended_at": match status {
                    "running" => None,
                    _ if s.open > 0 => last,
                    _ => s.ended_at,
                },
                "summary": s.summary,
                "lines": s.lines,
            })
        })
        .collect();
    Value::Array(shown)
}

/// The last SETUP_TAIL lines of the run's setup.log, or None without one.
pub fn setup_tail(run: &Path) -> Option<String> {
    let text = fsx::read_text(&run.join("setup.log"))?;
    let lines: Vec<&str> = text.trim_end().lines().collect();
    Some(lines[lines.len().saturating_sub(SETUP_TAIL)..].join("\n"))
}

/// The thread that adds a line to the agent step for each tool call the review's agent makes, in the
/// words of an ask's steps (ask::AnswerSoFar), read from its transcript as it grows: Claude's
/// stream-json, Codex's events or app-server notifications, and Devin's ACP messages, as its review
/// runs as a session on this Mac at every level; on a provider every agent runs as one in the
/// review's sandbox (agent::live_on_provider). An agent on a provider in an environment of its own
/// runs once and sends its transcript back only once it ends, so it adds none.
/// An agent started again writes a new transcript, which the thread reads from its start. Stops,
/// with one more look, when dropped.
pub struct Follow {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Follow {
    /// Follows transcript of agent, naming files under roots by their paths there, and starting each
    /// line with prefix, such as "Session 2: ".
    pub fn start(
        activity: Arc<Activity>,
        agent: &str,
        transcript: PathBuf,
        roots: Vec<PathBuf>,
        prefix: String,
    ) -> Follow {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let agent = agent.to_string();
        let thread = std::thread::spawn(move || {
            let mut answer = crate::streaming::AnswerSoFar::default();
            let (mut read, mut sent) = (0u64, 0);
            loop {
                let last = stopping.load(Ordering::Acquire);
                if let Ok(mut file) = fs::File::open(&transcript) {
                    if file.metadata().map_or(0, |m| m.len()) < read {
                        (answer, read, sent) = (Default::default(), 0, 0);
                    }
                    let mut bytes = Vec::new();
                    if file.seek(SeekFrom::Start(read)).is_ok()
                        && file.read_to_end(&mut bytes).is_ok()
                    {
                        read += bytes.len() as u64;
                        answer.take(&agent, &bytes, &roots);
                    }
                    for step in &answer.steps[sent..] {
                        activity.line("agent", &format!("{prefix}{step}"));
                    }
                    sent = answer.steps.len();
                }
                if last {
                    return;
                }
                std::thread::sleep(LOOK);
            }
        });
        Follow {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(run: &Path) -> Vec<Value> {
        fsx::read_text(&run.join(FILE))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn the_steps_fold_in_order_with_their_status_summary_and_lines() {
        let run = tempfile::tempdir().unwrap();
        let activity = Activity::new(run.path());
        activity.start("fetch");
        activity.end("fetch", None);
        activity.skip("setup", "no setup script");
        activity.start("test-gaps");
        activity.end("test-gaps", Some("12 of 40 changed lines untested".into()));
        activity.start("agent");
        activity.line("agent", "Reading diff.patch");
        activity.line("agent", "<b>not HTML</b>");
        // An end of a step that isn't running writes nothing.
        activity.end("mutation", None);
        assert!(!lines_of(run.path()).iter().any(|l| l["step"] == "mutation"));

        let steps = steps(run.path(), Run::Lives);
        let shown: Vec<(&str, &str)> = steps
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["step"].as_str().unwrap(), s["status"].as_str().unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("fetch", "done"),
                ("setup", "skipped"),
                ("test-gaps", "done"),
                ("agent", "running")
            ]
        );
        assert_eq!(steps[0]["label"], "Fetching");
        assert!(steps[0]["ended_at"].is_i64());
        assert_eq!(steps[1]["summary"], "no setup script");
        assert_eq!(steps[2]["summary"], "12 of 40 changed lines untested");
        assert!(steps[3]["ended_at"].is_null());
        let lines: Vec<&str> = steps[3]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["line"].as_str().unwrap())
            .collect();
        assert_eq!(lines, ["Reading diff.patch", "<b>not HTML</b>"]);

        // A review that ended with the step still running failed there; fail_open says so.
        assert_eq!(super::steps(run.path(), Run::Failed)[3]["status"], "failed");
        activity.fail_open("you stopped the review");
        let steps = super::steps(run.path(), Run::Lives);
        assert_eq!(steps[3]["status"], "failed");
        assert_eq!(steps[3]["summary"], "you stopped the review");
    }

    #[test]
    fn a_step_two_sessions_run_at_once_runs_until_both_end() {
        let fold_of = |text: &[Value]| {
            let text: String = text.iter().map(|v| format!("{v}\n")).collect();
            fold(&text, Run::Lives)[0].clone()
        };
        let start = |at| json!({"at": at, "step": "examples", "event": "start"});
        let end =
            |at| json!({"at": at, "step": "examples", "event": "end", "summary": "2 examples"});
        let one = fold_of(&[start(1), start(2), end(5)]);
        assert_eq!(one["status"], "running");
        assert_eq!(one["started_at"], 1);
        let both = fold_of(&[start(1), start(2), end(5), end(9)]);
        assert_eq!(both["status"], "done");
        assert_eq!(both["ended_at"], 9);
        assert_eq!(both["summary"], "2 examples");
        // A broken line is skipped.
        let text = format!("{}\nnot json\n", start(1));
        assert_eq!(fold(&text, Run::Lives)[0]["status"], "running");
    }

    #[test]
    fn a_step_whose_end_a_review_that_ended_well_never_wrote_is_done_not_failed() {
        // The review wrote its findings, started its cleanup, and exited before the cleanup's end.
        let text: String = [
            json!({"at": 1, "step": "agent", "event": "start"}),
            json!({"at": 5, "step": "agent", "event": "end", "summary": "2 findings"}),
            json!({"at": 6, "step": "cleanup", "event": "start"}),
            json!({"at": 7, "step": "cleanup", "line": "removed tmp/"}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect();
        let ended = fold(&text, Run::Ended);
        assert_eq!(ended[0]["status"], "done");
        assert_eq!(ended[1]["status"], "done");
        // It ended by the last thing the review wrote, so its time doesn't count on.
        assert_eq!(ended[1]["ended_at"], 7);
        assert_eq!(fold(&text, Run::Failed)[1]["status"], "failed");
        assert_eq!(fold(&text, Run::Lives)[1]["status"], "running");
        // A step that failed stays failed.
        let failed = format!(
            "{text}{}\n",
            json!({"at": 8, "step": "cleanup", "event": "fail"})
        );
        assert_eq!(fold(&failed, Run::Ended)[1]["status"], "failed");
    }

    #[test]
    fn detail_lines_stop_past_the_bound_but_step_events_go_on() {
        let run = tempfile::tempdir().unwrap();
        let activity = Activity::new(run.path());
        activity.start("agent");
        for n in 0..MAX_LINES + 10 {
            activity.line("agent", &format!("line {n}"));
        }
        activity.end("agent", Some("5 findings".into()));
        let written = lines_of(run.path());
        let details: Vec<&Value> = written.iter().filter(|l| l.get("line").is_some()).collect();
        assert_eq!(details.len(), MAX_LINES + 1);
        assert_eq!(details.last().unwrap()["line"], MORE);
        assert_eq!(written.last().unwrap()["event"], "end");
        // whooper show gives the newest SHOWN_LINES of them.
        let step = &steps(run.path(), Run::Lives)[0];
        let shown = step["lines"].as_array().unwrap();
        assert_eq!(shown.len(), SHOWN_LINES);
        assert_eq!(shown.last().unwrap()["line"], MORE);
        assert_eq!(step["status"], "done");
    }

    #[test]
    fn the_setup_tail_is_the_logs_last_lines() {
        let run = tempfile::tempdir().unwrap();
        assert_eq!(setup_tail(run.path()), None);
        let log: String = (1..=50).map(|n| format!("line {n}\n")).collect();
        fs::write(run.path().join("setup.log"), log + "\n\n").unwrap();
        let tail = setup_tail(run.path()).unwrap();
        assert_eq!(tail.lines().count(), SETUP_TAIL);
        assert!(tail.starts_with("line 11\n") && tail.ends_with("line 50"));
    }

    #[test]
    fn summaries_come_from_the_files_the_steps_saved() {
        let run = tempfile::tempdir().unwrap();
        let write =
            |name: &str, value: Value| fs::write(run.path().join(name), value.to_string()).unwrap();
        assert_eq!(summary("test-gaps", run.path()), None);
        write(
            "test_gaps.json",
            json!({"measured": true, "summary": {"changed_lines": 40, "run": 28, "not_run": 12}}),
        );
        assert_eq!(
            summary("test-gaps", run.path()).as_deref(),
            Some("12 of 40 changed lines untested")
        );
        assert_eq!(summary("mutation", run.path()), None);
        write("findings.json", json!({"findings": [{}, {}]}));
        assert_eq!(summary("agent", run.path()).as_deref(), Some("2 findings"));
        assert_eq!(summary("fetch", run.path()), None);
    }

    #[test]
    fn follow_adds_a_line_per_tool_call_and_reads_a_new_transcript_from_its_start() {
        let run = tempfile::tempdir().unwrap();
        let activity = Arc::new(Activity::new(run.path()));
        let transcript = run.path().join("transcript.jsonl");
        let call = |name: &str, input: Value| {
            json!({"type": "assistant", "parent_tool_use_id": null,
                   "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}})
            .to_string()
                + "\n"
        };
        let read = call("Read", json!({"file_path": run.path().join("diff.patch")}));
        let grep = call(
            "Grep",
            json!({"pattern": "readConfig", "path": "/checkouts/o-r/0/head"}),
        );
        fs::write(&transcript, read.repeat(3)).unwrap();
        let follow = Follow::start(
            activity.clone(),
            "claude",
            transcript.clone(),
            vec![run.path().to_path_buf(), PathBuf::from("/checkouts/o-r/0")],
            "Session 2: ".into(),
        );
        std::thread::sleep(LOOK * 2);
        // The agent started again, in a shorter transcript.
        fs::write(&transcript, &grep).unwrap();
        drop(follow);
        let lines: Vec<String> = lines_of(run.path())
            .iter()
            .map(|l| l["line"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            lines,
            [
                "Session 2: Reading diff.patch",
                "Session 2: Reading diff.patch",
                "Session 2: Reading diff.patch",
                "Session 2: Searching for readConfig in head",
            ]
        );
    }
}
