//! Claude Code (`claude -p`): each job's arguments, its stream-json transcript, and its sessions.
//!
//! Every run prints stream-json to <prefix>.transcript.jsonl, or the run directory's transcript.jsonl
//! for a review. A review, a poll, and an ask run through eevee (super::once), which gives Claude the
//! prompt on stdin. A review and a poll return their JSON as the result's structured output, which
//! --json-schema checks; an ask, a Read run, and a resolution return their answer as the result's
//! text.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use eevee::spec::{ClaudeOptions, Level, Profile, Settings};

use super::once::Once;
use super::{
    ASK_TOOLS, Event, GH_ASK_READS, GH_READS, Job, Start, answered, file, home, stream, tools_path,
    with_suffix,
};
use crate::fsx::{self, Result};
use crate::proc::Ended;

/// Every tool of Claude's Slack connector, which every run but an ask is denied, as Devin's are.
const SLACK: &str = "mcp__claude_ai_Slack__*";

/// How a review's prompt tells Claude to return its findings (wording).
const ANSWER: &str =
    "Return the findings as your structured output, in the JSON format this run requires.";

/// once, a review's run in a provider's sandbox, as a session runs it (super::live_on_provider):
/// a session has no structured output, so the prompt has Claude write findings.json in the run
/// directory there, as Devin's and Codex's say, which comes back as theirs does; and it keeps its
/// session, which each turn's Claude resumes, for as long as the session lives.
pub(super) fn as_session(once: &mut Once) {
    let schema = Path::new(crate::review::env_place::SCHEMAS_AT).join("findings.json");
    once.prompt = once.prompt.replace(ANSWER, &super::findings_file(&schema));
    once.answer_schema = None;
    once.profile.keep_session = true;
}

/// A review's, a judgment's, and an ask's run, as eevee runs it (super::once).
pub(super) fn once(s: &mut Start, job: &Job, folder: Option<&Path>) -> Result<Once> {
    let whooper = s.whooper;
    let model = |key: &str| whooper.agent_required("claude", key);
    let effort = Some(super::once::effort(whooper, "claude")?);
    match *job {
        Job::Review {
            prompt,
            run,
            base,
            work: review_work,
            ..
        } => {
            s.path = Some(tools_path(review_work, s.env, &["ask-read"])?);
            // The run starts in the head's worktree, in auto mode with the user's own setup, and may
            // write there, in the run directory, and in the merge base's worktree, outside the run
            // directory (src/checkouts.rs). It reads other PRs of the stack as an ask does: whooper
            // ask-read, allowed by name, and the read-only checkouts ask-read pr makes
            // (src/ask_trees.rs). The run's skills are links into the skills cache and [skills]
            // local_dir; adding those folders lets a read of a skill pass however Claude Code resolves
            // the link.
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            let mut folders = vec![run.to_path_buf(), base.to_path_buf(), trees];
            folders.extend(crate::skill_source::roots(
                &run.join(crate::skill_source::FOLDER),
            ));
            // With no [agents.claude] budget_usd, the run has no spending limit.
            let budget_usd = match whooper.agent_setting("claude", "budget_usd") {
                Some(budget) => match budget.parse::<f64>() {
                    Ok(budget) => Some(budget),
                    Err(_) => crate::fail!(
                        "whooper: [agents.claude] budget_usd is {budget}, which is no amount"
                    ),
                },
                None => None,
            };
            Ok(Once {
                agent: eevee::spec::Agent::Claude {
                    model: Some(model("review_model")?),
                    options: ClaudeOptions {
                        allowed_tools: vec![
                            "Bash(ask-read *)".into(),
                            format!("Bash({} ask-read *)", fsx::me()?.display()),
                        ],
                        disallowed_tools: vec![SLACK.into()],
                        budget_usd,
                        disable_auto_memory: true,
                        ..ClaudeOptions::default()
                    },
                },
                profile: Profile {
                    level: Level::Auto,
                    settings: Settings::User,
                    folders,
                    network: true,
                    web: true,
                    effort,
                    keep_session: false,
                },
                workdir: super::once::workdir(folder)?,
                answer_schema: Some(super::once::schema(&s.schemas.join("findings.json"))?),
                resume: None,
                allow_full_locally: false,
                prompt: fs::read_to_string(prompt)?,
                raw: Some(run.join("transcript.jsonl")),
                stderr: Some(run.join("stderr.log")),
                export: None,
            })
        }
        Job::Judge {
            prompt,
            prefix,
            schema,
            ..
        } => Ok(Once {
            // No tools, and only the user's own settings, without CLAUDE.md or memory.
            agent: eevee::spec::Agent::Claude {
                model: Some(model("poll_model")?),
                options: ClaudeOptions {
                    disable_auto_memory: true,
                    disable_project_instructions: true,
                    ..ClaudeOptions::default()
                },
            },
            profile: Profile {
                level: Level::None,
                settings: Settings::User,
                folders: Vec::new(),
                network: false,
                web: false,
                effort,
                keep_session: false,
            },
            workdir: super::once::workdir(folder)?,
            answer_schema: Some(super::once::schema(schema)?),
            resume: None,
            allow_full_locally: false,
            prompt: fs::read_to_string(prompt)?,
            raw: Some(with_suffix(prefix, ".transcript.jsonl")),
            stderr: None,
            export: None,
        }),
        Job::Ask {
            prompt,
            prefix,
            run,
            workspace,
            resume,
            fix,
            place,
            ..
        } => {
            // Like the user's own session, but in auto mode: Claude's classifier approves the calls it
            // judges safe and, with no one to answer a prompt, refuses the rest, so an instruction in
            // the PR's text, or a request a compromised page sends, cannot run anything it likes. The
            // user's settings, hooks, skills, and MCP servers load as in their own session, so the run
            // can still write to Slack when the classifier allows it, which the prompt tells it not to
            // do unless the user asks; it holds no GitHub login (github::additions). It starts in its
            // workspace, the folder an ask holds (src/ask_workspace.rs), and the run directory, the
            // tools folder (tools_path), and the asks' read-only checkouts are added folders so it
            // knows of them. Auto memory stays off, as for every run, so an ask writes no notes for
            // its checkout's path. A fix agent runs at [agents.claude] fixes_level instead, as a
            // session (session.rs): at full, the default, Claude's bypassPermissions mode; at ask,
            // its default mode, whose prompts wait on the user. At every level it is denied every
            // Slack tool and the deny rules (super::deny), which hold in bypassPermissions mode too
            // and which its prompt names. On a provider a swarm agent runs at review_level and any
            // other ask at full, denied what a fix agent is there (once::ask_level).
            let (level, allow_full_locally) =
                super::once::ask_level(whooper, "claude", fix.is_some(), place);
            let (denied, on_provider) = (fix.is_some() || place.is_some(), place.is_some());
            let folder = s.empty_folder()?;
            s.path = Some(tools_path(&folder, s.env, &ASK_TOOLS)?);
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            let mut folders = vec![run.to_path_buf(), folder.clone(), trees];
            folders.extend(workspace.map(Path::to_path_buf));
            Ok(Once {
                // A resumed session runs on the model given here, so a follow-up also moves a session
                // that started on another model to ask_model. Partial messages put the answer in the
                // transcript as it is written, which whooper ask copies to asks/<n>.partial.md for the
                // page.
                agent: eevee::spec::Agent::Claude {
                    model: Some(whooper.ask_model("claude")?),
                    options: ClaudeOptions {
                        partial_messages: true,
                        disable_auto_memory: true,
                        disallowed_tools: match denied {
                            true => std::iter::once(SLACK.to_string())
                                .chain(super::deny::claude(whooper, on_provider))
                                .collect(),
                            false => Vec::new(),
                        },
                        ..ClaudeOptions::default()
                    },
                },
                // The session is kept, so the conversation's next ask resumes it with only its
                // question, and the agent keeps what it read and the skills it loaded.
                profile: Profile {
                    level,
                    settings: Settings::User,
                    folders,
                    network: true,
                    web: true,
                    effort,
                    keep_session: true,
                },
                workdir: workspace.map_or(folder, |w| w.join("head")),
                answer_schema: None,
                resume: resume.map(str::to_string),
                allow_full_locally,
                prompt: fs::read_to_string(prompt)?
                    + &match denied {
                        true => super::deny::note(whooper, "claude", "fixes", on_provider),
                        false => String::new(),
                    },
                raw: Some(with_suffix(prefix, ".transcript.jsonl")),
                stderr: Some(with_suffix(prefix, ".stderr.log")),
                export: None,
            })
        }
        _ => unreachable!("only a review, a judgment, and an ask run through eevee"),
    }
}

pub(super) fn command(s: &mut Start, job: &Job) -> Result<Command> {
    let whooper = s.whooper;
    let model = |key: &str| whooper.agent_required("claude", key);
    let mut command = Command::new("claude");
    command.args(["--effort", &whooper.effort("claude")]);
    match *job {
        Job::Review { .. } | Job::Judge { .. } | Job::Ask { .. } => {
            unreachable!("eevee runs these (once)")
        }
        Job::Read {
            prompt,
            prefix,
            run,
            ask_model,
            ..
        } => {
            // The run starts in an empty folder, with only the project settings of that folder, of which
            // it has none, so no allow rule of the user's settings approves a command, and no CLAUDE.md,
            // hook, or MCP server loads. The folder's .claude/skills links to the user's skills, which
            // load as the folder's own. dontAsk denies any call that would wait for an approval, so the
            // shell runs only the commands allowed by name, which read, and Claude Code's own read-only
            // commands, such as cat and grep, inside the folders below; and the file tools read only the
            // folder, the run directory, the skills, and the asks' read-only checkouts (src/ask_trees.rs).
            // A read anywhere else, such as ~/.ssh, waits for an approval, which dontAsk denies (seen with
            // Claude Code 2.1.314 on 2026-12-01). git is denied by name, since its read-only
            // forms need no approval and could fetch into the clone without its lock: whooper ask-read
            // runs git there.
            let folder = s.empty_folder()?;
            let skills = home().join(".claude/skills");
            fs::create_dir(folder.join(".claude"))?;
            std::os::unix::fs::symlink(&skills, folder.join(".claude/skills"))?;
            s.path = Some(tools_path(&folder, s.env, &["ask-read"])?);
            let ask_read = format!("Bash({} ask-read *)", fsx::me()?.display());
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            command
                .current_dir(&folder)
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args([
                    "--model",
                    &if ask_model {
                        whooper.ask_model("claude")?
                    } else {
                        model("review_model")?
                    },
                ])
                .args([
                    "--setting-sources",
                    "project",
                    "--strict-mcp-config",
                    "--tools",
                    "Read,Grep,Glob,Skill,Bash,WebFetch,WebSearch",
                    "--allowedTools",
                ])
                .args(GH_ASK_READS.map(|c| format!("Bash({c} *)")))
                .args(["Bash(ask-read *)", &ask_read, "WebFetch", "WebSearch"])
                .args(["--disallowedTools", "Bash(git *)", SLACK])
                .args(["--permission-mode", "dontAsk", "--add-dir"])
                .arg(run)
                .arg(&skills)
                .arg(&trees)
                // Partial messages put the answer in the transcript as it is written, which whooper
                // ask copies to asks/<n>.partial.md for the page.
                .args([
                    "--no-session-persistence",
                    "--output-format",
                    "stream-json",
                    "--include-partial-messages",
                    "--verbose",
                ])
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?)
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        Job::Resolve { prompt, prefix, .. } => {
            // An empty folder, no MCP servers, and only the shell, which dontAsk limits to the gh commands
            // allowed by name, which only read. Project settings alone load, of which the empty folder
            // has none, so no allow rule of the user's settings approves another command, as Devin's
            // resolution clears the user's allow.
            let folder = s.empty_folder()?;
            command
                .current_dir(&folder)
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args(["--model", &model("review_model")?])
                .args([
                    "--setting-sources",
                    "project",
                    "--strict-mcp-config",
                    "--tools",
                    "Bash",
                    "--allowedTools",
                ])
                .args(GH_READS.map(|c| format!("Bash({c}:*)")))
                .args([
                    "--permission-mode",
                    "dontAsk",
                    "--disallowedTools",
                    SLACK,
                    "--no-session-persistence",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                ])
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?)
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
    }
    Ok(command)
}

/// The results of a Claude transcript that succeeded.
fn successes(lines: &[Value]) -> impl Iterator<Item = &Value> {
    lines
        .iter()
        .filter(|l| l["type"] == "result" && l["subtype"] == "success")
}

/// A number as jq prints one: whole numbers without a fraction.
fn jq_number(value: &Value) -> String {
    match value.as_f64() {
        Some(n) => fsx::number(n),
        None => "null".into(),
    }
}

/// Saves what a run that exited with status returned: a review's findings.json, from its structured
/// output, or another job's answer.
pub(super) fn finish(_: &Start, job: &Job, status: i32) -> Result<Ended> {
    match *job {
        Job::Review { run, .. } => {
            let lines = stream(&run.join("transcript.jsonl"));
            let outputs: Vec<String> = successes(&lines)
                .filter(|l| !l["structured_output"].is_null())
                .map(|l| l["structured_output"].to_string() + "\n")
                .collect();
            if outputs.is_empty() {
                let _ = fs::remove_file(run.join("findings.json"));
            } else {
                fs::write(run.join("findings.json"), outputs.concat())?;
            }
            log_cost(run);
            Ok(Ended::Exited(status))
        }
        Job::Judge { answer, prefix, .. } => {
            let lines = stream(&with_suffix(prefix, ".transcript.jsonl"));
            let outputs: Vec<String> = successes(&lines)
                .filter(|l| !l["structured_output"].is_null())
                .map(|l| l["structured_output"].to_string() + "\n")
                .collect();
            if status == 0 {
                fs::write(answer, outputs.concat())?;
            }
            Ok(answered(status, !outputs.is_empty()))
        }
        Job::Ask { answer, prefix, .. }
        | Job::Read { answer, prefix, .. }
        | Job::Resolve { answer, prefix, .. } => {
            let lines = stream(&with_suffix(prefix, ".transcript.jsonl"));
            let outputs: Vec<String> = successes(&lines)
                .filter_map(|l| l["result"].as_str().map(|r| r.to_string() + "\n"))
                .collect();
            if status == 0 {
                fs::write(answer, outputs.concat())?;
            }
            Ok(answered(status, !outputs.is_empty()))
        }
    }
}

/// Says what a review in run cost, a line for each result in its transcript: one for a run, one a
/// turn for a session.
pub(super) fn log_cost(run: &Path) {
    for l in stream(&run.join("transcript.jsonl"))
        .iter()
        .filter(|l| l["type"] == "result")
    {
        let minutes = l["duration_ms"].as_f64().map(|m| (m / 60000.0).floor());
        eprintln!(
            "whooper-review: ${} in {} minutes, {} turns",
            jq_number(&l["total_cost_usd"]),
            minutes.map(fsx::number).unwrap_or("null".into()),
            jq_number(&l["num_turns"])
        );
    }
}

/// The session_id of the init line of an ask's transcript. None when --resume named a session the
/// CLI no longer has: Claude then prints only an error result (seen on 2026-12-01).
pub(super) fn session(prefix: &Path) -> Option<String> {
    stream(&with_suffix(prefix, ".transcript.jsonl"))
        .into_iter()
        .find(|l| l["type"] == "system" && l["subtype"] == "init")
        .and_then(|l| l["session_id"].as_str().map(str::to_string))
}

/// Claude Code has no command that deletes a session, and deletes its sessions itself once they are
/// older than its cleanupPeriodDays setting, 30 days by default.
pub(super) fn forget(_: &str) {}

/// What one stream-json line says the run itself did, not a subagent it started. With partial
/// messages, Claude Code prints each content block of a message as its own assistant line once the
/// block ends, and a tool call's input only there in full; the text comes as stream events.
pub(super) fn events(line: &Value) -> Vec<Event> {
    if !line["parent_tool_use_id"].is_null() {
        return Vec::new();
    }
    if line["type"] == "assistant" {
        return line["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|call| call["type"] == "tool_use")
            .map(|call| Event::Tool {
                name: call["name"].as_str().unwrap_or_default().to_string(),
                input: call["input"].clone(),
            })
            .collect();
    }
    if line["type"] != "stream_event" {
        return Vec::new();
    }
    let event = &line["event"];
    match event["type"].as_str() {
        Some("message_start") => vec![Event::Message],
        Some("content_block_delta") if event["delta"]["type"] == "text_delta" => vec![Event::Text(
            event["delta"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        )],
        _ => Vec::new(),
    }
}

/// How the prompts name Claude Code's tools, limits, and way of returning the findings.
pub(super) fn wording() -> Vec<(&'static str, String)> {
    vec![
        ("shell", "Bash".into()),
        (
            "output_limit",
            "the transcript keeps only a 2 KB preview of an output over 30,000 characters".into(),
        ),
        ("probe_rule", String::new()),
        ("answer", ANSWER.into()),
        // A review's Claude has Read but not Grep or Glob, which Claude Code 2.1.314 leaves out unless
        // --tools names them, so it searches a checkout with grep in its shell.
        ("file_tools", "Read, and `grep -rn` in Bash".into()),
        ("web_tools", "WebSearch and WebFetch".into()),
    ]
}
