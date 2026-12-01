//! The agents Whooper's jobs run on, Claude Code and Devin, and how each runs a review, a poll, and an
//! ask: the CLI's arguments, what it may do, and how its answer and transcript are kept.
//!
//! - A review starts in the PR's head worktree with no GitHub login and loads what a normal session
//!   there loads, with every Slack write denied by name, so the run can post nothing. It reads the
//!   other PRs of its stack as an ask does, with whooper ask-read and its read-only checkouts. Claude
//!   returns the findings as its structured output, checked against schemas/findings.json; Devin
//!   writes findings.json itself.
//! - A poll's prompt holds the ask channel's posts, so the run gets no tools: Slack text it reads cannot
//!   make it do anything.
//! - An ask runs as a review does, in a writable checkout of the PR's head and merge base that its
//!   conversation keeps (src/ask_workspace.rs), where it may build, test, and edit, but reads GitHub
//!   with the user's login, so every GitHub write, git push, and git remote change is denied by name
//!   (ASK_DENIED), git push also fails by its environment (ASK_GIT_PUSH), and the Slack writes are
//!   denied. It reads any PR's head from read-only checkouts with whooper ask-read (src/ask_trees.rs).
//! - A run that only reads a review's record, as whooper rewrite-places's, may read the record,
//!   read-only checkouts of any PR's head, any PR with gh's PR read commands and whooper ask-read, and
//!   the web, and writes nothing but its answer.
//! - A request's resolution may only run gh pr list, gh pr view, and gh search prs, which read GitHub
//!   with the user's login, and writes nothing but its answer.
//!
//! Each CLI runs in a session of its own (proc::spawn), so a time limit or a stop ends it with
//! everything it started. Devin Desktop sets ACP_BACKEND and WINDSURF_EXT_HOST_PID in its shells; the
//! CLI ignores its own login while ACP_BACKEND is set, and quits once the process
//! WINDSURF_EXT_HOST_PID names exits, so Devin runs without both. Each Devin session is deleted once
//! its transcript is saved, so runs don't fill Devin Desktop's session list.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use crate::proc::{self, Ended};

/// The Slack tools of Claude's Slack connector that write, which every run is denied.
const CLAUDE_SLACK_WRITES: &str = "mcp__claude_ai_Slack__slack_add_reaction mcp__claude_ai_Slack__slack_create_canvas mcp__claude_ai_Slack__slack_update_canvas mcp__claude_ai_Slack__slack_schedule_message mcp__claude_ai_Slack__slack_send_message_draft";
/// The gh commands a request's resolution may run, each of which only reads.
const GH_READS: [&str; 3] = ["gh pr list", "gh pr view", "gh search prs"];
/// The commands an ask's agent is denied, each by how it starts: gh's that write to GitHub, which it
/// reads with the user's login, gh api and gh auth, since whooper ask-read github makes the GET reads
/// and gh auth token prints the login, gh pr checkout, which fetches into the clone without its flock,
/// and git's that push or change a remote. The rules match the command's text, so a command that
/// reaches gh some other way, such as through sh -c, passes them; the run's environment makes git push
/// fail too (ASK_GIT_PUSH), and auto mode's classifier and the prompt are the other guards. A
/// denylist, as of gh 2.83: a gh command that writes and is not here needs adding.
pub const ASK_DENIED: [&str; 58] = [
    "gh pr comment",
    "gh pr review",
    "gh pr merge",
    "gh pr edit",
    "gh pr create",
    "gh pr close",
    "gh pr reopen",
    "gh pr ready",
    "gh pr lock",
    "gh pr unlock",
    "gh pr update-branch",
    "gh pr revert",
    "gh pr checkout",
    "gh issue create",
    "gh issue comment",
    "gh issue edit",
    "gh issue close",
    "gh issue reopen",
    "gh issue delete",
    "gh issue lock",
    "gh issue unlock",
    "gh issue pin",
    "gh issue unpin",
    "gh issue transfer",
    "gh issue develop",
    "gh release create",
    "gh release edit",
    "gh release delete",
    "gh release upload",
    "gh repo create",
    "gh repo edit",
    "gh repo delete",
    "gh repo fork",
    "gh repo rename",
    "gh repo archive",
    "gh repo unarchive",
    "gh repo sync",
    "gh repo deploy-key",
    "gh run rerun",
    "gh run cancel",
    "gh run delete",
    "gh workflow run",
    "gh workflow enable",
    "gh workflow disable",
    "gh api",
    "gh auth",
    "gh gist",
    "gh label",
    "gh secret",
    "gh variable",
    "gh cache",
    "gh project",
    "gh ruleset",
    "gh codespace",
    "gh ssh-key",
    "gh gpg-key",
    "git push",
    "git remote",
];

/// The commands an ask's agent runs by their short names (tools_path): whooper ask-read and whooper
/// ask-setup.
const ASK_TOOLS: [&str; 2] = ["ask-read", "ask-setup"];

/// The kinds of the files of a review's record and of its saved asks, by their names' endings, whose
/// edits an ask's Claude run is denied.
const RECORD_KINDS: [&str; 6] = ["json", "md", "patch", "jsonl", "log", "txt"];

/// Git settings an ask's agent runs with, as GIT_CONFIG_COUNT and its pairs, which come after every
/// config file: each push URL that starts with https://, ssh://, or git@ becomes one git has no
/// helper for, so git push fails however the command is written, and fetches are unchanged.
const ASK_GIT_PUSH: [(&str, &str); 3] = [
    ("url.whooper-asks-do-not-push://.pushInsteadOf", "https://"),
    ("url.whooper-asks-do-not-push://.pushInsteadOf", "ssh://"),
    ("url.whooper-asks-do-not-push://.pushInsteadOf", "git@"),
];

/// The environment an ask's agent adds to its own: ASK_GIT_PUSH.
pub fn ask_git_env() -> Vec<(String, String)> {
    let mut env = vec![(
        "GIT_CONFIG_COUNT".to_string(),
        ASK_GIT_PUSH.len().to_string(),
    )];
    for (i, (key, value)) in ASK_GIT_PUSH.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{i}"), value.to_string()));
    }
    env
}

/// The gh commands a Read run may run, each of which only reads a PR; whooper ask-read makes its other
/// reads (src/ask_read.rs).
const GH_ASK_READS: [&str; 4] = ["gh pr view", "gh pr diff", "gh pr list", "gh pr checks"];
/// Every tool of the two Slack servers Devin can load.
const DEVIN_SLACK: [&str; 2] = ["mcp__slack-remote__*", "mcp__slack__*"];

/// What a job runs, with its files.
pub enum Job<'a> {
    /// A review: the prompt file, the run directory, the merge base's worktree, and the review's work
    /// folder, which goes with its lock, where its ask-read script goes; it starts in the head's
    /// worktree.
    Review {
        prompt: &'a Path,
        run: &'a Path,
        base: &'a Path,
        work: &'a Path,
    },
    /// A poll's judgment: the prompt file, the answer file, and the prefix of its record files.
    Poll {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
    },
    /// A request's resolution: which PRs a description names, read with gh's read-only PR commands:
    /// the prompt file, the answer file, and the prefix of its record files.
    Resolve {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
    },
    /// An ask: the prompt file, the answer file, the prefix of its record files, the review's run
    /// directory, and the checkout folder it works in, when it has one (src/ask_workspace.rs).
    Ask {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
        run: &'a Path,
        workspace: Option<&'a Path>,
    },
    /// A run that only reads a review's record, as whooper rewrite-places's: the prompt file, the
    /// answer file, the prefix of its record files, and the review's run directory. It may read what an
    /// ask read before asks got a workspace, and writes nothing but its answer.
    Read {
        prompt: &'a Path,
        answer: &'a Path,
        prefix: &'a Path,
        run: &'a Path,
    },
}

fn with_suffix(prefix: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", prefix.display()))
}

fn file(path: &Path) -> Result<fs::File> {
    Ok(fs::File::create(path)?)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The JSON lines of a stream-json transcript.
fn stream(path: &Path) -> Vec<Value> {
    crate::diff::json_lines(&fsx::read_text(path).unwrap_or_default())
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

/// The user's Devin config, ~/.config/devin/config.json, as an object, with changes.
fn devin_config(allow_none: bool, deny: &[&str]) -> Value {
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

/// Deletes the Devin session a transcript names.
fn devin_rm(transcript: &Path) {
    if let Some(id) = fsx::read_object(transcript)
        .as_ref()
        .and_then(|t| fsx::str_of(t, "session_id").map(str::to_string))
    {
        let _ = devin_command()
            .args(["rm", &id, "--force"])
            .stdout(Stdio::null())
            .status();
    }
}

fn devin_command() -> Command {
    let mut command = Command::new("devin");
    command
        .env_remove("ACP_BACKEND")
        .env_remove("WINDSURF_EXT_HOST_PID");
    command
}

/// Writes a script in folder/bin for each of tools, such as ask-read, that runs whooper <tool>, and
/// returns a PATH with that bin first and then env's PATH, or this process's when env sets none, so an
/// agent's command is the short `ask-read ...` its allow rule matches: an ask's agent that wrote
/// `W=<path>; $W ask-read ...` instead was denied, since a rule matches the command's text, not what a
/// variable expands to. A review's programs get GH_TOKEN=disabled (review::sealed), which would fail
/// ask-read's reads, so the script drops that value and ask-read reads GitHub with the user's gh login,
/// through only its reads.
fn tools_path(
    folder: &Path,
    env: &[(String, String)],
    tools: &[&str],
) -> Result<std::ffi::OsString> {
    let bin = folder.join("bin");
    fs::create_dir_all(&bin)?;
    let quoted = fsx::me()?.display().to_string().replace('\'', "'\\''");
    for tool in tools {
        fs::write(
            bin.join(tool),
            format!(
                "#!/bin/sh\nif [ \"$GH_TOKEN\" = disabled ]; then unset GH_TOKEN; fi\nexec '{quoted}' {tool} \"$@\"\n"
            ),
        )?;
        fs::set_permissions(
            bin.join(tool),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
    }
    let path = match env.iter().rev().find(|(key, _)| key == "PATH") {
        Some((_, value)) => value.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    };
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&path));
    Ok(std::env::join_paths(paths)?)
}

/// Runs job on agent within limit, in folder, with env added to the environment, and returns how the
/// run ended: its exit code, which fails when the run left no answer, or that it passed its limit or a
/// signal stopped this command, which leave the run's files as they are.
pub fn run(
    whooper: &Whooper,
    agent: &str,
    job: &Job,
    limit: Duration,
    folder: Option<&Path>,
    env: &[(String, String)],
) -> Result<Ended> {
    // Polls, resolutions, and Read runs start in an empty folder of their own, and asks keep their
    // tools there, deleted when this returns. A review starts in its head worktree and gets none: its
    // ask-read script goes in its work folder, which a review a SIGKILL cuts short leaves for the next
    // review of the PR to delete.
    let mut work: Option<tempfile::TempDir> = None;
    // The PATH of a run that runs ask-read by its short name (tools_path), set after env, which may
    // set a PATH of its own, as a repo's setup script may for a review.
    let mut path = None;
    let schemas = config::root().join("schemas");
    let started = Instant::now();
    let mut command;
    match (agent, job) {
        (
            "claude",
            Job::Review {
                prompt,
                run,
                base,
                work: review_work,
            },
        ) => {
            path = Some(tools_path(review_work, env, &["ask-read"])?);
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            command = Command::new("claude");
            command
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args([
                    "--model",
                    &whooper.agent_required("claude", "review_model")?,
                ])
                .args(["--permission-mode", "auto", "--permission-prompts", "none"]);
            // With no [agents.claude] budget_usd, the run has no spending limit.
            if let Some(budget) = whooper.agent_setting("claude", "budget_usd") {
                command.args(["--max-budget-usd", &budget]);
            }
            // The run starts in the head's worktree, and may write there, in the run directory, and in
            // the merge base's worktree, outside the run directory (src/checkouts.rs). It reads other
            // PRs of the stack as an ask does: whooper ask-read, allowed by name, and the read-only
            // checkouts ask-read pr makes (src/ask_trees.rs).
            command
                .arg("--add-dir")
                .arg(run)
                .arg("--add-dir")
                .arg(base)
                .arg("--add-dir")
                .arg(&trees)
                .args([
                    "--allowedTools",
                    "Bash(ask-read *)",
                    &format!("Bash({} ask-read *)", fsx::me()?.display()),
                ])
                .args(["--disallowedTools", CLAUDE_SLACK_WRITES])
                .arg("--json-schema")
                .arg(fs::read_to_string(schemas.join("findings.json"))?)
                .args([
                    "--no-session-persistence",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                ])
                .stdout(file(&run.join("transcript.jsonl"))?)
                .stderr(file(&run.join("stderr.log"))?);
        }
        ("claude", Job::Poll { prompt, prefix, .. }) => {
            command = Command::new("claude");
            command
                .env("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args(["--model", &whooper.agent_required("claude", "poll_model")?])
                .args([
                    "--setting-sources",
                    "user",
                    "--strict-mcp-config",
                    "--tools",
                    "",
                    "--disable-slash-commands",
                    "--no-session-persistence",
                    "--json-schema",
                ])
                .arg(fs::read_to_string(schemas.join("slack-asks.json"))?)
                .args(["--output-format", "stream-json", "--verbose"])
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?);
        }
        (
            "claude",
            Job::Ask {
                prompt,
                prefix,
                run,
                workspace,
                ..
            },
        ) => {
            // Like a review: auto mode, with no permission prompts, approves what Claude Code's
            // classifier finds safe, including every tool, so the run can build, test, and edit in its
            // workspace, the folder an ask holds (src/ask_workspace.rs), where it starts. The deny rules
            // win over any allow rule: GitHub writes, which gh would make with the user's login, git
            // push and remote changes, edits of the review's record, and the Slack writes. Only project
            // settings load, the PR's own at its head, so no allow rule or hook of the user's settings,
            // such as a PermissionRequest hook, can approve what auto mode would not, and no MCP server
            // loads. The tools folder (tools_path) has .claude/skills, a link to the user's skills, which
            // load from it as an added folder's.
            let folder = work.insert(tempfile::tempdir()?).path();
            let skills = home().join(".claude/skills");
            fs::create_dir(folder.join(".claude"))?;
            std::os::unix::fs::symlink(&skills, folder.join(".claude/skills"))?;
            path = Some(tools_path(folder, env, &ASK_TOOLS)?);
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            let record = fs::canonicalize(run)?.display().to_string();
            let mut denied: Vec<String> = ASK_DENIED.map(|c| format!("Bash({c}*)")).to_vec();
            // The files of the review's record and of the saved asks, directly in the run directory
            // and in asks/, by their kinds. A rule for every file there, run/*, would match the folder
            // asks/ too, and Claude Code denies everything under a folder a rule matches, which would
            // deny the ask's scratch folder, asks/<n>.tmp/ (seen with Claude Code 2.1.314). Claude
            // Code writes an absolute path with two slashes before it.
            for folder in [record.clone(), format!("{record}/asks")] {
                denied.extend(RECORD_KINDS.map(|kind| format!("Edit(/{folder}/*.{kind})")));
            }
            denied.push(CLAUDE_SLACK_WRITES.into());
            command = Command::new("claude");
            command
                .current_dir(workspace.map_or(folder.to_path_buf(), |w| w.join("head")))
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args([
                    "--model",
                    &whooper.agent_required("claude", "review_model")?,
                ])
                .args([
                    "--setting-sources",
                    "project",
                    "--strict-mcp-config",
                    "--permission-mode",
                    "auto",
                    "--permission-prompts",
                    "none",
                    "--disallowedTools",
                ])
                .args(&denied)
                .arg("--add-dir")
                .arg(run)
                .arg(folder)
                .arg(&skills)
                .arg(&trees);
            if let Some(workspace) = workspace {
                command.arg(workspace);
            }
            // Partial messages put the answer in the transcript as it is written, which whooper ask
            // copies to asks/<n>.partial.md for the page.
            command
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
        (
            "claude",
            Job::Read {
                prompt,
                prefix,
                run,
                ..
            },
        ) => {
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
            let folder = work.insert(tempfile::tempdir()?).path();
            let skills = home().join(".claude/skills");
            fs::create_dir(folder.join(".claude"))?;
            std::os::unix::fs::symlink(&skills, folder.join(".claude/skills"))?;
            path = Some(tools_path(folder, env, &["ask-read"])?);
            let ask_read = format!("Bash({} ask-read *)", fsx::me()?.display());
            let trees = crate::ask_trees::dir();
            fs::create_dir_all(&trees)?;
            command = Command::new("claude");
            command
                .current_dir(folder)
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args([
                    "--model",
                    &whooper.agent_required("claude", "review_model")?,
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
                .args(["--disallowedTools", "Bash(git *)", CLAUDE_SLACK_WRITES])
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
        ("claude", Job::Resolve { prompt, prefix, .. }) => {
            // An empty folder, no MCP servers, and only the shell, which dontAsk limits to the gh commands
            // allowed by name, which only read. Project settings alone load, of which the empty folder
            // has none, so no allow rule of the user's settings approves another command, as the Devin
            // branch below clears the user's allow.
            let folder = work.insert(tempfile::tempdir()?).path();
            command = Command::new("claude");
            command
                .current_dir(folder)
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .arg("-p")
                .arg(fs::read_to_string(prompt)?)
                .args([
                    "--model",
                    &whooper.agent_required("claude", "review_model")?,
                ])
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
                    CLAUDE_SLACK_WRITES,
                    "--no-session-persistence",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                ])
                .stdout(file(&with_suffix(prefix, ".transcript.jsonl"))?)
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        ("devin", Job::Resolve { prompt, prefix, .. }) => {
            // None of the user's allow rules, only gh's read-only PR commands, and every Slack tool denied;
            // anything else needs an approval nobody gives.
            let config = with_suffix(prefix, ".devin-config.json");
            let mut settings = devin_config(true, &DEVIN_SLACK);
            settings["permissions"]["allow"] = json!(GH_READS.map(|c| format!("Exec({c})")));
            fsx::write_file(&config, &fsx::pretty(&settings), false)?;
            let text = format!(
                "{}\nWrite your answer to answer.md in the working directory with your file-writing tool. Write no other file.\n",
                fs::read_to_string(prompt)?
            );
            let folder = work.insert(tempfile::tempdir()?).path();
            fs::write(folder.join("prompt.md"), text)?;
            command = devin_command();
            command
                .current_dir(folder)
                .args(["-p", "--prompt-file", "prompt.md", "--config"])
                .arg(&config)
                .args(["--model", &whooper.agent_required("devin", "review_model")?])
                .args([
                    "--permission-mode",
                    "accept-edits",
                    "--respect-workspace-trust",
                    "false",
                    "--export",
                ])
                .arg(with_suffix(prefix, ".transcript.json"))
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        (
            "devin",
            Job::Review {
                prompt,
                run,
                work: review_work,
                ..
            },
        ) => {
            // Deny rules hold in dangerous mode, which approves every other call, ask-read among them;
            // its allow rule says so for a mode that asks. The config goes in the run directory because
            // the CLI rewrites the file it is given.
            let config = run.join("devin-config.json");
            let mut settings = devin_config(false, &DEVIN_SLACK);
            let mut allowed = settings["permissions"]["allow"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            allowed.push(json!("Exec(ask-read)"));
            settings["permissions"]["allow"] = Value::Array(allowed);
            fsx::write_file(&config, &fsx::pretty(&settings), false)?;
            path = Some(tools_path(review_work, env, &["ask-read"])?);
            command = devin_command();
            command
                .args(["-p", "--prompt-file"])
                .arg(prompt)
                .arg("--config")
                .arg(&config)
                .args(["--model", &whooper.agent_required("devin", "review_model")?])
                .args([
                    "--permission-mode",
                    "dangerous",
                    "--respect-workspace-trust",
                    "false",
                    "--export",
                ])
                .arg(run.join("transcript.json"))
                .stdout(file(&run.join("stdout.log"))?)
                .stderr(file(&run.join("stderr.log"))?);
        }
        ("devin", Job::Poll { prompt, prefix, .. }) => {
            // accept-edits lets it write files in its empty folder only, and anything else needs an
            // approval nobody gives.
            let text = format!(
                "{}\nWrite your answer to answer.json in the working directory with your file-writing tool, and nothing else. This run rejects shell commands, so write out the whole JSON yourself instead of generating it with a script. It must be JSON that fits this JSON Schema:\n\n{}",
                fs::read_to_string(prompt)?,
                fs::read_to_string(schemas.join("slack-asks.json"))?
            );
            let folder = work.insert(tempfile::tempdir()?).path();
            fs::write(folder.join("prompt.md"), text)?;
            command = devin_command();
            command
                .current_dir(folder)
                .args(["-p", "--prompt-file", "prompt.md"])
                .args(["--model", &whooper.agent_required("devin", "poll_model")?])
                .args([
                    "--permission-mode",
                    "accept-edits",
                    "--respect-workspace-trust",
                    "false",
                    "--export",
                ])
                .arg(with_suffix(prefix, ".transcript.json"))
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        (
            "devin",
            Job::Ask {
                prompt,
                prefix,
                workspace,
                ..
            },
        ) => {
            // Like a review: dangerous mode approves every call but those the deny rules name, which hold
            // in it: GitHub writes, which gh would make with the user's login, git push and remote
            // changes, and every Slack tool. It starts in its workspace (src/ask_workspace.rs) and writes
            // its answer in its own folder, outside the PR's code.
            let config = with_suffix(prefix, ".devin-config.json");
            let deny: Vec<String> = ASK_DENIED
                .map(|c| format!("Exec({c})"))
                .into_iter()
                .chain(DEVIN_SLACK.map(String::from))
                .collect();
            let deny: Vec<&str> = deny.iter().map(String::as_str).collect();
            fsx::write_file(&config, &fsx::pretty(&devin_config(false, &deny)), false)?;
            let folder = work.insert(tempfile::tempdir()?).path();
            let text = format!(
                "{}\nWrite your answer to {} with your file-writing tool.\n",
                fs::read_to_string(prompt)?,
                folder.join("answer.md").display()
            );
            fs::write(folder.join("prompt.md"), text)?;
            path = Some(tools_path(folder, env, &ASK_TOOLS)?);
            command = devin_command();
            command
                .current_dir(workspace.map_or(folder.to_path_buf(), |w| w.join("head")))
                .arg("-p")
                .arg("--prompt-file")
                .arg(folder.join("prompt.md"))
                .arg("--config")
                .arg(&config)
                .args(["--model", &whooper.agent_required("devin", "review_model")?])
                .args([
                    "--permission-mode",
                    "dangerous",
                    "--respect-workspace-trust",
                    "false",
                    "--export",
                ])
                .arg(with_suffix(prefix, ".transcript.json"))
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        ("devin", Job::Read { prompt, prefix, .. }) => {
            // None of the user's allow rules, any of which could approve a command or a write outside
            // its folder; only gh's PR read commands, whooper ask-read, and web fetches allowed; and git,
            // as for Claude, and every Slack tool denied. Anything else needs an approval nobody gives.
            let config = with_suffix(prefix, ".devin-config.json");
            let deny: Vec<&str> = std::iter::once("Exec(git)").chain(DEVIN_SLACK).collect();
            let mut settings = devin_config(true, &deny);
            let mut allowed: Vec<String> = GH_ASK_READS.map(|c| format!("Exec({c})")).to_vec();
            allowed.push(format!("Exec({} ask-read)", fsx::me()?.display()));
            allowed.push("Fetch(https://*/*)".into());
            settings["permissions"]["allow"] = json!(allowed);
            fsx::write_file(&config, &fsx::pretty(&settings), false)?;
            let text = format!(
                "{}\nThis run allows only the commands above: read files with your file-reading and search tools, and write your answer to answer.md in the working directory with your file-writing tool. Write no other file.\n",
                fs::read_to_string(prompt)?
            );
            let folder = work.insert(tempfile::tempdir()?).path();
            fs::write(folder.join("prompt.md"), text)?;
            command = devin_command();
            command
                .current_dir(folder)
                .args(["-p", "--prompt-file", "prompt.md", "--config"])
                .arg(&config)
                .args(["--model", &whooper.agent_required("devin", "review_model")?])
                .args([
                    "--permission-mode",
                    "accept-edits",
                    "--respect-workspace-trust",
                    "false",
                    "--export",
                ])
                .arg(with_suffix(prefix, ".transcript.json"))
                .stdout(Stdio::null())
                .stderr(file(&with_suffix(prefix, ".stderr.log"))?);
        }
        (other, _) => crate::fail!("whooper: no agent {other}"),
    }
    if let Some(folder) = folder {
        command.current_dir(folder);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command.stdin(Stdio::null());
    let mut child = match proc::spawn(&mut command) {
        Ok(child) => child,
        Err(e) => {
            eprintln!("whooper: could not start {agent}: {e}");
            return Ok(Ended::Exited(127));
        }
    };
    let ended = proc::wait(&mut child, Some(limit));
    let Ended::Exited(status) = ended else {
        return Ok(ended);
    };
    let answer_or = |ok: bool| {
        Ok(Ended::Exited(if status != 0 {
            status
        } else if ok {
            0
        } else {
            1
        }))
    };
    match (agent, job) {
        ("claude", Job::Review { run, .. }) => {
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
            for l in lines.iter().filter(|l| l["type"] == "result") {
                let minutes = l["duration_ms"].as_f64().map(|m| (m / 60000.0).floor());
                eprintln!(
                    "whooper-review: ${} in {} minutes, {} turns",
                    jq_number(&l["total_cost_usd"]),
                    minutes.map(fsx::number).unwrap_or("null".into()),
                    jq_number(&l["num_turns"])
                );
            }
            Ok(Ended::Exited(status))
        }
        ("claude", Job::Poll { answer, prefix, .. }) => {
            let lines = stream(&with_suffix(prefix, ".transcript.jsonl"));
            let outputs: Vec<String> = successes(&lines)
                .filter(|l| !l["structured_output"].is_null())
                .map(|l| l["structured_output"].to_string() + "\n")
                .collect();
            if status == 0 {
                fs::write(answer, outputs.concat())?;
            }
            answer_or(!outputs.is_empty())
        }
        ("claude", Job::Ask { answer, prefix, .. })
        | ("claude", Job::Read { answer, prefix, .. })
        | ("claude", Job::Resolve { answer, prefix, .. }) => {
            let lines = stream(&with_suffix(prefix, ".transcript.jsonl"));
            let outputs: Vec<String> = successes(&lines)
                .filter_map(|l| l["result"].as_str().map(|r| r.to_string() + "\n"))
                .collect();
            if status == 0 {
                fs::write(answer, outputs.concat())?;
            }
            answer_or(!outputs.is_empty())
        }
        ("devin", Job::Review { run, .. }) => {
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
                    started.elapsed().as_secs() / 60,
                    turns.len()
                );
            }
            if transcript.exists() {
                devin_rm(&transcript);
            }
            Ok(Ended::Exited(status))
        }
        ("devin", Job::Poll { answer, prefix, .. })
        | ("devin", Job::Ask { answer, prefix, .. })
        | ("devin", Job::Read { answer, prefix, .. })
        | ("devin", Job::Resolve { answer, prefix, .. }) => {
            devin_rm(&with_suffix(prefix, ".transcript.json"));
            if status != 0 {
                return Ok(Ended::Exited(status));
            }
            let name = if matches!(job, Job::Poll { .. }) {
                "answer.json"
            } else {
                "answer.md"
            };
            answer_or(
                work.as_ref()
                    .is_some_and(|work| fs::rename(work.path().join(name), answer).is_ok()),
            )
        }
        _ => unreachable!(),
    }
}
