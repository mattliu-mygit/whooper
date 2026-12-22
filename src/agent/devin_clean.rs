//! whooper clean --devin-sessions: the Devin sessions Whooper's runs left in the user's session store,
//! which Devin Desktop lists. Runs kept theirs there before [agents.devin] sessions = "separate", the
//! default, moved them to Whooper's own store (devin.rs), and with `delete` a run that is stopped or
//! passes its limit before Devin exported its session still leaves it there, since only the session
//! an export names is deleted (devin::finish, or eevee for a review or a poll).
//!
//! A session is Whooper's when Whooper's records name it, or when its first prompt starts as one of
//! Whooper's prompts does (OPENINGS). The records: the session_id of each transcript `devin -p`
//! exported and the session each ACP transcript prompted (devin::acp_session), in each run folder, its
//! asks/ and code-explain/, poll/, and requests/<time>/. The first prompt: the first of the store's
//! prompt_history rows for the session, which `devin -p` writes and the ACP server does not. A
//! session that is neither stays, even in a folder of Whooper's, since the user may have started it.
//!
//! The devin CLI lists only one folder's sessions (devin list), so the store is read with sqlite3,
//! read-only, and each session is deleted with devin rm. A session stays while a running devin holds
//! it, as a running review's: session_locks/<id>.lock holds the process ID of the devin that has the
//! session open. With `delete` or `keep`, where Whooper's runs use the user's store, a session an ask
//! conversation keeps for its next ask stays too.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::devin::{self, SESSIONS_DIR};
use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use eevee_sandbox::spawn::Spawn;

/// The opening words of each prompt Whooper starts a session with, by the job that sends it, before
/// the first value it fills in.
const OPENINGS: [(&str, &str); 7] = [
    ("review", "You review one pull request for the GitHub user "),
    (
        "poll",
        "You find review asks for one person in one Slack channel.",
    ),
    ("ask", "You answer one question that "),
    (
        "explain-code",
        "You explain one piece of changed code in a pull request that Whooper reviewed earlier.",
    ),
    (
        "explain",
        "You write About this PR for a pull request review that Whooper ran earlier",
    ),
    (
        "rewrite-places",
        "You rewrite the places to look of a pull request review that Whooper ran earlier",
    ),
    (
        "request",
        "You find the GitHub pull requests that a request to Whooper",
    ),
];

/// The store's sessions, oldest first, with the first 200 characters of each one's first prompt.
const QUERY: &str = "SELECT s.id, s.title, s.created_at, \
     (SELECT substr(p.content, 1, 200) FROM prompt_history p WHERE p.session_id = s.id ORDER BY p.id LIMIT 1) AS prompt \
     FROM sessions s ORDER BY s.created_at, s.id";

/// The user's session store, which Devin Desktop lists: $DEVIN_SESSIONS_DIR/cli when set, else
/// $XDG_DATA_HOME/devin/cli (default ~/.local/share/devin/cli).
fn user_store() -> PathBuf {
    match std::env::var_os(SESSIONS_DIR).filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => config::base("XDG_DATA_HOME", ".local/share").join("devin"),
    }
    .join("cli")
}

/// The sessions Whooper's records name, each with the job that ran it.
fn recorded(state: &Path) -> HashMap<String, &'static str> {
    let mut found = HashMap::new();
    let mut scan = |folder: &Path, kind: &dyn Fn(&str) -> &'static str| {
        for file in fsx::entries(folder) {
            let name = fsx::name_of(&file);
            let id = if name.ends_with("transcript.json") {
                devin::transcript_session(&file)
            } else if name.ends_with("transcript.jsonl") {
                devin::acp_session(&file)
            } else {
                continue;
            };
            if let Some(id) = id {
                found.entry(id).or_insert(kind(&name));
            }
        }
    };
    for run in fsx::entries(&state.join("runs")) {
        scan(&run, &|name| match name.split('.').next() {
            Some("transcript") => "review",
            Some("explain") => "explain",
            Some("places-rewrite") => "rewrite-places",
            _ => "other",
        });
        scan(&run.join("asks"), &|_| "ask");
        scan(&run.join("code-explain"), &|_| "explain-code");
    }
    scan(&state.join("poll"), &|_| "poll");
    for request in fsx::entries(&state.join("requests")) {
        scan(&request, &|_| "request");
    }
    found
}

/// A session of the store's, read with sqlite3.
struct Session {
    id: String,
    title: String,
    created_at: i64,
    prompt: String,
}

fn sessions(db: &Path) -> Result<Vec<Session>> {
    let out = Command::new("sqlite3")
        .args(["-readonly", "-json"])
        .arg(db)
        .arg(QUERY)
        .stdin(Stdio::null())
        .output_locked();
    let out = match out {
        Ok(out) if out.status.success() => out,
        Ok(out) => crate::fail!(
            "whooper: sqlite3 could not read {}: {}",
            db.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(e) => crate::fail!("whooper: could not run sqlite3: {e}"),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // sqlite3 prints nothing at all for no rows.
    let rows: Vec<Value> = if text.trim().is_empty() {
        vec![]
    } else {
        serde_json::from_str(&text)?
    };
    let text_of = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_string();
    Ok(rows
        .iter()
        .map(|row| Session {
            id: text_of(row, "id"),
            title: text_of(row, "title").replace('\n', " "),
            created_at: row["created_at"].as_i64().unwrap_or(0),
            prompt: text_of(row, "prompt"),
        })
        .collect())
}

/// The sessions of ids a running devin holds, by their lock files in store. A lock file stays once
/// its devin exits, and macOS reuses process IDs, so the process must run devin.
fn held(store: &Path, ids: &[&str]) -> HashSet<String> {
    let pids: Vec<(String, i64)> = ids
        .iter()
        .filter_map(|id| {
            let lock = store.join("session_locks").join(format!("{id}.lock"));
            let pid = fsx::read_text(&lock)?.trim().parse().ok()?;
            Some((id.to_string(), pid))
        })
        .collect();
    let processes = crate::lock::Processes::of(pids.iter().map(|(_, pid)| *pid));
    pids.into_iter()
        .filter(|(_, pid)| processes.runs_program(*pid, "devin"))
        .map(|(id, _)| id)
        .collect()
}

/// Lists the sessions Whooper's runs left in the user's Devin session store, and with yes deletes
/// them with devin rm.
pub fn clean(yes: bool) -> Result<()> {
    let whooper = Whooper::load()?;
    let store = user_store();
    let db = store.join("sessions.db");
    if !db.is_file() {
        println!("No Devin session store at {}.", db.display());
        return Ok(());
    }
    let records = recorded(&whooper.state);
    let all = sessions(&db)?;
    let whoopers: Vec<(&Session, &str)> = all
        .iter()
        .filter_map(|s| {
            let by_prompt = OPENINGS
                .iter()
                .find(|(_, opening)| s.prompt.starts_with(opening))
                .map(|(kind, _)| *kind);
            Some((s, records.get(&s.id).copied().or(by_prompt)?))
        })
        .collect();
    let ids: Vec<&str> = whoopers.iter().map(|(s, _)| s.id.as_str()).collect();
    let held = held(&store, &ids);
    let kept: HashSet<String> = if devin::uses_user_store(&whooper) {
        crate::ask_workspace::kept_sessions("devin")
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    let shown = crate::clean::shown(&db);
    let (stay, go): (Vec<_>, Vec<_>) = whoopers
        .into_iter()
        .partition(|(s, _)| held.contains(&s.id) || kept.contains(&s.id));
    if go.is_empty() {
        println!("Devin's session list at {shown} holds no session Whooper left to delete.");
    } else {
        println!(
            "Devin's session list at {shown} holds {} that Whooper's runs left:",
            count(go.len())
        );
        for (s, kind) in &go {
            let when = jiff::Timestamp::from_second(s.created_at)
                .map(|t| t.strftime("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            println!("  {when}  {kind:<14}  {}  {}", s.id, s.title);
        }
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, kind) in &go {
            *kinds.entry(kind).or_default() += 1;
        }
        let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
        println!("By job: {}.", kinds.join(", "));
    }
    for (s, _) in &stay {
        let why = if held.contains(&s.id) {
            "a running devin has it open"
        } else {
            "an ask conversation resumes it next"
        };
        println!("Left alone: {} ({why}).", s.id);
    }
    if go.is_empty() {
        return Ok(());
    }
    if !yes {
        println!("Run whooper clean --devin-sessions --yes to delete them.");
        return Ok(());
    }
    let mut failed = vec![];
    for (s, _) in &go {
        let mut command = devin::cli();
        command
            .args(["rm", &s.id, "--force"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Without GitHub credentials, as an agent's environment.
        super::github::seal(&mut command, &whooper, None);
        let removed = command.status_locked().is_ok_and(|status| status.success());
        if !removed {
            failed.push(s.id.as_str());
        }
    }
    println!("Deleted {}.", count(go.len() - failed.len()));
    if !failed.is_empty() {
        crate::fail!("whooper: devin rm could not delete {}", failed.join(", "));
    }
    Ok(())
}

fn count(n: usize) -> String {
    format!("{n} session{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each prompt a session starts with opens with the words OPENINGS has for it, so a session whose
    /// record is gone is still found by its prompt.
    #[test]
    fn whoopers_first_prompts_open_as_openings_say() {
        let prompts = config::root().join("prompts");
        for (kind, opening) in OPENINGS {
            let text = match kind {
                "request" => include_str!("../request.rs").to_string(),
                other => fsx::read_text(&prompts.join(format!("{other}.md"))).unwrap(),
            };
            let found = if kind == "request" {
                text.contains(&format!("\"{opening}"))
            } else {
                text.starts_with(opening)
            };
            assert!(found, "{kind}: {opening}");
        }
    }
}
