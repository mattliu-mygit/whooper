//! An agent's answer so far and its steps, read from its transcript as it writes it, for a run the
//! page shows as it goes, such as whooper explain-code's (src/code_explain.rs) and a review's activity
//! (src/activity.rs).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::agent::Event;

/// How often an ask rewrites its answer so far at most, asks/<n>.partial.md, while its agent writes
/// the answer. Prompting Time tells the page a file changed 250 ms after the first change it hears
/// of, so the page shows the answer grow every half second or so.
const PARTIAL_EVERY: Duration = Duration::from_millis(200);
/// How often the ask looks for new lines in the agent's transcript.
const PARTIAL_LOOK: Duration = Duration::from_millis(50);

/// The answer so far of a run whose transcript says what it does as it goes (agent::events): the
/// text of the newest message of the run itself, not of a subagent it started. A message that calls a
/// tool is followed by another, so the text starts again at each new message; the last message's text
/// is the run's answer. Claude Code writes a message's text as it comes, but the API sends a reply
/// that follows a tool's result all at once when it ends, rather than as it is written (seen with
/// Claude Code 2.1.314 on 2026-12-01), as Devin's ACP server does too (Devin 3000.11.234 on
/// 2026-12-03), and Codex prints each message only whole, so the answer of an ask that reads files
/// shows only at its end; `steps`, one line per tool the run called, says what
/// it does meanwhile.
#[derive(Default)]
pub(crate) struct AnswerSoFar {
    text: String,
    pub(crate) steps: Vec<String>,
    /// Bytes of the transcript after its last whole line.
    rest: Vec<u8>,
    /// Whether a line other than a connection retry came since the last look (Streaming's clock).
    progressed: bool,
}

/// The step an ask shows while its agent tries to reach the model again (Event::Retry).
const RETRYING: &str = "Connection dropped · the agent is trying again";

impl AnswerSoFar {
    /// Takes in bytes agent's transcript gained, and says whether the text changed. roots are the
    /// review's record and the ask's workspace, which the steps name files in by their paths there.
    pub(crate) fn take(&mut self, agent: &str, bytes: &[u8], roots: &[PathBuf]) -> bool {
        self.rest.extend_from_slice(bytes);
        let Some(end) = self.rest.iter().rposition(|&b| b == b'\n') else {
            return false;
        };
        let lines: Vec<u8> = self.rest.drain(..=end).collect();
        let before = self.text.len();
        let mut started = false;
        for line in String::from_utf8_lossy(&lines).lines() {
            let Ok(line) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let events = crate::agent::events(agent, &line);
            // Any line but a connection retry shows the agent at work.
            self.progressed |= !events.contains(&Event::Retry);
            for event in events {
                match event {
                    Event::Message => {
                        self.text.clear();
                        started = true;
                    }
                    Event::Retry => {
                        self.text.clear();
                        started = true;
                        if self.steps.last().map(String::as_str) != Some(RETRYING) {
                            self.steps.push(RETRYING.into());
                        }
                    }
                    Event::Text(text) => self.text.push_str(&text),
                    Event::Tool { name, input } => self.steps.push(step(&name, &input, roots)),
                }
            }
        }
        started || self.text.len() != before
    }
}

/// One line that says what a tool call does, such as "Reading diff.patch" for Read of
/// <run>/diff.patch, "Editing head/api.go" for Edit of <workspace>/head/api.go, or "Running gh pr
/// view 4322" for Bash; a file outside roots is named by its path, and another tool by its name.
fn step(tool: &str, input: &Value, roots: &[PathBuf]) -> String {
    let arg = |key: &str| {
        let text = input[key].as_str().unwrap_or_default();
        let text = roots
            .iter()
            .find_map(|root| Path::new(text).strip_prefix(root).ok())
            .map_or(text.into(), |p| p.display().to_string());
        let line = text.lines().next().unwrap_or_default();
        // A long command or pattern shows its start, which says what it is.
        match line.char_indices().nth(STEP_CHARS) {
            Some((at, _)) => format!("{}…", &line[..at]),
            None => line.to_string(),
        }
    };
    let within = || match arg("path").as_str() {
        "" => String::new(),
        path => format!(" in {path}"),
    };
    match tool {
        "Read" => format!("Reading {}", arg("file_path")),
        "Edit" | "MultiEdit" => format!("Editing {}", arg("file_path")),
        "Write" => format!("Writing {}", arg("file_path")),
        "Grep" => format!("Searching for {}{}", arg("pattern"), within()),
        "Glob" => format!("Finding files named {}{}", arg("pattern"), within()),
        "Skill" => format!("Loading the {} skill", arg("skill")),
        "Bash" => {
            // A program named by its path, as whooper ask-read is, shows by its name.
            let command = arg("command");
            let program = command.split(' ').next().unwrap_or_default();
            let name = program.rsplit('/').next().unwrap_or(program);
            format!("Running {name}{}", &command[program.len()..])
        }
        "WebFetch" => format!("Fetching {}", arg("url")),
        "WebSearch" => format!("Searching the web for {}", arg("query")),
        // Devin's get_output, which waits for a command its exec tool moved to the background.
        "get_output" => "Waiting for a command".into(),
        // An MCP tool, mcp__<server>__<tool>, by its own name.
        _ => format!("Using {}", tool.rsplit("__").next().unwrap_or(tool)),
    }
}

/// The most characters a step shows of a tool call's argument.
const STEP_CHARS: usize = 100;

/// The thread that keeps asks/<n>.partial.md, the answer so far, and asks/<n>.steps.txt, one line
/// per tool call so far, while the agent writes its transcript.
pub(crate) struct Streaming {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl Streaming {
    /// Starts reading transcript as it grows, and rewriting partial with the answer so far and steps
    /// with the steps so far, at most every PARTIAL_EVERY. A new message's text replaces the last
    /// message's only once it has some, so the answer so far never goes blank. roots are the folders
    /// the steps name files in by their paths there (AnswerSoFar::take); first are steps Whooper took
    /// before the agent's, which the list starts with; clock, when given, gets the time of each read
    /// that found the agent at work (watch::Watch::progress_clock).
    pub(crate) fn start(
        agent: &str,
        transcript: PathBuf,
        partial: PathBuf,
        steps: PathBuf,
        roots: Vec<PathBuf>,
        first: Vec<String>,
        clock: Option<std::sync::Arc<std::sync::atomic::AtomicI64>>,
    ) -> Streaming {
        use std::io::{Read, Seek, SeekFrom};
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let agent = agent.to_string();
        let thread = std::thread::spawn(move || {
            let mut answer = AnswerSoFar {
                steps: first,
                ..AnswerSoFar::default()
            };
            let (mut read, mut written, mut stepped) = (0u64, String::new(), 0);
            let mut last = std::time::Instant::now()
                .checked_sub(PARTIAL_EVERY)
                .unwrap_or_else(std::time::Instant::now);
            loop {
                let last_look = stopping.load(std::sync::atomic::Ordering::Acquire);
                if let Ok(mut file) = fs::File::open(&transcript) {
                    let mut bytes = Vec::new();
                    if file.seek(SeekFrom::Start(read)).is_ok()
                        && file.read_to_end(&mut bytes).is_ok()
                    {
                        read += bytes.len() as u64;
                        answer.take(&agent, &bytes, &roots);
                        if std::mem::take(&mut answer.progressed)
                            && let Some(clock) = &clock
                        {
                            clock.store(
                                jiff::Timestamp::now().as_millisecond(),
                                std::sync::atomic::Ordering::SeqCst,
                            );
                        }
                    }
                }
                let due = last_look || last.elapsed() >= PARTIAL_EVERY;
                if due && answer.steps.len() != stepped {
                    if eevee_os::fs::write_atomic(&steps, answer.steps.join("\n").as_bytes(), 0o600)
                        .is_ok()
                    {
                        stepped = answer.steps.len();
                    }
                    last = std::time::Instant::now();
                }
                if due && !answer.text.is_empty() && answer.text != written {
                    if eevee_os::fs::write_atomic(&partial, answer.text.as_bytes(), 0o600).is_ok() {
                        written.clone_from(&answer.text);
                    }
                    last = std::time::Instant::now();
                }
                if last_look {
                    return;
                }
                std::thread::sleep(PARTIAL_LOOK);
            }
        });
        Streaming { stop, thread }
    }

    /// Writes the answer so far once more, from the transcript as the agent left it, and stops.
    pub(crate) fn stop(self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn delta(text: &str) -> String {
        json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "content_block_delta", "index": 0,
                         "delta": {"type": "text_delta", "text": text}}})
        .to_string()
            + "\n"
    }

    fn run() -> &'static [PathBuf] {
        static ROOTS: std::sync::LazyLock<Vec<PathBuf>> = std::sync::LazyLock::new(|| {
            vec![
                PathBuf::from("/state/runs/r1"),
                PathBuf::from("/cache/checkouts/o-r/ask-0"),
            ]
        });
        &ROOTS
    }

    fn start() -> String {
        json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "message_start", "message": {}}})
        .to_string()
            + "\n"
    }

    #[test]
    fn the_answer_so_far_is_the_newest_messages_text_from_whole_lines() {
        let mut answer = AnswerSoFar::default();
        let first = start() + &delta("Let me read ") + &delta("the diff.");
        // Half a line waits for the rest of it.
        let (a, b) = first.split_at(first.len() - 7);
        assert!(answer.take("claude", a.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read ");
        assert!(answer.take("claude", b.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read the diff.");
        // A subagent's text, a tool's input, and other lines change nothing.
        let other = json!({"type": "stream_event", "parent_tool_use_id": "t1",
               "event": {"type": "content_block_delta",
                         "delta": {"type": "text_delta", "text": "inner"}}})
        .to_string()
            + "\n"
            + &json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "content_block_delta",
                         "delta": {"type": "input_json_delta", "partial_json": "{"}}})
            .to_string()
            + "\n{\"type\": \"assistant\"}\nnot json\n";
        assert!(!answer.take("claude", other.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read the diff.");
        // A new message starts the text again.
        assert!(answer.take(
            "claude",
            (start() + &delta("It hides **a** change.")).as_bytes(),
            run()
        ));
        assert_eq!(answer.text, "It hides **a** change.");
    }

    #[test]
    fn a_codex_runs_answer_so_far_is_its_newest_message_and_its_steps_its_commands_searches_and_edits()
     {
        let mut answer = AnswerSoFar::default();
        let events = include_str!("../tests/fixtures/codex-events.jsonl");
        let roots = [PathBuf::from(
            "/home/sam/.local/state/whooper/runs/20310727T010246Z-12",
        )];
        assert!(answer.take("codex", events.as_bytes(), &roots));
        assert!(
            answer
                .text
                .starts_with("No. In PR `example-org/example-repo#12`")
        );
        let steps: Vec<String> = answer
            .steps
            .iter()
            .map(|s| s.chars().take(40).collect())
            .collect();
        assert_eq!(
            steps,
            [
                "Running ls -la /home/sam/.local/state/wh",
                "Running find /home/sam/.local/state/whoo",
                "Running find /home/sam/.claude/skills -m",
                "Searching the web for latest Python rele",
                "Writing /home/sam/work/notes.txt",
            ]
        );
    }

    #[test]
    fn the_steps_are_a_line_per_tool_call_of_the_run_itself() {
        let call = |parent: Value, name: &str, input: Value| {
            json!({"type": "assistant", "parent_tool_use_id": parent,
                   "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}})
            .to_string()
                + "\n"
        };
        let mut answer = AnswerSoFar::default();
        let lines = call(Value::Null, "Read", json!({"file_path": "/state/runs/r1/diff.patch"}))
            + &call(Value::Null, "Grep", json!({"pattern": "readConfig", "path": "/state/runs/r1/head"}))
            // A subagent's call adds nothing.
            + &call(json!("t9"), "Read", json!({"file_path": "/elsewhere"}))
            + &call(Value::Null, "Bash", json!({"command": "gh pr view 4322\necho done"}))
            + &call(Value::Null, "Bash", json!({"command": "/opt/whooper/bin/whooper ask-read pr 4322"}))
            + &call(Value::Null, "Skill", json!({"skill": "go-engineering"}))
            + &call(Value::Null, "Glob", json!({"pattern": "**/*.go"}))
            + &call(Value::Null, "Read", json!({"file_path": "/Users/me/notes.md"}))
            + &call(Value::Null, "mcp__github__get_pr", json!({}))
            + &call(Value::Null, "Edit", json!({"file_path": "/cache/checkouts/o-r/ask-0/head/api.go"}))
            + &call(Value::Null, "Write", json!({"file_path": "/state/runs/r1/asks/1.tmp/x.go"}))
            + &call(Value::Null, "Bash", json!({"command": "x".repeat(STEP_CHARS + 5)}))
            + &call(Value::Null, "get_output", json!({"shell_id": "e597f9"}));
        // The steps don't change the answer so far.
        assert!(!answer.take("claude", lines.as_bytes(), run()));
        assert_eq!(
            answer.steps,
            [
                "Reading diff.patch",
                "Searching for readConfig in head",
                "Running gh pr view 4322",
                "Running whooper ask-read pr 4322",
                "Loading the go-engineering skill",
                "Finding files named **/*.go",
                "Reading /Users/me/notes.md",
                "Using get_pr",
                "Editing head/api.go",
                "Writing asks/1.tmp/x.go",
                &format!("Running {}…", "x".repeat(STEP_CHARS)),
                "Waiting for a command",
            ]
        );
    }
}
