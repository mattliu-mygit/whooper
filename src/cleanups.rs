//! Failed cleanups: a teardown script that exits other than 0, or runs past LIMIT and is stopped, after
//! a review's session or when an Ask conversation lets its folder go, leaves a record in
//! <state>/cleanups/<id>.json: what ran, with which variables, in which checkout folder, why it failed,
//! and its log. whooper status lists them (cleanups, with each log's last lines), and whooper processes
//! under stuck, which the page's Processes tab shows, and its Clean up button runs `whooper cleanup <id>`: the script again with the
//! same variables once nothing holds the folder, which forgets the record when it succeeds. The script
//! removes what the setup script started, such as containers, so one that failed leaves them running.
//!
//! A review that runs its repo's setup script on this Mac first leaves its teardown script pending
//! for the session's checkout folder, in <state>/cleanups/pending/ (pending): what the script would
//! run with, as such a record. It starts whooper cleanup --pending <folder> beside it, in a session of
//! its own, which a stop of the review doesn't reach (after_review), and forgets the pending script
//! once its teardown script ran, failed or not. A review its round or whooper run kills (stop_tree's
//! SIGKILL, 4 seconds after its TERM) cannot, so once its flock on the folder goes with its process,
//! the waiting whooper cleanup --pending runs the teardown script itself, and what the setup script
//! started, such as a container or a dev server, stops. A review that finds an earlier review's
//! teardown script still pending for the folder it took, as when that process was killed too, runs it
//! before its own setup script.

use eevee_os::signals;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config;
use crate::fsx::{self, Exit, Result};
use crate::lock;
use crate::proc::{self, Ended};

/// How long a teardown script may run before Whooper stops it and records a failed cleanup, so a
/// script that hangs, such as a `docker compose down` that never returns, can't hold a round.
pub const LIMIT: Duration = Duration::from_secs(10 * 60);

/// The last lines of a log a record shows.
const LOG_LINES: usize = 20;

/// The records' folder in the state folder; None when the state folder can't be found, as with no
/// HOME, when there are no records to read or write either.
fn dir() -> Option<PathBuf> {
    Some(config::state_dir().ok()?.join(DIR))
}

/// The folder of the records in a state folder.
const DIR: &str = "cleanups";

/// Why a teardown script that ended so failed, or None when it succeeded.
pub fn why(ended: Ended) -> Option<String> {
    match ended {
        Ended::Exited(0) => None,
        Ended::Exited(code) => Some(format!("exited {code}")),
        Ended::TimedOut => Some(format!(
            "ran over {} minutes, so Whooper stopped it",
            LIMIT.as_secs() / 60
        )),
        Ended::Stopped => Some("was stopped".into()),
    }
}

/// What failed, for record: its ID (a file name), what it cleaned up after ("review" or "ask"), and the
/// review or conversation, with the script, its variables, the checkout folder it ran for, and its log.
pub struct Failed<'a> {
    pub id: String,
    pub kind: &'static str,
    pub repo: &'a str,
    pub pr: Option<u64>,
    pub run_id: &'a str,
    pub script: &'a Path,
    pub env: &'a [(String, String)],
    pub folder: &'a Path,
    pub log: &'a Path,
}

/// failed as its record holds it, without why it failed.
fn entry(failed: &Failed) -> Value {
    json!({
        "id": failed.id, "kind": failed.kind, "repo": failed.repo, "pr": failed.pr,
        "run_id": failed.run_id, "script": failed.script, "folder": failed.folder,
        "log": failed.log,
        "env": failed.env.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
    })
}

/// Records that failed's teardown failed, for why, with a copy of its log beside the record, which a
/// run again writes, as the folder's own goes when the next review or conversation takes the folder.
pub fn record(failed: &Failed, why: &str) {
    save(entry(failed), why);
}

/// Saves entry, a record without why, as failed for why, with its log copied beside it.
fn save(mut entry: Value, why: &str) {
    let id = entry["id"].as_str().unwrap_or_default().to_string();
    let Some(dir) = dir() else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let log = dir.join(format!("{id}.log"));
    if let Some(from) = entry["log"].as_str() {
        let _ = fs::copy(from, &log);
    }
    entry["log"] = json!(log);
    entry["why"] = json!(why);
    entry["at"] = json!(jiff::Timestamp::now().to_string());
    let _ = eevee_os::fs::write_atomic(
        &dir.join(format!("{id}.json")),
        fsx::pretty(&entry).as_bytes(),
        0o600,
    );
}

/// The variables a record's teardown script runs with.
fn env_of(entry: &Value) -> Vec<(String, String)> {
    entry["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
        .collect()
}

/// The file that says the teardown script of the review holding checkout folder folder,
/// <checkouts>/<owner>-<repo>/<n>, has yet to run, as a record of failed without why, from before
/// the setup script starts until the teardown script ran: <state>/cleanups/pending/<owner>-<repo>-<n>.json.
/// It is in Whooper's state, which no review's agent may write, and not in the checkout folder: the
/// script it names runs after the review, beyond the agent's sandbox and deny rules.
fn pending(folder: &Path) -> Option<PathBuf> {
    let top = folder.parent().map(fsx::name_of).unwrap_or_default();
    Some(
        dir()?
            .join("pending")
            .join(format!("{top}-{}.json", fsx::name_of(folder))),
    )
}

/// Leaves failed pending for its folder, which a review holds (pending), replacing what was there.
pub fn pend(failed: &Failed) {
    let Some(path) = pending(failed.folder) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = eevee_os::fs::write_atomic(&path, fsx::pretty(&entry(failed)).as_bytes(), 0o600);
}

/// Forgets the teardown script pending for folder, once it ran or the folder's services went to a
/// fix conversation.
pub fn unpend(folder: &Path) {
    if let Some(path) = pending(folder) {
        let _ = fs::remove_file(path);
    }
}

/// The runs whose teardown script is pending in state, which the sweep keeps the PR locks of
/// (clean::sweep): the script runs with the variables file in its review's lock's work/
/// (WHOOPER_SETUP_ENV).
pub fn pending_runs(state: &Path) -> HashSet<String> {
    fsx::entries(&state.join(DIR).join("pending"))
        .iter()
        .filter_map(|p| Some(fsx::read_json(p)?["run_id"].as_str()?.to_string()))
        .collect()
}

/// The teardown scripts pending in state, each record's file with the record (pend), for whooper
/// processes.
pub fn pending_list(state: &Path) -> Vec<(PathBuf, Value)> {
    fsx::entries(&state.join(DIR).join("pending"))
        .into_iter()
        .filter_map(|p| Some((p.clone(), fsx::read_json(&p)?)))
        .collect()
}

/// The run whose teardown script is pending for folder.
fn pending_run(folder: &Path) -> Option<String> {
    fsx::read_json(&pending(folder)?)?["run_id"]
        .as_str()
        .map(str::to_string)
}

/// Runs the teardown script pending for folder, whose flock the caller holds, as run does, records
/// it when it fails, and forgets it. Whether one was pending.
pub fn run_pending(whooper: &config::Whooper, folder: &Path) -> bool {
    let Some(entry) = pending(folder).and_then(|path| fsx::read_json(&path)) else {
        return false;
    };
    let field = |key: &str| entry[key].as_str().map(PathBuf::from);
    if let (Some(script), Some(log)) = (field("script"), field("log")) {
        if let Some(parent) = log.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Some(why) = run(whooper, &script, &env_of(&entry), &log) {
            save(entry, &why);
        }
    }
    unpend(folder);
    true
}

/// Starts whooper cleanup --pending folder in a session of its own (proc::spawn_apart), for the
/// teardown script a review just left pending in folder (after_review).
pub fn watch(folder: &Path) {
    let args = [
        OsStr::new("cleanup"),
        OsStr::new("--pending"),
        folder.as_os_str(),
    ];
    if let Err(e) = proc::spawn_apart(&args, Path::new("/dev/null")) {
        eprintln!(
            "whooper-review: couldn't start whooper cleanup --pending {}, so a stop that kills the review leaves its teardown script for the next review of the folder: {e}",
            folder.display()
        );
    }
}

/// How often after_review looks whether the review let its checkout folder go.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// whooper cleanup --pending <folder>: waits while the review whose teardown script is pending for
/// folder holds the folder's flock, and once its process let the flock go, runs that teardown script
/// if it is still the review's that is pending: a review that ran its teardown script, or handed the
/// folder's services to a fix conversation, forgot it, and one a stop killed first did not. Ends as
/// soon as no run's or another run's is pending, as when the next review of the folder ran it before
/// its own setup script. A stop of the review doesn't end it.
fn after_review(folder: &Path) -> Result<()> {
    signals::ignore();
    let Some(run) = pending_run(folder) else {
        return Ok(());
    };
    while pending_run(folder).as_ref() == Some(&run) {
        if let Some(_held) = lock::try_exclusive(folder)? {
            if pending_run(folder).as_ref() == Some(&run) {
                run_pending(&config::Whooper::load()?, folder);
            }
            break;
        }
        std::thread::sleep(LOOK_EVERY);
    }
    Ok(())
}

/// Forgets the record id and its log, as once its cleanup succeeded.
pub fn forget(id: &str) {
    if let Some(dir) = dir() {
        let _ = fs::remove_file(dir.join(format!("{id}.json")));
        let _ = fs::remove_file(dir.join(format!("{id}.log")));
    }
}

/// The failed cleanups of the state folder state, newest first, each without its variables, which can
/// hold the setup script's passwords, and with its log's last LOG_LINES lines as log_tail.
pub fn list(state: &Path) -> Vec<Value> {
    let mut found: Vec<Value> = fsx::entries(&state.join(DIR))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|x| x == "json"))
        .filter_map(|f| fsx::read_json(&f))
        .map(|mut entry| {
            let log = entry["log"].as_str().map(PathBuf::from);
            let text = log.and_then(|l| fsx::read_text(&l)).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(LOG_LINES)..].join("\n");
            if let Some(object) = entry.as_object_mut() {
                object.remove("env");
                object.insert("log_tail".into(), json!(tail));
            }
            entry
        })
        .collect();
    found.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    found
}

/// Runs script with env, its output in log, for at most LIMIT, with the GitHub access a setup script
/// gets (agent::github::seal); a stop doesn't cut it short. Why it failed, or None.
pub fn run(
    whooper: &config::Whooper,
    script: &Path,
    env: &[(String, String)],
    log: &Path,
) -> Option<String> {
    let Some((out, err)) = fs::File::create(log)
        .and_then(|out| Ok((out.try_clone()?, out)))
        .ok()
    else {
        return Some(format!("couldn't write {}", log.display()));
    };
    let mut command = Command::new(script);
    command
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    crate::agent::github::seal(&mut command, whooper, None);
    match eevee_os::process::spawn_in_session(&mut command) {
        Ok(mut child) => {
            let limits = eevee_os::process::Limits {
                limit: Some(LIMIT),
                stop: None,
            };
            why(eevee_os::process::wait(&mut child, limits, proc::TERM_GRACE, || {}).into())
        }
        Err(e) => Some(format!("couldn't start: {e}")),
    }
}

/// whooper cleanup <id> [--json]: runs the failed cleanup id's teardown script again, as it ran, once
/// no review or ask holds its checkout folder; forgets it when the script succeeds, and otherwise saves
/// why it failed again.
pub fn cleanup(args: &[String]) -> Result<()> {
    let usage = || Exit::new(1, "whooper-cleanup: usage: whooper cleanup <id> [--json]");
    let (id, json) = match args {
        [flag, folder] if flag == "--pending" => return after_review(Path::new(folder)),
        [id] => (id, false),
        [id, flag] if flag == "--json" => (id, true),
        _ => return Err(usage()),
    };
    if id.contains('/') || id.starts_with('.') {
        return Err(usage());
    }
    let path = config::state_dir()?.join(DIR).join(format!("{id}.json"));
    let Some(mut entry) = fsx::read_json(&path) else {
        return Err(Exit::new(
            1,
            format!("whooper-cleanup: no failed cleanup {id}; whooper status lists them"),
        ));
    };
    let field = |key: &str| entry[key].as_str().map(PathBuf::from);
    let (Some(script), Some(folder), Some(log)) = (field("script"), field("folder"), field("log"))
    else {
        return Err(Exit::new(
            1,
            format!(
                "whooper-cleanup: {} is not a failed cleanup",
                path.display()
            ),
        ));
    };
    let env = env_of(&entry);
    // The folder's flock, which a review or ask holds while it uses the folder, so the script removes
    // nothing a running one started there.
    let _held = match fs::create_dir_all(&folder).and_then(|_| lock::try_exclusive(&folder)) {
        Ok(Some(held)) => held,
        Ok(None) => {
            return Err(Exit::new(
                1,
                format!(
                    "whooper-cleanup: a review or ask uses {} now; try again once it ends",
                    folder.display()
                ),
            ));
        }
        Err(e) => {
            return Err(Exit::new(
                1,
                format!("whooper-cleanup: {}: {e}", folder.display()),
            ));
        }
    };
    // An Ask conversation's folder whose services run now, which an idle conversation keeps without
    // holding the flock: the old teardown would stop them, as a compose project is named after the
    // folder.
    let record = fsx::read_json(&folder.join(crate::ask_workspace::RECORD));
    if record.is_some_and(|r| !r["setup"].is_null()) {
        return Err(Exit::new(
            1,
            format!(
                "whooper-cleanup: a conversation's services run in {} now; try again once it ends",
                folder.display()
            ),
        ));
    }
    let whooper = config::Whooper::load()?;
    if let Some(parent) = log.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match run(&whooper, &script, &env, &log) {
        None => {
            forget(id);
            if json {
                println!("{}", json!({"id": id, "cleaned": true}));
            } else {
                println!("{} succeeded", script.display());
            }
            Ok(())
        }
        Some(why) => {
            entry["why"] = json!(why);
            entry["at"] = json!(jiff::Timestamp::now().to_string());
            let _ = eevee_os::fs::write_atomic(&path, fsx::pretty(&entry).as_bytes(), 0o600);
            Err(Exit::new(
                1,
                format!(
                    "whooper-cleanup: {} {why}; see {}",
                    script.display(),
                    log.display()
                ),
            ))
        }
    }
}
