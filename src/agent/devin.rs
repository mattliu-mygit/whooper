//! Devin: each job's arguments and permissions, its transcript, and its sessions.
//!
//! An ask runs on Devin's ACP server (`devin acp`, the Agent Client Protocol: JSON-RPC lines over
//! stdin and stdout), whose messages say what the agent does as it goes, so the ask shows its steps
//! and its answer so far (converse). A review on this Mac runs there too, as an eevee session
//! (super::session), so its activity shows its tool calls as it runs. Every other job, and a review on
//! a provider, runs `devin -p`, which writes its answer as a file in the folder it starts in, and
//! findings.json itself for a review; its transcript, exported once the run ends, has no answer to
//! show as it is written. A review and a poll run through eevee (super::once), which writes the prompt
//! and the config in a folder of the run's own and deletes the session once the run ends, but with
//! `keep`. Devin Desktop sets ACP_BACKEND and
//! WINDSURF_EXT_HOST_PID in its shells; the CLI ignores its own login while ACP_BACKEND is set, and
//! quits once the process WINDSURF_EXT_HOST_PID names exits, so Devin runs without both.
//!
//! Devin keeps every session in one store, $XDG_DATA_HOME/devin/cli/sessions.db, which Devin Desktop
//! lists; DEVIN_SESSIONS_DIR moves only that store, to <dir>/cli/sessions.db, keeping the login, the
//! plugins, and the logs where they are. [agents.devin] sessions says where Whooper's runs keep theirs
//! (Sessions): by default in a store of Whooper's own, <state>/devin-sessions, so they stay out of
//! Desktop's list. Each session is deleted once its transcript is saved, but for an ask's, which its
//! conversation's next ask resumes (see super::forget_session). whooper clean --devin-sessions deletes
//! the sessions Whooper left in the user's store (devin_clean.rs).

use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use eevee::spec::{DevinOptions, Level, Profile, Settings};

use super::once::Once;
use super::{
    ASK_TOOLS, Event, GH_ASK_READS, GH_READS, Job, Start, answered, file, home, tools_path,
    with_suffix,
};
use crate::config::Whooper;
use crate::fsx::{self, Result};
use crate::proc::{self, Ended};
use eevee_os::spawn::Spawn;

/// What `devin -p` prints on its error output as it exits 1 once it gave up reaching the model, as
/// Devin 3000.11.234 did after 49 minutes without a connection: "Error: Agent error: Connection error,
/// send a message to continue retrying".
pub(crate) const GAVE_UP: &str = "send a message to continue retrying";

/// Every tool of the two Slack servers Devin can load.
const SLACK: [&str; 2] = ["mcp__slack-remote__*", "mcp__slack__*"];

/// The commands a Devin review at auto runs without asking, unless [agents.devin]
/// review_allow_replace drops them, in Devin's permission syntax: `Exec(<prefix>)` allows each
/// command that starts with the prefix's words. README.md (Choosing the AI) lists them with why each
/// group is safe to allow. Devin parses the shell line: a chain or pipe runs only if each of its
/// commands is allowed, and a redirect, a `$(...)`, a `VAR=x` before the command, or a path such
/// as /bin/cat still asks (seen with Devin 3000.11.234 on 2026-12-22); but it doesn't read the
/// arguments, so no command here may write or run another through an option, as `find
/// -exec`, `sed -n 'w <file>'`, `sort -o`, `rg --pre`, `git diff --output`, `git grep -O`, and
/// `git branch -a -m` do (tests::NEVER). Nor may one run the checkout's code: smart mode writes in
/// its workspace, the head's checkout, without judging (seen 2026-12-22), so a build or test, which
/// would run what the agent just wrote, goes to smart mode. Nor `gh`, which only PATH makes
/// Whooper's; a review doesn't call it. Network tools, installs, git writes, and writes outside the
/// review's folders still ask.
pub const REVIEW_ALLOW: [&str; 16] = [
    // Reading and searching.
    "Exec(cat)",
    "Exec(head)",
    "Exec(tail)",
    "Exec(grep)",
    "Exec(ls)",
    "Exec(wc)",
    "Exec(jq)",
    "Exec(diff)",
    "Exec(stat)",
    "Exec(pwd)",
    // git's reads that take no option to write a file, run a command, or change a ref. They run a
    // command only from a git config, which REVIEW_REJECT keeps the agent from writing.
    "Exec(git status)",
    "Exec(git blame)",
    "Exec(git rev-parse)",
    "Exec(git ls-files)",
    "Exec(git merge-base)",
    "Exec(git cat-file)",
];

/// What a Devin review at auto is refused to write, through eevee's reject hook, in any folder:
/// a `.git` file or folder, or anything in one. A `.git` it wrote in its checkout, a file that
/// points git at a config of its own or a folder that holds one, would make the git reads it runs
/// without asking run that config's commands (`core.fsmonitor`, hooks, filters).
const REVIEW_REJECT: &str = "Write(/**/.git)";

/// The rules a Devin review at level allows without asking, added to the user's own: `ask-read`,
/// Whooper's reader of the stack's other PRs, at every level; and at auto (smart mode), whose calls
/// smart mode won't run on its own wait on the user, REVIEW_ALLOW, writes in the head's checkout
/// and the run folder (its findings, notes, and TMPDIR), and reads of those, the merge base's
/// checkout, the asks' checkouts that ask-read pr fetches, and Whooper's schemas, unless
/// [agents.devin] review_allow_replace drops them; then the rules [agents.devin] review_allow adds.
/// At ask the user chose to be asked, and at full nothing asks.
fn review_allow(
    whooper: &Whooper,
    level: Level,
    head: &Path,
    run: &Path,
    read: &[&Path],
) -> Vec<String> {
    let mut allow = vec!["Exec(ask-read)".to_string()];
    if level != Level::Auto {
        return allow;
    }
    if !whooper.agent_flag("devin", "review_allow_replace") {
        allow.extend(REVIEW_ALLOW.map(String::from));
        for folder in [head, run] {
            allow.push(format!("Write({}/**)", folder.display()));
        }
        for folder in [head, run].iter().chain(read) {
            allow.push(format!("Read({}/**)", folder.display()));
        }
    }
    allow.extend(whooper.agent_list("devin", "review_allow"));
    allow
}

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

/// The hook of refuse_asking: Devin hands what it prints to the agent as the call's refusal.
const REFUSE_ASKING: &str = "echo 'This run allows only the commands its prompt names, so this call is refused. Skip it and continue.' >&2; exit 2";

/// Adds a `PermissionRequest` hook to the Devin config settings that refuses every call that would
/// wait for an approval, for a `devin -p` run no one answers: without it, Devin ends the run at the
/// first such call with no answer ("rejected a tool call that requires confirmation. Running in
/// non-interactive mode"), and with it the agent is told the call is refused and goes on (seen with
/// Devin 3000.11.234 on 2026-12-23). It only refuses, so the run may do no more than its rules allow.
/// A call a deny rule names still ends the run: Devin decides those before it asks.
fn refuse_asking(settings: &mut Value) -> Result<()> {
    let hooks = settings
        .as_object_mut()
        .expect("config returns an object")
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let Some(asks) = hooks
        .as_object_mut()
        .map(|hooks| {
            hooks
                .entry("PermissionRequest")
                .or_insert_with(|| json!([]))
        })
        .and_then(Value::as_array_mut)
    else {
        crate::fail!(
            "whooper: ~/.config/devin/config.json has hooks or hooks.PermissionRequest of the wrong kind, so Whooper can't add its own"
        );
    };
    asks.push(json!({"matcher": "", "hooks": [{"type": "command", "command": REFUSE_ASKING}]}));
    Ok(())
}

/// The variable that moves Devin's session store.
pub(super) const SESSIONS_DIR: &str = "DEVIN_SESSIONS_DIR";

/// Where Whooper's Devin runs keep their sessions, and whether Whooper deletes them once no run
/// needs them: [agents.devin] sessions, `separate` when left out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sessions {
    /// In Whooper's own store (store), which Devin Desktop does not list; deleted when done. A run
    /// stopped or past its limit before Devin exported its session leaves it there, since only the
    /// session an export names is deleted (finish, or eevee for a review or a poll), and nothing
    /// deletes those yet: about 20 of 440 reviews left one in the user's store by
    /// 2026-12-08, some 20 MB each. Sweep this store of sessions no conversation keeps once it holds
    /// more than a few GB.
    Separate,
    /// In the user's store, which Desktop lists, until done, as Whooper kept them before `separate`.
    Delete,
    /// In the user's store, never deleted, so each run can be opened in Desktop.
    Keep,
}

/// The values [agents.devin] sessions takes, which the config's check holds it to.
pub const SESSIONS: [&str; 3] = ["separate", "delete", "keep"];

fn sessions(whooper: &Whooper) -> Sessions {
    match whooper.agent_setting("devin", "sessions").as_deref() {
        Some("delete") => Sessions::Delete,
        Some("keep") => Sessions::Keep,
        _ => Sessions::Separate,
    }
}

/// Whether Whooper's runs keep their sessions in the user's store, with `delete` or `keep`.
pub(super) fn uses_user_store(whooper: &Whooper) -> bool {
    sessions(whooper) != Sessions::Separate
}

/// Whooper's own session store, which DEVIN_SESSIONS_DIR names to each of its runs with `separate`.
fn store(whooper: &Whooper) -> PathBuf {
    whooper.state.join("devin-sessions")
}

/// The variables Devin Desktop sets in its shells, which no devin Whooper runs gets (see the module's
/// comment).
pub(super) const DESKTOP_ENV: [&str; 2] = ["ACP_BACKEND", "WINDSURF_EXT_HOST_PID"];

/// The devin command, signed in as the user and with the user's session store.
pub(super) fn cli() -> Command {
    let mut command = Command::new("devin");
    for name in DESKTOP_ENV {
        command.env_remove(name);
    }
    command
}

/// The devin command a run of Whooper's starts, deletes its session with, or resumes it with: with
/// `separate`, on Whooper's own store, where every run of a conversation finds its session.
fn devin(whooper: &Whooper) -> Command {
    let mut command = cli();
    if sessions(whooper) == Sessions::Separate {
        command.env(SESSIONS_DIR, store(whooper));
    }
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

/// Where a run of Whooper's keeps its session, and whether it keeps it once it ends: with
/// `separate`, in Whooper's own store; else in the user's, which DEVIN_SESSIONS_DIR may move; and
/// only with `keep` does it stay.
fn session_store(whooper: &Whooper) -> (Option<PathBuf>, bool) {
    let dir = match sessions(whooper) {
        Sessions::Separate => Some(store(whooper)),
        Sessions::Delete | Sessions::Keep => std::env::var_os(SESSIONS_DIR)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    };
    (dir, sessions(whooper) == Sessions::Keep)
}

/// A review's, a judgment's, and an ask's `devin -p` run, as eevee runs it (super::once).
pub(super) fn once(s: &mut Start, job: &Job, folder: Option<&Path>) -> Result<Once> {
    let model = |key: &str| s.whooper.agent_required("devin", key);
    let (sessions_dir, keep_session) = session_store(s.whooper);
    match *job {
        Job::Review {
            prompt,
            run,
            base,
            work: review_work,
            place,
            ..
        } => {
            // [agents.devin] review_level: dangerous mode by default, which approves every call but
            // those the deny rules name (super::deny), its bypass mode on the ACP server; smart
            // mode, where a fast model runs the calls it judges safe; or ask, Devin's accept-edits
            // mode. On this Mac each runs on its ACP server (session.rs), where at auto and ask the
            // calls the mode won't run on its own wait on the review's page; on a provider, as
            // `devin -p`. Every Slack tool and the deny rules are denied, and ask-read allowed, at
            // each; at auto, the reads and writes a review routinely makes are allowed too
            // (review_allow), and writing a `.git` is rejected (REVIEW_REJECT). Since a denied call ends a `devin -p` run with no answer, the command
            // and path rules go to eevee's reject hook, which refuses the call and lets the run go
            // on, and the prompt names the rules. On a provider only the config's deny rules hold
            // (super::deny). The user's config is as it is otherwise.
            let model = model("review_model")?;
            let (level, allow_full_locally) = super::once::review_level(s.whooper, "devin");
            s.path = Some(tools_path(review_work, s.env, &["ask-read"])?);
            let workdir = super::once::workdir(folder)?;
            let trees = crate::ask_trees::dir();
            let allow = review_allow(s.whooper, level, &workdir, run, &[base, &trees, &s.schemas]);
            let on_provider = place.is_some();
            let mut rules = super::deny::devin(s.whooper, "review", on_provider);
            if level == Level::Auto {
                rules.reject.push(REVIEW_REJECT.to_string());
            }
            Ok(Once {
                agent: eevee::spec::Agent::Devin {
                    model: Some(model),
                    options: DevinOptions {
                        allow,
                        deny: SLACK
                            .map(String::from)
                            .into_iter()
                            .chain(rules.deny)
                            .collect(),
                        reject: rules.reject,
                        sessions_dir,
                        ..DevinOptions::default()
                    },
                },
                profile: Profile {
                    level,
                    settings: Settings::User,
                    folders: Vec::new(),
                    network: true,
                    web: true,
                    effort: None,
                    keep_session,
                },
                workdir,
                answer_schema: None,
                resume: None,
                allow_full_locally,
                prompt: fs::read_to_string(prompt)?
                    + &super::deny::note(s.whooper, "devin", "review", on_provider),
                raw: Some(run.join("stdout.log")),
                stderr: Some(run.join("stderr.log")),
                export: Some(run.join("transcript.json")),
            })
        }
        Job::Judge {
            prompt,
            prefix,
            schema,
            ..
        } => {
            // accept-edits in an empty folder, where it writes its answer, with none of the user's
            // allow rules, so anything else needs an approval nobody gives.
            let model = model("poll_model")?;
            let text = format!(
                "{}\nWrite your answer to answer.json in the working directory with your file-writing tool, and nothing else. This run rejects shell commands, so write out the whole JSON yourself instead of generating it with a script. It must be JSON that fits this JSON Schema:\n\n{}",
                fs::read_to_string(prompt)?,
                fs::read_to_string(schema)?
            );
            Ok(Once {
                agent: eevee::spec::Agent::Devin {
                    model: Some(model),
                    options: DevinOptions {
                        answer_file: Some("answer.json".into()),
                        sessions_dir,
                        ..DevinOptions::default()
                    },
                },
                profile: Profile {
                    level: Level::ReadOnly,
                    settings: Settings::User,
                    folders: Vec::new(),
                    network: false,
                    web: false,
                    effort: None,
                    keep_session,
                },
                workdir: s.empty_folder()?,
                answer_schema: None,
                resume: None,
                allow_full_locally: false,
                prompt: text,
                raw: None,
                stderr: Some(with_suffix(prefix, ".stderr.log")),
                export: Some(with_suffix(prefix, ".transcript.json")),
            })
        }
        Job::Ask {
            prompt,
            prefix,
            workspace,
            resume,
            fix,
            place,
            ..
        } => {
            // Like the user's own session, but in smart mode on the ACP server and for `devin -p`:
            // workspace edits run, a fast model runs any other call it judges safe, and the rest is
            // refused, since no one answers a prompt; the user's config is as it is. It starts in
            // its workspace (src/ask_workspace.rs). The ask runs on Devin's ACP server (converse,
            // with s.acp), which says what it does as it goes, its config beside the ask's record
            // because the CLI rewrites the file it is given. The `devin -p` run returned here, which
            // eevee runs, and which writes its answer as a file in its own folder, outside the PR's
            // code, runs only when the server does not start. Either keeps its session, for the
            // conversation's next ask, as Claude's does. A fix agent runs at [agents.devin]
            // fixes_level instead: at full, the default, or ask, as an eevee session on the ACP
            // server (session.rs), in bypass mode, or in accept-edits mode, whose permission requests
            // wait on the user, and answers with its last message, as on Whooper's own ACP client;
            // at every level it is denied every Slack tool and the deny rules (super::deny), which
            // its prompt names, the command and path rules by eevee's reject hook, also in the
            // config Whooper's own ACP client starts Devin with. On a provider a swarm agent runs at review_level and any other ask
            // at full, as `devin -p` with --resume rather than on the ACP server, denied what a
            // review is there (once::ask_level).
            let (level, allow_full_locally) =
                super::once::ask_level(s.whooper, "devin", fix.is_some(), place);
            let on_provider = place.is_some();
            let denied_as = match (fix, place) {
                (Some(_), _) => Some("fixes"),
                (None, Some(_)) => Some("review"),
                (None, None) => None,
            };
            let rules = denied_as.map_or_else(Default::default, |job| {
                super::deny::devin(s.whooper, job, on_provider)
            });
            let deny: Vec<String> = match denied_as {
                Some(_) => SLACK
                    .map(String::from)
                    .into_iter()
                    .chain(rules.deny)
                    .collect(),
                None => Vec::new(),
            };
            let reject = rules.reject;
            let config_file = with_suffix(prefix, ".devin-config.json");
            let denied: Vec<&str> = deny.iter().map(String::as_str).collect();
            let mut settings = config(false, &denied);
            // The hook's script beside the config, kept with the ask's record, so Devin's notice
            // of a rejected call names this file rather than holding the script.
            let script = with_suffix(prefix, ".devin-reject.pl");
            eevee::once::add_devin_reject(&mut settings, &reject, &script)?;
            eevee_os::fs::write_atomic(&config_file, fsx::pretty(&settings).as_bytes(), 0o600)?;
            let folder = s.empty_folder()?;
            let note = denied_as.map_or_else(String::new, |job| {
                super::deny::note(s.whooper, "devin", job, on_provider)
            });
            let asked = fs::read_to_string(prompt)? + &note;
            s.path = Some(tools_path(&folder, s.env, &ASK_TOOLS)?);
            let cwd = workspace.map_or(folder.clone(), |w| w.join("head"));
            let model = s.whooper.ask_model("devin")?;
            let answer = folder.join("answer.md");
            // A session an earlier ask ran with `devin -p` wrote its answers to a file.
            let in_text = format!(
                "{asked}\nGive your answer as the text of your last message, and write it to no file.\n"
            );
            let session = level != Level::Auto;
            if !session {
                s.acp = Some(Acp {
                    config: config_file,
                    model: model.clone(),
                    prompt: in_text.clone(),
                    resume: resume.map(str::to_string),
                    cwd: cwd.clone(),
                    transcript: with_suffix(prefix, ".transcript.jsonl"),
                    stderr: with_suffix(prefix, ".stderr.log"),
                    answer: answer.clone(),
                });
            }
            Ok(Once {
                // With --resume, --model switches the resumed session to this model.
                agent: eevee::spec::Agent::Devin {
                    model: Some(model),
                    options: DevinOptions {
                        answer_file: (!session).then(|| answer.clone()),
                        deny,
                        reject,
                        sessions_dir,
                        ..DevinOptions::default()
                    },
                },
                profile: Profile {
                    level,
                    settings: Settings::User,
                    folders: Vec::new(),
                    network: true,
                    web: true,
                    effort: None,
                    keep_session: true,
                },
                workdir: cwd,
                answer_schema: None,
                resume: resume.map(str::to_string),
                allow_full_locally,
                prompt: if session {
                    in_text
                } else {
                    format!(
                        "{asked}\nWrite your answer to {} with your file-writing tool.\n",
                        answer.display()
                    )
                },
                // A session's stream, which says what the agent does as it goes, as the ACP
                // server's transcript does.
                raw: session.then(|| with_suffix(prefix, ".transcript.jsonl")),
                stderr: Some(with_suffix(prefix, ".stderr.log")),
                export: Some(with_suffix(prefix, ".transcript.json")),
            })
        }
        _ => unreachable!("only a review, a judgment, and an ask run through eevee"),
    }
}

pub(super) fn command(s: &mut Start, job: &Job) -> Result<Command> {
    let model = |key: &str| s.whooper.agent_required("devin", key);
    let mut command = devin(s.whooper);
    match *job {
        Job::Resolve { prompt, prefix, .. } => {
            // None of the user's allow rules, only gh's read-only PR commands, and every Slack tool denied;
            // anything else would wait for an approval, which refuse_asking refuses.
            let config_file = with_suffix(prefix, ".devin-config.json");
            let mut settings = config(true, &SLACK);
            settings["permissions"]["allow"] = json!(GH_READS.map(|c| format!("Exec({c})")));
            refuse_asking(&mut settings)?;
            eevee_os::fs::write_atomic(&config_file, fsx::pretty(&settings).as_bytes(), 0o600)?;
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
        Job::Review { .. } | Job::Judge { .. } | Job::Ask { .. } => {
            unreachable!("eevee runs these (once)")
        }
        Job::Read {
            prompt,
            prefix,
            ask_model,
            ..
        } => {
            // None of the user's allow rules, any of which could approve a command or a write outside
            // its folder; only gh's PR read commands, whooper ask-read, and web fetches allowed; and git,
            // as for Claude, and every Slack tool denied. git is denied through eevee's reject hook,
            // which refuses the call and lets the run go on, where a deny rule alone ends it; anything
            // else would wait for an approval, which refuse_asking refuses.
            let config_file = with_suffix(prefix, ".devin-config.json");
            let mut settings = config(true, &SLACK);
            let mut allowed: Vec<String> = GH_ASK_READS.map(|c| format!("Exec({c})")).to_vec();
            allowed.push(format!("Exec({} ask-read)", fsx::me()?.display()));
            allowed.push("Fetch(https://*/*)".into());
            settings["permissions"]["allow"] = json!(allowed);
            eevee::once::add_devin_reject(
                &mut settings,
                &["Exec(git)".to_string()],
                &with_suffix(prefix, ".devin-reject.pl"),
            )?;
            refuse_asking(&mut settings)?;
            eevee_os::fs::write_atomic(&config_file, fsx::pretty(&settings).as_bytes(), 0o600)?;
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
                .args([
                    "--model",
                    &if ask_model {
                        s.whooper.ask_model("devin")?
                    } else {
                        model("review_model")?
                    },
                ]);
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
pub(super) fn transcript_session(transcript: &Path) -> Option<String> {
    fsx::read_object(transcript)
        .as_ref()
        .and_then(|t| fsx::str_of(t, "session_id").map(str::to_string))
}

/// Deletes the Devin session a transcript names.
fn rm(whooper: &Whooper, transcript: &Path) {
    if let Some(id) = transcript_session(transcript) {
        forget(whooper, &id);
    }
}

/// Logs a review's cost in ACUs and its agent's turns: from the transcript `devin -p` exported, or,
/// for a review that ran as a session (session.rs), from the ACP messages of its transcript.jsonl,
/// where Devin's `_cognition.ai/agent_stopped` gives each turn's ACUs and agent messages. Nothing
/// when neither says, as when the agent stopped before a turn ended.
pub(super) fn log_cost(s: &Start, run: &Path) {
    let (acu, turns): (f64, u64) = if let Some(t) = fsx::read_json(&run.join("transcript.json")) {
        let turns: Vec<&Value> = t["steps"]
            .as_array()
            .map(|s| s.iter().filter(|s| s["source"] == "agent").collect())
            .unwrap_or_default();
        let acu = turns
            .iter()
            .map(|s| s["extra"]["committed_acu_cost"].as_f64().unwrap_or(0.0))
            .sum();
        (acu, turns.len() as u64)
    } else {
        let lines = fsx::read_text(&run.join("transcript.jsonl"))
            .map(|text| crate::diff::json_lines(&text))
            .unwrap_or_default();
        let stats: Vec<&Value> = lines
            .iter()
            .filter(|l| l["method"] == "_cognition.ai/agent_stopped")
            .map(|l| &l["params"]["stats"])
            .collect();
        if stats.is_empty() {
            return;
        }
        let messages = |stats: &Value| {
            stats["responseDimensions"].as_array().and_then(|d| {
                d.iter()
                    .find(|d| d["uid"] == "agent_messages")
                    .and_then(|d| d["kind"]["value"].as_f64())
            })
        };
        let acu = stats
            .iter()
            .map(|s| s["acuCost"].as_f64().unwrap_or(0.0))
            .sum();
        let turns = stats.iter().filter_map(|s| messages(s)).sum::<f64>() as u64;
        (acu, turns)
    };
    eprintln!(
        "whooper-review: {} ACU in {} minutes, {turns} turns",
        fsx::number((acu * 1000.0).round() / 1000.0),
        s.started.elapsed().as_secs() / 60,
    );
}

/// Logs a review's cost, or deletes another job's session and moves its answer file to its answer.
pub(super) fn finish(s: &Start, job: &Job, status: i32) -> Result<Ended> {
    match *job {
        Job::Review { run, .. } => {
            log_cost(s, run);
            // eevee deleted its session, but with `keep` (session_store).
            // `devin -p` that gave up reaching the model exits 1 and says so on its error output.
            let dropped = status != 0
                && fsx::read_text(&run.join("stderr.log")).is_some_and(|e| e.contains(GAVE_UP));
            Ok(Ended::Exited(if dropped { super::DROPPED } else { status }))
        }
        Job::Judge { .. } => {
            unreachable!("a judgment's answer comes from eevee (once::answered_with)")
        }
        Job::Ask { answer, prefix, .. }
        | Job::Read { answer, prefix, .. }
        | Job::Resolve { answer, prefix, .. } => {
            // An ask's session stays for its conversation's next ask; src/ask_workspace.rs deletes it
            // once the conversation lets its folder go.
            if !matches!(job, Job::Ask { .. }) {
                rm(s.whooper, &with_suffix(prefix, ".transcript.json"));
            }
            if status != 0 {
                return Ok(Ended::Exited(status));
            }
            Ok(answered(
                status,
                s.work
                    .as_ref()
                    .is_some_and(|work| fs::rename(work.path().join("answer.md"), answer).is_ok()),
            ))
        }
    }
}

/// The session an ask ran in: the one its prompt went to on the ACP server, or the session_id of the
/// transcript `devin -p` exported. None when the session to resume could not be loaded, as when Devin
/// no longer has it: the ask then sends no prompt, and `devin -p` exits before it exports anything
/// (seen on 2026-12-01).
pub(super) fn session(prefix: &Path) -> Option<String> {
    acp_session(&with_suffix(prefix, ".transcript.jsonl"))
        .or_else(|| transcript_session(&with_suffix(prefix, ".transcript.json")))
}

/// The session an ACP transcript's prompt went to (converse).
pub(super) fn acp_session(transcript: &Path) -> Option<String> {
    fsx::read_text(transcript).and_then(|text| {
        crate::diff::json_lines(&text)
            .into_iter()
            .find(|line| line["method"] == "session/prompt")
            .and_then(|line| line["params"]["sessionId"].as_str().map(str::to_string))
    })
}

/// Deletes a session from the store Whooper's runs use, but with `keep`.
pub(super) fn forget(whooper: &Whooper, id: &str) {
    if sessions(whooper) == Sessions::Keep {
        return;
    }
    let mut command = devin(whooper);
    command
        .args(["rm", id, "--force"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The environment an agent gets, without GitHub credentials, which deleting a session needs none of.
    super::github::seal(&mut command, whooper, None);
    let _ = command.status_locked();
}

/// What one message of an ask's ACP server says the agent did: a chunk of its reply's text, or a tool
/// call, which a new message's text follows. A tool is named by Claude Code's name for it where Devin
/// has a like tool, such as Bash for exec, with Devin's input, whose fields are named as Claude Code's
/// are; an MCP tool as mcp__<server>__<tool>; and another by Devin's name, such as get_output. The
/// history a loaded session replays is not in the transcript (converse).
pub(super) fn events(line: &Value) -> Vec<Event> {
    if line["method"] == "_cognition.ai/connection_retry" {
        return vec![Event::Retry];
    }
    if line["method"] != "session/update" {
        return Vec::new();
    }
    let update = &line["params"]["update"];
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") if update["content"]["type"] == "text" => {
            update["content"]["text"]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(|text| vec![Event::Text(text.to_string())])
                .unwrap_or_default()
        }
        Some("tool_call") => {
            let input = &update["rawInput"];
            let tool = update["_meta"]["cognition.ai/inferenceToolName"]
                .as_str()
                .unwrap_or_default();
            let name = match tool {
                "exec" => "Bash".to_string(),
                "read" => "Read".into(),
                "edit" => "Edit".into(),
                "write" => "Write".into(),
                "grep" => "Grep".into(),
                "find_file_by_name" => "Glob".into(),
                "webfetch" => "WebFetch".into(),
                "web_search" => "WebSearch".into(),
                "skill" => "Skill".into(),
                "mcp_call_tool" => format!(
                    "mcp__{}__{}",
                    input["server_name"].as_str().unwrap_or_default(),
                    input["tool_name"].as_str().unwrap_or_default()
                ),
                "" => update["title"].as_str().unwrap_or("a tool").to_string(),
                other => other.to_string(),
            };
            vec![
                Event::Tool {
                    name,
                    input: input.clone(),
                },
                Event::Message,
            ]
        }
        _ => Vec::new(),
    }
}

/// An ask's turn on Devin's ACP server: its config file, its model (`devin acp --model`, a name
/// `devin models` lists, such as claude-opus-5-5-high-fast), the prompt, which asks for the answer as
/// the last message's text, the session it resumes, the folder it works in, and its files: the
/// transcript, every message to and from the server but the history a loaded session replays, one
/// JSON object a line; its error output; and the answer file, the last message's text, which finish
/// moves to the ask's answer as it does `devin -p`'s.
pub(super) struct Acp {
    config: PathBuf,
    model: String,
    prompt: String,
    resume: Option<String>,
    cwd: PathBuf,
    pub(super) transcript: PathBuf,
    stderr: PathBuf,
    pub(super) answer: PathBuf,
}

/// How long the server may take to start and to create or load the session: it connects the user's
/// MCP servers first, which can take a while.
const ACP_SETUP: Duration = Duration::from_secs(60);
/// How long the server may take to exit once the turn ended and its stdin closed, after which it is
/// stopped.
const ACP_EXIT: Duration = Duration::from_secs(10);

impl Acp {
    pub(super) fn command(&self, whooper: &Whooper) -> Command {
        let mut command = devin(whooper);
        command
            .arg("--config")
            .arg(&self.config)
            .args(["acp", "--model", &self.model])
            .current_dir(&self.cwd);
        command
    }
}

/// How an ask's turn on the ACP server went.
enum Turn {
    /// The server did not start, or created no session, so the ask runs `devin -p` instead.
    NotStarted,
    /// The session to resume could not be loaded, so no prompt was sent (session).
    NotLoaded,
    /// The turn ended, with the answer file written when its last message has text.
    Ended { answered: bool },
    /// The server gave up reaching the model and ended the turn with an error it says a new prompt
    /// retries: "Connection error, send a message to continue retrying", which Devin 3000.11.234
    /// sends after 3 tries of about 3 minutes each with no connection.
    Dropped,
    /// The server exited, or was stopped, mid-turn.
    Cut,
}

/// Runs an ask's turn on Devin's ACP server, started by command, within limit, and returns how it
/// ended, or None when the server did not start, or created no session, so the caller runs `devin -p`
/// instead. A run in which the turn ended with an answer exited 0, and any other 1. Stop and the
/// limit stop the server's whole process tree, as for any run, which leaves the transcript as it was.
///
/// The turn: initialize; a new session that Devin keeps before its first prompt
/// (`cognition.ai/persistOnCreate`), or the session to resume, loaded, its model then switched to
/// ask_model as `devin -p --resume --model` would (ACP's --model is only new sessions' default); the
/// smart mode, which runs workspace edits and any other call a fast model judges safe; the prompt;
/// and the prompt's response once the turn ends. Each permission request the server makes, for a call
/// smart mode would not run or an organization's policy makes it ask about, is rejected, as no one is
/// there to answer it; any other request of the server's is refused, as the client offers no files or
/// terminals of its own.
pub(super) fn converse(
    acp: &Acp,
    mut command: Command,
    limit: Duration,
    started: &dyn Fn(u32),
) -> Option<Ended> {
    let stderr = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&acp.stderr)
        .ok()?;
    let transcript = fs::File::create(&acp.transcript).ok()?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr);
    let mut child = proc::spawn(&mut command).ok()?;
    started(child.id());
    let stdout = child.stdout.take().expect("stdout is piped");
    let (lines, received) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(|l| l.ok())
        {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let talk = Talk {
        prompt: acp.prompt.clone(),
        resume: acp.resume.clone(),
        cwd: acp.cwd.display().to_string(),
        answer: acp.answer.clone(),
        stdin: child.stdin.take().expect("stdin is piped"),
        received,
        transcript,
        group: child.id() as i32,
    };
    let talk = std::thread::spawn(move || talk.turn());
    let ended = proc::wait(&mut child, Some(limit));
    let turn = talk.join().unwrap_or(Turn::Cut);
    let _ = reader.join();
    match (ended, turn) {
        (Ended::Exited(_), Turn::NotStarted) if !proc::stopping() => None,
        (Ended::Exited(_), Turn::Ended { answered: true }) => Some(Ended::Exited(0)),
        (Ended::Exited(_), Turn::Dropped) => Some(Ended::Exited(super::DROPPED)),
        (Ended::Exited(_), _) => Some(Ended::Exited(1)),
        (ended, _) => Some(ended),
    }
}

/// The thread that talks to the ACP server (converse): what it sends and where it writes, and the
/// server's lines as the reader thread receives them.
struct Talk {
    prompt: String,
    resume: Option<String>,
    cwd: String,
    answer: PathBuf,
    stdin: std::process::ChildStdin,
    received: mpsc::Receiver<String>,
    transcript: fs::File,
    /// The server's process group, which the thread stops if the server does not exit once the
    /// turn ended.
    group: i32,
}

/// The IDs of the requests the client makes; a request's response names its ID.
const INITIALIZE: u64 = 1;
const NEW: u64 = 2;
const LOAD: u64 = 3;
const MODE: u64 = 4;
const PROMPT: u64 = 5;
/// The first of the IDs of the requests that switch a loaded session's model, one per setting.
const CONFIG: u64 = 10;

impl Talk {
    fn turn(mut self) -> Turn {
        let turn = self.converse();
        // The server exits once its stdin closes; one that does not is stopped.
        drop(self.stdin);
        let deadline = std::time::Instant::now() + ACP_EXIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.received.recv_timeout(left) {
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    proc::stop_tree(self.group);
                    break;
                }
            }
        }
        turn
    }

    fn converse(&mut self) -> Turn {
        let setup = std::time::Instant::now() + ACP_SETUP;
        let initialized = self.call(
            INITIALIZE,
            "initialize",
            json!({"protocolVersion": 1,
                   "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                   "clientInfo": {"name": "whooper", "version": env!("CARGO_PKG_VERSION")}}),
            setup,
        );
        if !matches!(initialized, Some(Ok(_))) {
            return Turn::NotStarted;
        }
        let session = match self.resume.clone() {
            None => {
                let created = self.call(
                    NEW,
                    "session/new",
                    json!({"cwd": self.cwd, "mcpServers": [],
                           "_meta": {"cognition.ai/persistOnCreate": true}}),
                    setup,
                );
                match created
                    .and_then(|r| r.ok())
                    .and_then(|r| r["sessionId"].as_str().map(str::to_string))
                {
                    Some(id) => id,
                    None => return Turn::NotStarted,
                }
            }
            Some(id) => {
                // A session that is not kept, as none without a prompt is, says which model, thought
                // level, and speed --model names.
                let wanted = self
                    .call(
                        NEW,
                        "session/new",
                        json!({"cwd": self.cwd, "mcpServers": []}),
                        setup,
                    )
                    .and_then(|r| r.ok())
                    .unwrap_or_default();
                let loaded = match self.call(
                    LOAD,
                    "session/load",
                    json!({"sessionId": id, "cwd": self.cwd, "mcpServers": []}),
                    setup,
                ) {
                    Some(Ok(loaded)) => loaded,
                    Some(Err(_)) => return Turn::NotLoaded,
                    None => return Turn::Cut,
                };
                let mut current = loaded;
                for (n, key) in ["model", "thought_level", "speed"].into_iter().enumerate() {
                    let Some(value) = config_value(&wanted, key) else {
                        continue;
                    };
                    // Switching the model can drop or reset the others, so each is checked against
                    // the configuration the last switch returned.
                    let has = current["configOptions"].as_array().is_some_and(|options| {
                        options.iter().any(|o| {
                            o["id"] == key
                                && o["options"]
                                    .as_array()
                                    .is_some_and(|v| v.iter().any(|v| v["value"] == value))
                        })
                    });
                    if !has || config_value(&current, key).as_deref() == Some(&value) {
                        continue;
                    }
                    if let Some(Ok(changed)) = self.call(
                        CONFIG + n as u64,
                        "session/set_config_option",
                        json!({"sessionId": id, "configId": key, "value": value}),
                        setup,
                    ) {
                        current = changed;
                    }
                }
                id
            }
        };
        // An organization's policy can refuse the mode; the session then stays in Devin's default
        // mode, where every call but a read asks, and is rejected.
        if self
            .call(
                MODE,
                "session/set_mode",
                json!({"sessionId": session, "modeId": "smart"}),
                setup,
            )
            .is_none()
        {
            return Turn::Cut;
        }
        if !self.send(
            &json!({"jsonrpc": "2.0", "id": PROMPT, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": [{"type": "text", "text": self.prompt}]}}),
        ) {
            return Turn::Cut;
        }
        // The text of the newest message: a tool call starts the next.
        let mut text = String::new();
        loop {
            let Ok(line) = self.received.recv() else {
                return Turn::Cut;
            };
            let Some(message) = self.take(&line, true) else {
                continue;
            };
            if message["id"] == PROMPT && message.get("method").is_none() {
                if message["error"]["data"]["cognition.ai/retryable"] == true {
                    return Turn::Dropped;
                }
                if message["result"]["stopReason"] != "end_turn" {
                    return Turn::Ended { answered: false };
                }
                let answered = !text.trim().is_empty() && fs::write(&self.answer, &text).is_ok();
                return Turn::Ended { answered };
            }
            for event in events(&message) {
                match event {
                    Event::Text(more) => text.push_str(&more),
                    // A retried stream writes the message again from its start.
                    Event::Message | Event::Retry => text.clear(),
                    Event::Tool { .. } => {}
                }
            }
        }
    }

    /// Sends a request and returns its response's result, or Err with its error, or None when the
    /// server exited or passed deadline first.
    fn call(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        deadline: std::time::Instant,
    ) -> Option<std::result::Result<Value, Value>> {
        if !self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})) {
            return None;
        }
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let line = self.received.recv_timeout(left).ok()?;
            // The history a loaded session replays before the load's response stays out of the
            // transcript, which shows only this turn.
            let Some(message) = self.take(&line, method != "session/load") else {
                continue;
            };
            if message["id"] == id && message.get("method").is_none() {
                return Some(match message.get("error") {
                    Some(error) => Err(error.clone()),
                    None => Ok(message["result"].clone()),
                });
            }
        }
    }

    /// Takes in a line the server sent: writes it to the transcript, unless it is a notification and
    /// keep is false, answers the server's request, and returns the message, or None for a line that
    /// is not a JSON object.
    fn take(&mut self, line: &str, keep: bool) -> Option<Value> {
        let message: Value = serde_json::from_str(line).ok().filter(Value::is_object)?;
        let request = message.get("method").is_some() && message.get("id").is_some();
        if keep || message.get("method").is_none() || request {
            let _ = writeln!(self.transcript, "{line}");
        }
        if request {
            let reply = if message["method"] == "session/request_permission" {
                let options = message["params"]["options"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                // reject_once, not reject_always, which Devin could save as a rule in the user's config.
                let option = options
                    .iter()
                    .find(|o| o["kind"] == "reject_once")
                    .and_then(|o| o["optionId"].as_str());
                match option {
                    Some(option) => json!({"jsonrpc": "2.0", "id": message["id"],
                        "result": {"outcome": {"outcome": "selected", "optionId": option}}}),
                    None => json!({"jsonrpc": "2.0", "id": message["id"],
                        "result": {"outcome": {"outcome": "cancelled"}}}),
                }
            } else {
                json!({"jsonrpc": "2.0", "id": message["id"],
                       "error": {"code": -32601, "message": "Whooper offers no such method"}})
            };
            self.send(&reply);
        }
        Some(message)
    }

    /// Writes a message to the server and to the transcript, and says whether the server took it.
    fn send(&mut self, message: &Value) -> bool {
        let line = message.to_string();
        let _ = writeln!(self.transcript, "{line}");
        writeln!(self.stdin, "{line}").is_ok() && self.stdin.flush().is_ok()
    }
}

/// A config option's current value in a session's configuration, such as `model` or `speed`: Devin
/// splits --model claude-opus-5-5-high-fast into the model claude-opus-5-5-medium, the thought level
/// high, and the speed fast.
fn config_value(configuration: &Value, id: &str) -> Option<String> {
    configuration["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["id"] == id)?["currentValue"]
        .as_str()
        .map(str::to_string)
}

/// How the prompts name Devin's tools, limits, and way of returning the findings.
pub(super) fn wording(findings: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("shell", "exec".into()),
        ("output_limit", "exec shows only the start and end of a long output and saves the rest to a file".into()),
        ("probe_rule", " Pass `timeout: 280000`, exec's longest, on every probe's exec call, so the probe finishes inside that call: a call that exec moves to the background does not count.".into()),
        ("answer", super::findings_file(findings)),
        ("file_tools", "your file-reading and search tools".into()),
        ("web_tools", "your web fetch tool".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Commands REVIEW_ALLOW must not cover, since an option of theirs writes a file, runs a
    /// command, or changes the shared clone, and Devin's rule matches any arguments; `echo`, which
    /// reads nothing; the builds and tests, which run the code the agent writes in its checkout
    /// without smart mode's judgment; and `gh`, which only PATH makes Whooper's.
    const NEVER: [&str; 27] = [
        "echo",
        "find",
        "sed",
        "sort",
        "uniq",
        "tree",
        "file",
        "rg",
        "git diff",
        "git log",
        "git show",
        "git grep",
        "git remote",
        "git branch",
        "go",
        "cargo",
        "npm",
        "npx",
        "pnpm",
        "yarn",
        "python",
        "python3",
        "pytest",
        "make",
        "node",
        "bash",
        "gh",
    ];

    /// Whether the words of `a` start with all the words of `b`.
    fn starts(a: &str, b: &str) -> bool {
        let (a, b): (Vec<_>, Vec<_>) = (a.split(' ').collect(), b.split(' ').collect());
        a.starts_with(&b)
    }

    #[test]
    fn a_devin_review_at_auto_runs_no_command_that_writes_runs_another_or_runs_its_checkout() {
        for rule in REVIEW_ALLOW {
            let prefix = rule.strip_prefix("Exec(").and_then(|r| r.strip_suffix(')'));
            let prefix = prefix.unwrap_or_else(|| panic!("{rule} is not an Exec rule"));
            for never in NEVER {
                assert!(
                    !starts(prefix, never) && !starts(never, prefix),
                    "{rule} covers {never}"
                );
            }
        }
        // Reads and git's reads stay.
        for rule in ["cat", "grep", "git status", "git cat-file"] {
            assert!(
                REVIEW_ALLOW.contains(&&*format!("Exec({rule})")),
                "no {rule}"
            );
        }
    }

    fn update(update: Value) -> Value {
        json!({"jsonrpc": "2.0", "method": "session/update",
               "params": {"sessionId": "s", "update": update}})
    }

    fn call(tool: &str, input: Value) -> Value {
        update(
            json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Ran it",
                      "rawInput": input, "_meta": {"cognition.ai/inferenceToolName": tool}}),
        )
    }

    #[test]
    fn an_acp_servers_chunks_are_text_and_its_tool_calls_steps_by_claude_codes_names() {
        let text = update(json!({"sessionUpdate": "agent_message_chunk",
                                 "content": {"type": "text", "text": "It hides"}}));
        assert_eq!(events(&text), [Event::Text("It hides".into())]);
        let named = |line: &Value| match &events(line)[..] {
            [Event::Tool { name, .. }, Event::Message] => name.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(named(&call("exec", json!({"command": "ls"}))), "Bash");
        assert_eq!(named(&call("find_file_by_name", json!({}))), "Glob");
        assert_eq!(
            named(&call(
                "mcp_call_tool",
                json!({"server_name": "github", "tool_name": "get_pr"})
            )),
            "mcp__github__get_pr"
        );
        assert_eq!(named(&call("get_output", json!({}))), "get_output");
        // Thoughts, tool results, other notifications, and responses say nothing.
        for line in [
            update(json!({"sessionUpdate": "agent_thought_chunk",
                          "content": {"type": "text", "text": "Hmm"}})),
            update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t",
                          "status": "completed"}),
            ),
            json!({"jsonrpc": "2.0", "method": "_cognition.ai/output", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 5, "result": {"stopReason": "end_turn"}}),
        ] {
            assert_eq!(events(&line), []);
        }
    }
}
