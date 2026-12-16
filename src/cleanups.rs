//! Failed cleanups: a teardown script that exits other than 0, or runs past LIMIT and is stopped, after
//! a review's session or when an Ask conversation lets its folder go, leaves a record in
//! <state>/cleanups/<id>.json: what ran, with which variables, in which checkout folder, why it failed,
//! and its log. whooper status lists them (cleanups, with each log's last lines), which the page's
//! Cleanups tab shows, and its Clean up button runs `whooper cleanup <id>`: the script again with the
//! same variables once nothing holds the folder, which forgets the record when it succeeds. The script
//! removes what the setup script started, such as containers, so one that failed leaves them running.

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

fn dir() -> PathBuf {
    config::state_dir().join(DIR)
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

/// Records that failed's teardown failed, for why, with a copy of its log beside the record, which a
/// run again writes, as the folder's own goes when the next review or conversation takes the folder.
pub fn record(failed: &Failed, why: &str) {
    let _ = fs::create_dir_all(dir());
    let log = dir().join(format!("{}.log", failed.id));
    let _ = fs::copy(failed.log, &log);
    let entry = json!({
        "id": failed.id, "kind": failed.kind, "repo": failed.repo, "pr": failed.pr,
        "run_id": failed.run_id, "script": failed.script, "folder": failed.folder,
        "log": log, "why": why, "at": jiff::Timestamp::now().to_string(),
        "env": failed.env.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
    });
    let _ = fsx::write_file(
        &dir().join(format!("{}.json", failed.id)),
        &fsx::pretty(&entry),
        false,
    );
}

/// Forgets the record id and its log, as once its cleanup succeeded.
pub fn forget(id: &str) {
    let _ = fs::remove_file(dir().join(format!("{id}.json")));
    let _ = fs::remove_file(dir().join(format!("{id}.log")));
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
    match proc::spawn(&mut command) {
        Ok(mut child) => why(proc::wait_with(&mut child, Some(LIMIT), true)),
        Err(e) => Some(format!("couldn't start: {e}")),
    }
}

/// whooper cleanup <id> [--json]: runs the failed cleanup id's teardown script again, as it ran, once
/// no review or ask holds its checkout folder; forgets it when the script succeeds, and otherwise saves
/// why it failed again.
pub fn cleanup(args: &[String]) -> Result<()> {
    let usage = || Exit::new(1, "whooper-cleanup: usage: whooper cleanup <id> [--json]");
    let (id, json) = match args {
        [id] => (id, false),
        [id, flag] if flag == "--json" => (id, true),
        _ => return Err(usage()),
    };
    if id.contains('/') || id.starts_with('.') {
        return Err(usage());
    }
    let path = dir().join(format!("{id}.json"));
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
    let env: Vec<(String, String)> = entry["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
        .collect();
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
                println!("{} succeeded; see {}", script.display(), log.display());
            }
            Ok(())
        }
        Some(why) => {
            entry["why"] = json!(why);
            entry["at"] = json!(jiff::Timestamp::now().to_string());
            let _ = fsx::write_file(&path, &fsx::pretty(&entry), false);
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
