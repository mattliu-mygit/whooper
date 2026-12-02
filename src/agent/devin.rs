//! Devin (`devin -p`): each job's arguments and permissions, its exported transcript, and its sessions.
//!
//! Devin writes its answer as a file in the folder it starts in, and findings.json itself for a review;
//! its transcript, exported once the run ends, has no answer to show as it is written. Devin Desktop
//! sets ACP_BACKEND and WINDSURF_EXT_HOST_PID in its shells; the CLI ignores its own login while
//! ACP_BACKEND is set, and quits once the process WINDSURF_EXT_HOST_PID names exits, so Devin runs
//! without both. Each Devin session is deleted once its transcript is saved, so runs don't fill Devin
//! Desktop's session list, but for an ask's (see super::forget_session).

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::{
    ASK_TOOLS, Event, GH_ASK_READS, GH_READS, Job, Start, answered, file, home, tools_path,
    with_suffix,
};
use crate::fsx::{self, Result};
use crate::proc::Ended;

/// Every tool of the two Slack servers Devin can load.
const SLACK: [&str; 2] = ["mcp__slack-remote__*", "mcp__slack__*"];

/// The user's Devin config, ~/.config/devin/config.json, as an object, with changes.
fn config(allow_none: bool, deny: &[&str]) -> Value {
    let user = fsx::read_json(&home().join(".config/devin/config.json"));
    let mut config = match user {
        Some(Value::Object(map)) => Value::Object(map),
        _ => json!({}),
    };
    let permissions = config
        .as_object_mut()
        .unwrap()
        .entry("permissions")
        .or_insert_with(|| json!({}));
    if !permissions.is_object() {
        *permissions = json!({});
    }
    if allow_none {
        permissions["allow"] = json!([]);
    }
    let mut denied = permissions
        .get("deny")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    denied.extend(deny.iter().map(|d| json!(d)));
    permissions["deny"] = Value::Array(denied);
    config
}

fn devin() -> Command {
    let mut command = Command::new("devin");
    command
        .env_remove("ACP_BACKEND")
        .env_remove("WINDSURF_EXT_HOST_PID");
    command
}

/// The arguments every run ends with: the permission mode, and the file its transcript is exported to.
fn mode(command: &mut Command, mode: &str, transcript: &Path) {
    command
        .args([
            "--permission-mode",
            mode,
            "--respect-workspace-trust",
            "false",
            "--export",
        ])
        .arg(transcript);
}

pub(super) fn command(s: &mut Start, job: &Job) -> Result<Command> {
    let model = |key: &str| s.whooper.agent_required("devin", key);
    let mut command = devin();
    match *job {
        Job::Resolve { prompt, prefix, .. } => {
            // None of the user's allow rules, only gh's read-only PR commands, and every Slack tool denied;
            // anything else needs an approval nobody gives.
            let config_file = with_suffix(prefix, ".devin-config.json");
            let mut settings = config(true, &SLACK);
            settings["permissions"]["allow"] = json!(GH_READS.map(|c| format!("Exec({c})")));
            fsx::write_file(&config_file, &fsx::pretty(&settings), false)?;
            let text = format!(
                "{}\nWrite your answer to answer.md in the working directory with your file-writing tool. Write no other file.\n",
                fs::read_to_string(prompt)?
            );
            let folder = s.empty_folder()?;
            fs::write(folder.join("prompt.md"), text)?;
            command
                .current_dir(&folder)
                .args(["-p", "--prompt-file", "prompt.md", "--config"])
                .arg(&config_file)
                .args(["--model", &model("review_model")?]);
            mode(
                &mut command,
                "accept-edits",
                &with_suffix(prefix, ".transcript.json"),
            );
            command
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        Job::Review {
            prompt,
            run,
            work: review_work,
            ..
        } => {
            // Deny rules hold in dangerous mode, which approves every other call, ask-read among them;
            // its allow rule says so for a mode that asks. The config goes in the run directory because
            // the CLI rewrites the file it is given.
            let config_file = run.join("devin-config.json");
            let mut settings = config(false, &SLACK);
            let mut allowed = settings["permissions"]["allow"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            allowed.push(json!("Exec(ask-read)"));
            settings["permissions"]["allow"] = Value::Array(allowed);
            fsx::write_file(&config_file, &fsx::pretty(&settings), false)?;
            s.path = Some(tools_path(review_work, s.env, &["ask-read"])?);
            command
                .args(["-p", "--prompt-file"])
                .arg(prompt)
                .arg("--config")
                .arg(&config_file)
                .args(["--model", &model("review_model")?]);
            mode(&mut command, "dangerous", &run.join("transcript.json"));
            command
                .stdout(file(&run.join("stdout.log"))?)
                .stderr(file(&run.join("stderr.log"))?);
        }
        Job::Poll { prompt, prefix, .. } => {
            // accept-edits lets it write files in its empty folder only, and anything else needs an
            // approval nobody gives.
            let text = format!(
                "{}\nWrite your answer to answer.json in the working directory with your file-writing tool, and nothing else. This run rejects shell commands, so write out the whole JSON yourself instead of generating it with a script. It must be JSON that fits this JSON Schema:\n\n{}",
                fs::read_to_string(prompt)?,
                fs::read_to_string(s.schemas.join("slack-asks.json"))?
            );
            let folder = s.empty_folder()?;
            fs::write(folder.join("prompt.md"), text)?;
            command
                .current_dir(&folder)
                .args(["-p", "--prompt-file", "prompt.md"])
                .args(["--model", &model("poll_model")?]);
            mode(
                &mut command,
                "accept-edits",
                &with_suffix(prefix, ".transcript.json"),
            );
            command
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        Job::Ask {
            prompt,
            prefix,
            workspace,
            resume,
            ..
        } => {
            // Full access, like the user's own session: dangerous mode approves every call, with the
            // user's config as it is. It starts in its workspace (src/ask_workspace.rs) and writes its
            // answer in its own folder, outside the PR's code. The config goes beside the ask's record
            // because the CLI rewrites the file it is given.
            let config_file = with_suffix(prefix, ".devin-config.json");
            fsx::write_file(&config_file, &fsx::pretty(&config(false, &[])), false)?;
            let folder = s.empty_folder()?;
            let text = format!(
                "{}\nWrite your answer to {} with your file-writing tool.\n",
                fs::read_to_string(prompt)?,
                folder.join("answer.md").display()
            );
            fs::write(folder.join("prompt.md"), text)?;
            s.path = Some(tools_path(&folder, s.env, &ASK_TOOLS)?);
            command
                .current_dir(workspace.map_or(folder.clone(), |w| w.join("head")))
                .arg("-p")
                .arg("--prompt-file")
                .arg(folder.join("prompt.md"))
                .arg("--config")
                .arg(&config_file)
                // With --resume, --model switches the resumed session to this model.
                .args(["--model", &s.whooper.ask_model("devin")?]);
            mode(
                &mut command,
                "dangerous",
                &with_suffix(prefix, ".transcript.json"),
            );
            command
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
            // The session stays, for the conversation's next ask, as Claude's does.
            if let Some(id) = resume {
                command.args(["--resume", id]);
            }
        }
        Job::Read { prompt, prefix, .. } => {
            // None of the user's allow rules, any of which could approve a command or a write outside
            // its folder; only gh's PR read commands, whooper ask-read, and web fetches allowed; and git,
            // as for Claude, and every Slack tool denied. Anything else needs an approval nobody gives.
            let config_file = with_suffix(prefix, ".devin-config.json");
            let deny: Vec<&str> = std::iter::once("Exec(git)").chain(SLACK).collect();
            let mut settings = config(true, &deny);
            let mut allowed: Vec<String> = GH_ASK_READS.map(|c| format!("Exec({c})")).to_vec();
            allowed.push(format!("Exec({} ask-read)", fsx::me()?.display()));
            allowed.push("Fetch(https://*/*)".into());
            settings["permissions"]["allow"] = json!(allowed);
            fsx::write_file(&config_file, &fsx::pretty(&settings), false)?;
            let text = format!(
                "{}\nThis run allows only the commands above: read files with your file-reading and search tools, and write your answer to answer.md in the working directory with your file-writing tool. Write no other file.\n",
                fs::read_to_string(prompt)?
            );
            let folder = s.empty_folder()?;
            fs::write(folder.join("prompt.md"), text)?;
            command
                .current_dir(&folder)
                .args(["-p", "--prompt-file", "prompt.md", "--config"])
                .arg(&config_file)
                .args(["--model", &model("review_model")?]);
            mode(
                &mut command,
                "accept-edits",
                &with_suffix(prefix, ".transcript.json"),
            );
            command
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
    }
    Ok(command)
}

/// The session_id a Devin transcript names.
fn transcript_session(transcript: &Path) -> Option<String> {
    fsx::read_object(transcript)
        .as_ref()
        .and_then(|t| fsx::str_of(t, "session_id").map(str::to_string))
}

/// Deletes the Devin session a transcript names.
fn rm(transcript: &Path) {
    if let Some(id) = transcript_session(transcript) {
        forget(&id);
    }
}

/// Logs a review's cost and deletes its session, or moves another job's answer file to its answer.
pub(super) fn finish(s: &Start, job: &Job, status: i32) -> Result<Ended> {
    match *job {
        Job::Review { run, .. } => {
            let transcript = run.join("transcript.json");
            if let Some(t) = fsx::read_json(&transcript) {
                let turns: Vec<&Value> = t["steps"]
                    .as_array()
                    .map(|s| s.iter().filter(|s| s["source"] == "agent").collect())
                    .unwrap_or_default();
                let acu: f64 = turns
                    .iter()
                    .map(|s| s["extra"]["committed_acu_cost"].as_f64().unwrap_or(0.0))
                    .sum();
                eprintln!(
                    "whooper-review: {} ACU in {} minutes, {} turns",
                    fsx::number((acu * 1000.0).round() / 1000.0),
                    s.started.elapsed().as_secs() / 60,
                    turns.len()
                );
            }
            if transcript.exists() {
                rm(&transcript);
            }
            Ok(Ended::Exited(status))
        }
        Job::Poll { answer, prefix, .. }
        | Job::Ask { answer, prefix, .. }
        | Job::Read { answer, prefix, .. }
        | Job::Resolve { answer, prefix, .. } => {
            // An ask's session stays for its conversation's next ask; src/ask_workspace.rs deletes it
            // once the conversation lets its folder go.
            if !matches!(job, Job::Ask { .. }) {
                rm(&with_suffix(prefix, ".transcript.json"));
            }
            if status != 0 {
                return Ok(Ended::Exited(status));
            }
            let name = if matches!(job, Job::Poll { .. }) {
                "answer.json"
            } else {
                "answer.md"
            };
            Ok(answered(
                status,
                s.work
                    .as_ref()
                    .is_some_and(|work| fs::rename(work.path().join(name), answer).is_ok()),
            ))
        }
    }
}

/// The session_id of an ask's exported transcript. None when --resume named a session the CLI no
/// longer has: Devin then exits before it exports anything (seen on 2026-12-01).
pub(super) fn session(prefix: &Path) -> Option<String> {
    transcript_session(&with_suffix(prefix, ".transcript.json"))
}

pub(super) fn forget(id: &str) {
    let _ = devin()
        .args(["rm", id, "--force"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Devin's transcript is exported only once the run ends, so it shows nothing as the run goes.
pub(super) fn events(_: &Value) -> Vec<Event> {
    Vec::new()
}

/// How the prompts name Devin's tools, limits, and way of returning the findings.
pub(super) fn wording(findings: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("shell", "exec".into()),
        ("skill_tool", "the skill tool".into()),
        ("output_limit", "exec shows only the start and end of a long output and saves the rest to a file".into()),
        ("probe_rule", " Pass `timeout: 280000`, exec's longest, on every probe's exec call, so the probe finishes inside that call: a call that exec moves to the background does not count.".into()),
        ("answer", format!("Then write the findings to `findings.json` in the run directory, as JSON that fits the JSON Schema in `{}`. A file that does not fit fails the run.", findings.display())),
        ("file_tools", "your file-reading and search tools".into()),
        ("web_tools", "your web fetch tool".into()),
    ]
}
