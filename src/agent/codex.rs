//! Codex CLI (`codex exec`, OpenAI's codex): each job's arguments and sandbox, its JSON-lines
//! transcript, and its sessions. Checked against codex-cli 0.162.1 on 2026-12-03.
//!
//! Every run prints its events with --json to <prefix>.transcript.jsonl, or the run directory's
//! transcript.jsonl for a review: thread.started with the session's ID, then item.started and
//! item.completed for each message, shell command, file change, MCP tool call, and web search. A
//! message comes whole, never word by word, so an answer shows message by message. Every job but a
//! review answers with its last message, which -o writes to a file, and which becomes the job's
//! answer once the run exits 0; a review writes findings.json and overview.json itself. A review, a
//! poll, and an ask run through eevee (super::once), which gives Codex the prompt on stdin.
//!
//! Codex has no rules that allow or deny one command by name, as Claude Code and Devin have. Its
//! sandbox limits what every shell command may do instead, so each job gets the sandbox nearest to
//! what it may do (super):
//!
//! - A review runs in the workspace-write sandbox with the network on: it writes in the head
//!   worktree, the run directory, the merge base's worktree, the asks' read-only checkouts, the Go
//!   build cache, and the clone's .git, where ask-read fetches PR heads (src/ask_read.rs), and reads
//!   anything. The sandbox keeps every .git folder in those read-only but the clone's, so a git command
//!   that writes in the head worktree, such as git add, fails there. It reads GitHub through the job's
//!   broker (super::broker), whose socket the sandbox lets it reach with the network on. MCP servers of
//!   the user's config whose names hold "slack" are turned off, as Slack's writes are denied for the
//!   other CLIs.
//! - A poll and a Read run get the read-only sandbox, whose commands can't write or reach the network,
//!   and none of the user's config, so no MCP server or plugin loads; a poll gets no web search, and a
//!   Read run gets Codex's web search tool. A Read run's gh and ask-read can't run there.
//! - A resolution gets the workspace-write sandbox in its empty folder with the network on, for gh's
//!   reads through the broker, and none of the user's config. Nothing but its prompt keeps it to
//!   gh's read commands.
//! - An ask runs in the workspace-write sandbox a review gets, in its workspace, with the user's
//!   config as it is, and keeps its session, which the conversation's next ask resumes with
//!   `codex exec resume`.
//!
//! A job runs on [agents.codex]'s model when it names one: poll_model for a poll, ask_model for an
//! ask, first or resumed, and review_model for every other job and for a poll or ask whose key is
//! left out. Without one, a job runs on the model the user's config gives Codex, or on Codex's own
//! default for a job that loads none of that config.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use eevee::spec::{CodexOptions, Level, Profile, Settings};

use super::once::Once;
use super::{ASK_TOOLS, Event, Job, Start, answered, file, home, stream, tools_path, with_suffix};
use crate::config::Whooper;
use crate::fsx::{self, Result};
use crate::proc::Ended;
use eevee_sandbox::spawn::Spawn;

/// The settings every sandboxed run gets: no approval asked for, which nobody would give, so a command
/// the sandbox blocks fails.
const NO_APPROVALS: [&str; 2] = ["-c", "approval_policy=\"never\""];
/// The settings of a run that loads none of the user's config or command rules.
const NO_USER_CONFIG: [&str; 2] = ["--ignore-user-config", "--ignore-rules"];
/// workspace-write's setting that lets commands reach the network.
const NETWORK: [&str; 2] = ["-c", "sandbox_workspace_write.network_access=true"];

/// The model of [agents.codex] key, else of its review_model, when either names one.
fn model(s: &Start, key: &str) -> Option<String> {
    s.whooper
        .agent_setting("codex", key)
        .or_else(|| s.whooper.agent_setting("codex", "review_model"))
}

/// codex exec, with the model of [agents.codex] key, else of its review_model, when either names
/// one.
fn codex(s: &Start, key: &str) -> Command {
    let mut command = Command::new("codex");
    command.args(["exec", "--json"]);
    if let Some(model) = model(s, key) {
        command.args(["-m", &model]);
    }
    command.args([
        "-c".to_string(),
        format!("model_reasoning_effort=\"{}\"", s.whooper.effort("codex")),
    ]);
    command
}

/// The prompt, after `--` so a prompt that starts with "-" is not read as an option.
fn prompt(command: &mut Command, text: &str) {
    command.arg("--");
    command.arg(text);
}

/// The folder Codex keeps its config in: $CODEX_HOME, else ~/.codex.
fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".codex"))
}

/// Each MCP server of the user's Codex config whose name holds "slack", which a review turns off. A
/// name with other characters than letters, digits, - and _ stays on.
fn no_slack() -> Vec<String> {
    let text = fsx::read_text(&codex_home().join("config.toml")).unwrap_or_default();
    let Ok(config) = text.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(servers) = config.get("mcp_servers").and_then(|s| s.as_table_like()) else {
        return Vec::new();
    };
    servers
        .iter()
        .map(|(name, _)| name)
        .filter(|name| name.to_lowercase().contains("slack"))
        // Codex reads `-c mcp_servers."x".enabled` as a new server named with the quotes, so only a
        // name a dotted path can hold unquoted is turned off (seen with codex-cli 0.162.1).
        .filter(|name| {
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_string)
        .collect()
}

/// The common .git folder of a worktree, the clone's, where git writes for all of its worktrees.
fn git_common_dir(worktree: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !dir.is_empty()).then(|| PathBuf::from(dir))
}

/// A review's, a judgment's, and an ask's run, as eevee runs it (super::once).
pub(super) fn once(s: &mut Start, job: &Job, folder: Option<&Path>) -> Result<Once> {
    let effort = Some(super::once::effort(s.whooper, "codex")?);
    match *job {
        Job::Review {
            prompt: text,
            run,
            base,
            work: review_work,
            ..
        } => {
            s.path = Some(tools_path(review_work, s.env, &["ask-read"])?);
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            let mut writable: Vec<PathBuf> = vec![run.into(), base.into(), trees];
            writable.extend(
                s.env
                    .iter()
                    .rev()
                    .find(|(key, _)| key == "GOCACHE")
                    .map(|(_, value)| PathBuf::from(value)),
            );
            writable.extend(git_common_dir(base));
            // [agents.codex] review_level: the workspace-write sandbox by default; ask, the same
            // sandbox on Codex's app-server, which asks before anything but the reads it trusts, the
            // review's page answering (session.rs); or full, no sandbox and no approvals.
            let (level, allow_full_locally) = super::once::review_level(s.whooper, "codex");
            Ok(Once {
                agent: eevee::spec::Agent::Codex {
                    model: model(s, "review_model"),
                    options: CodexOptions {
                        disabled_mcp_servers: no_slack(),
                        ..CodexOptions::default()
                    },
                },
                // The network on, with the user's config, whose web search setting holds.
                profile: Profile {
                    level,
                    settings: Settings::User,
                    folders: writable,
                    network: true,
                    web: true,
                    effort,
                    keep_session: false,
                },
                workdir: super::once::workdir(folder)?,
                answer_schema: None,
                resume: None,
                allow_full_locally,
                prompt: fs::read_to_string(text)?,
                raw: Some(run.join("transcript.jsonl")),
                stderr: Some(run.join("stderr.log")),
                export: None,
            })
        }
        Job::Judge {
            prompt: text,
            prefix,
            schema,
            ..
        } => {
            let text = format!(
                "{}\nReply with only the JSON, with nothing before or after it. It must fit this JSON Schema:\n\n{}",
                fs::read_to_string(text)?,
                fs::read_to_string(schema)?
            );
            Ok(Once {
                agent: eevee::spec::Agent::Codex {
                    model: model(s, "poll_model"),
                    options: CodexOptions {
                        skip_git_repo_check: true,
                        ..CodexOptions::default()
                    },
                },
                // The read-only sandbox, none of the user's config, and no web search.
                profile: Profile {
                    level: Level::ReadOnly,
                    settings: Settings::None,
                    folders: Vec::new(),
                    network: false,
                    web: false,
                    effort,
                    keep_session: false,
                },
                workdir: s.empty_folder()?,
                answer_schema: None,
                resume: None,
                allow_full_locally: false,
                prompt: text,
                raw: Some(with_suffix(prefix, ".transcript.jsonl")),
                stderr: Some(with_suffix(prefix, ".stderr.log")),
                export: None,
            })
        }
        Job::Ask {
            prompt: text,
            prefix,
            run,
            workspace,
            resume,
            fix,
            place,
            ..
        } => {
            // Like the user's own session, but in the workspace-write sandbox a review gets, in its
            // workspace (src/ask_workspace.rs): commands may write only in the workspace, the run
            // directory, the ask's folder, the asks' read-only checkouts, the Go build cache, and the
            // clone's .git, and may reach the network, with no approval asked for, so a command the
            // sandbox blocks fails. Codex has no mode that judges each call, as Claude's auto and
            // Devin's smart do. The session is kept, so the conversation's next ask resumes it with
            // only its question (`codex exec resume`); eevee gives the sandbox and its folders as
            // config, which both commands take. A fix agent runs at [agents.codex] fixes_level
            // instead: at ask, the same sandbox on the app-server, which asks before anything but the
            // reads it trusts, the user answering (session.rs).
            let (level, allow_full_locally) =
                super::once::ask_level(s.whooper, "codex", fix.is_some(), place);
            let folder = s.empty_folder()?;
            s.path = Some(tools_path(&folder, s.env, &ASK_TOOLS)?);
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            let mut writable: Vec<PathBuf> = vec![run.into(), folder.clone(), trees];
            writable.extend(workspace.map(PathBuf::from));
            writable.extend(
                s.env
                    .iter()
                    .rev()
                    .find(|(key, _)| key == "GOCACHE")
                    .map(|(_, value)| PathBuf::from(value)),
            );
            writable.extend(workspace.and_then(|w| git_common_dir(&w.join("head"))));
            Ok(Once {
                agent: eevee::spec::Agent::Codex {
                    model: model(s, "ask_model"),
                    options: CodexOptions {
                        skip_git_repo_check: true,
                        ..CodexOptions::default()
                    },
                },
                // With the user's config as it is, whose web search setting holds.
                profile: Profile {
                    level,
                    settings: Settings::User,
                    folders: writable,
                    network: true,
                    web: true,
                    effort,
                    keep_session: true,
                },
                workdir: workspace.map_or(folder, |w| w.join("head")),
                answer_schema: None,
                resume: resume.map(str::to_string),
                allow_full_locally,
                prompt: fs::read_to_string(text)?,
                raw: Some(with_suffix(prefix, ".transcript.jsonl")),
                stderr: Some(with_suffix(prefix, ".stderr.log")),
                export: None,
            })
        }
        _ => unreachable!("only a review, a judgment, and an ask run through eevee"),
    }
}

pub(super) fn command(s: &mut Start, job: &Job) -> Result<Command> {
    let mut command;
    match *job {
        Job::Review { .. } | Job::Judge { .. } | Job::Ask { .. } => {
            unreachable!("eevee runs these (once)")
        }
        Job::Resolve {
            prompt: text,
            prefix,
            ..
        } => {
            let text = format!(
                "{}\nRun only gh pr list, gh pr view, and gh search prs, which read GitHub, and no command that changes anything.\n",
                fs::read_to_string(text)?
            );
            let folder = s.empty_folder()?;
            command = codex(s, "review_model");
            command
                .current_dir(&folder)
                .args([
                    "--ephemeral",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "workspace-write",
                ])
                .args(NO_USER_CONFIG)
                .args(NO_APPROVALS)
                .args(NETWORK)
                .args(["-c", "web_search=\"disabled\"", "-o"])
                .arg(folder.join("answer.md"));
            prompt(&mut command, &text);
            command
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?)
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        Job::Read {
            prompt: text,
            prefix,
            ask_model,
            ..
        } => {
            let text = format!(
                "{}\nThis run's shell can only read files and has no network, so gh and ask-read can't run in it: read the files above with cat, sed -n, and rg, and search the web with your web search tool.\n",
                fs::read_to_string(text)?
            );
            let folder = s.empty_folder()?;
            s.path = Some(tools_path(&folder, s.env, &["ask-read"])?);
            command = codex(
                s,
                if ask_model {
                    "ask_model"
                } else {
                    "review_model"
                },
            );
            command
                .current_dir(&folder)
                .args([
                    "--ephemeral",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                ])
                .args(NO_USER_CONFIG)
                .args(NO_APPROVALS)
                .args(["-c", "web_search=\"live\"", "-o"])
                .arg(folder.join("answer.md"));
            prompt(&mut command, &text);
            command
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?)
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
    }
    Ok(command)
}

/// Logs what a review used, or moves another job's last message to its answer.
pub(super) fn finish(s: &Start, job: &Job, status: i32) -> Result<Ended> {
    match *job {
        Job::Review { run, .. } => {
            log_cost(s, run);
            Ok(Ended::Exited(status))
        }
        Job::Judge { .. } | Job::Ask { .. } => {
            unreachable!("a judgment's and an ask's answer come from eevee (once::answered_with)")
        }
        Job::Read { answer, .. } | Job::Resolve { answer, .. } => {
            if status != 0 {
                return Ok(Ended::Exited(status));
            }
            let written = s.work.as_ref().map(|work| work.path().join("answer.md"));
            let ok = written.is_some_and(|written| {
                fsx::read_text(&written).is_some_and(|t| !t.trim().is_empty())
                    && fs::rename(&written, answer).is_ok()
            });
            Ok(answered(status, ok))
        }
    }
}

/// Says what a review in run used: its tokens and commands, from `codex exec`'s events or, for a
/// session, the app-server's.
pub(super) fn log_cost(s: &Start, run: &Path) {
    let lines = stream(&run.join("transcript.jsonl"));
    let tokens = |exec: &str, server: &str| -> u64 {
        lines
            .iter()
            .filter_map(|l| match (l["type"].as_str(), l["method"].as_str()) {
                (Some("turn.completed"), _) => l["usage"][exec].as_u64(),
                // Each model call's own, as eevee adds them up.
                (_, Some("thread/tokenUsage/updated")) => {
                    l["params"]["tokenUsage"]["last"][server].as_u64()
                }
                _ => None,
            })
            .sum()
    };
    let commands = lines
        .iter()
        .flat_map(item)
        .filter(|(kind, item)| *kind == "item.completed" && item["type"] == "command_execution")
        .count();
    eprintln!(
        "whooper-review: {} input and {} output tokens in {} minutes, {commands} commands",
        tokens("input_tokens", "inputTokens"),
        tokens("output_tokens", "outputTokens"),
        s.started.elapsed().as_secs() / 60,
    );
}

/// The item a line says started or completed, as `codex exec --json` names it: `item.started`
/// with a `command_execution` item, say; the app-server's `item/started` with a
/// `commandExecution` item becomes the same, its item's type in exec's words.
fn item(line: &Value) -> Option<(&'static str, Value)> {
    let (kind, item) = match (line["type"].as_str(), line["method"].as_str()) {
        (Some("item.started"), _) => ("item.started", &line["item"]),
        (Some("item.completed"), _) => ("item.completed", &line["item"]),
        (_, Some("item/started")) => ("item.started", &line["params"]["item"]),
        (_, Some("item/completed")) => ("item.completed", &line["params"]["item"]),
        _ => return None,
    };
    let mut item = item.clone();
    let exec = match item["type"].as_str()? {
        "commandExecution" => "command_execution",
        "mcpToolCall" => "mcp_tool_call",
        "fileChange" => "file_change",
        "webSearch" => "web_search",
        "agentMessage" => "agent_message",
        _ => return Some((kind, item)),
    };
    item["type"] = json!(exec);
    Some((kind, item))
}

/// The thread_id of thread.started in an ask's transcript, or the thread the app-server's answer to
/// thread/start or thread/resume names in a fix agent's session (session.rs). None when the run was
/// asked to resume a session Codex no longer has: it then exits 1 before it prints any event (seen on
/// 2026-12-03).
pub(super) fn session(prefix: &Path) -> Option<String> {
    stream(&with_suffix(prefix, ".transcript.jsonl"))
        .into_iter()
        .find_map(|l| {
            let id = if l["type"] == "thread.started" {
                &l["thread_id"]
            } else {
                &l["result"]["thread"]["id"]
            };
            id.as_str().map(str::to_string)
        })
}

pub(super) fn forget(whooper: &Whooper, id: &str) {
    let mut command = Command::new("codex");
    command
        .args(["delete", "--force", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The environment an agent gets, without GitHub credentials, which deleting a session needs none of.
    super::github::seal(&mut command, whooper, None);
    let _ = command.status_locked();
}

/// A shell command as the run wrote it, without the shell Codex runs it in: `cat calc.py` for
/// `/bin/zsh -lc 'cat calc.py'`.
fn unwrapped(command: &str) -> String {
    let Some((_, inner)) = command.split_once(" -lc ") else {
        return command.to_string();
    };
    let quoted = |q: char| inner.len() >= 2 && inner.starts_with(q) && inner.ends_with(q);
    if quoted('\'') {
        inner[1..inner.len() - 1].replace("'\\''", "'")
    } else if quoted('"') {
        inner[1..inner.len() - 1].replace("\\\"", "\"")
    } else {
        inner.to_string()
    }
}

/// What one event says the run did, in Claude Code's names of the tools: a shell command and an MCP
/// tool call as they start, each file of a file change as it starts, a web search once it has its
/// query, and a message once it is whole; `codex exec`'s events or, for a session (session.rs),
/// the app-server's notifications of the same items.
pub(super) fn events(line: &Value) -> Vec<Event> {
    let Some((kind, item)) = item(line) else {
        return Vec::new();
    };
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
    let tool = |name: &str, input: Value| Event::Tool {
        name: name.into(),
        input,
    };
    match (Some(kind), item["type"].as_str()) {
        (Some("item.started"), Some("command_execution")) => {
            vec![tool(
                "Bash",
                json!({"command": unwrapped(&text("command"))}),
            )]
        }
        (Some("item.started"), Some("mcp_tool_call")) => vec![tool(
            &format!("mcp__{}__{}", text("server"), text("tool")),
            item["arguments"].clone(),
        )],
        (Some("item.started"), Some("file_change")) => item["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|change| {
                // exec's kind is "add"; the app-server's {"type": "add"}.
                let name = if change["kind"] == "add" || change["kind"]["type"] == "add" {
                    "Write"
                } else {
                    "Edit"
                };
                tool(name, json!({"file_path": change["path"]}))
            })
            .collect(),
        (Some("item.completed"), Some("web_search")) => {
            vec![tool("WebSearch", json!({"query": text("query")}))]
        }
        (Some("item.completed"), Some("agent_message")) => {
            vec![Event::Message, Event::Text(text("text"))]
        }
        _ => Vec::new(),
    }
}

/// How the prompts name Codex's tools, limits, and way of returning the findings.
pub(super) fn wording(findings: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("shell", "shell".into()),
        (
            "output_limit",
            "the shell returns only part of a long output".into(),
        ),
        ("probe_rule", String::new()),
        ("answer", super::findings_file(findings)),
        (
            "file_tools",
            "`cat`, `sed -n`, and `rg` in your shell".into(),
        ),
        ("web_tools", "your web search tool".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Events of real codex exec --json runs (codex-cli 0.162.1, 2026-12-03): a Whooper ask, then a
    /// web search and a file change from another run, with home folders renamed and long outputs cut.
    const EVENTS: &str = include_str!("../../tests/fixtures/codex-events.jsonl");

    #[test]
    fn the_events_say_each_command_search_and_file_change_as_it_starts_and_each_message_whole() {
        let events: Vec<Event> = EVENTS
            .lines()
            .flat_map(|line| events(&serde_json::from_str(line).unwrap()))
            .collect();
        let tools: Vec<(String, Value)> = events
            .iter()
            .filter_map(|e| match e {
                Event::Tool { name, input } => Some((name.clone(), input.clone())),
                _ => None,
            })
            .collect();
        let names: Vec<&str> = tools.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Bash", "Bash", "Bash", "WebSearch", "Write"]);
        assert_eq!(
            tools[2].1["command"],
            "find /home/sam/.claude/skills -maxdepth 2 -name SKILL.md -print 2>/dev/null | sort | head -20"
        );
        assert!(
            tools[0].1["command"]
                .as_str()
                .unwrap()
                .starts_with("ls -la /home/sam/.local/state/whooper/runs/")
        );
        assert_eq!(
            tools[3].1["query"],
            "latest Python release official Python downloads"
        );
        assert_eq!(tools[4].1["file_path"], "/home/sam/work/notes.txt");
        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2);
        assert!(texts[1].starts_with("No. In PR `example-org/example-repo#12`"));
        assert_eq!(events.iter().filter(|e| **e == Event::Message).count(), 2);
    }

    #[test]
    fn the_app_servers_notifications_say_the_same_steps_as_execs_events() {
        let note = |method: &str, item: Value| json!({"method": method, "params": {"threadId": "t", "turnId": "u", "item": item}});
        let lines = [
            note(
                "item/started",
                json!({"type": "commandExecution", "id": "1", "command": "/bin/bash -lc 'cat a.go'"}),
            ),
            note(
                "item/started",
                json!({"type": "fileChange", "id": "2", "changes": [
                    {"path": "/w/new.go", "kind": {"type": "add"}},
                    {"path": "/w/a.go", "kind": {"type": "update", "move_path": null}}]}),
            ),
            note(
                "item/started",
                json!({"type": "mcpToolCall", "id": "3", "server": "s", "tool": "t", "arguments": {"q": 1}}),
            ),
            note(
                "item/completed",
                json!({"type": "webSearch", "id": "4", "query": "go release"}),
            ),
            note(
                "item/completed",
                json!({"type": "agentMessage", "id": "5", "text": "Done."}),
            ),
            // Started commands complete too, and other notifications say nothing.
            note(
                "item/completed",
                json!({"type": "commandExecution", "id": "1", "command": "cat a.go"}),
            ),
            json!({"method": "turn/completed", "params": {"threadId": "t", "turn": {"id": "u"}}}),
        ];
        let events: Vec<Event> = lines.iter().flat_map(events).collect();
        assert_eq!(
            events,
            [
                Event::Tool {
                    name: "Bash".into(),
                    input: json!({"command": "cat a.go"})
                },
                Event::Tool {
                    name: "Write".into(),
                    input: json!({"file_path": "/w/new.go"})
                },
                Event::Tool {
                    name: "Edit".into(),
                    input: json!({"file_path": "/w/a.go"})
                },
                Event::Tool {
                    name: "mcp__s__t".into(),
                    input: json!({"q": 1})
                },
                Event::Tool {
                    name: "WebSearch".into(),
                    input: json!({"query": "go release"})
                },
                Event::Message,
                Event::Text("Done.".into()),
            ]
        );
    }

    #[test]
    fn a_command_shows_without_the_shell_codex_runs_it_in() {
        assert_eq!(unwrapped("/bin/zsh -lc 'cat calc.py'"), "cat calc.py");
        assert_eq!(
            unwrapped(r#"/bin/zsh -lc "sed -n '1,240p' SKILL.md""#),
            "sed -n '1,240p' SKILL.md"
        );
        assert_eq!(unwrapped("/bin/bash -lc 'echo '\\''hi'\\'''"), "echo 'hi'");
        assert_eq!(unwrapped("ls -la"), "ls -la");
    }
}
