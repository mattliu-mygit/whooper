//! The writable checkouts an ask's agent works in, so it can run the PR's tests, break a line to see a
//! test fail, and run scripts, as in a normal session at the PR's head: the PR's head and merge base as
//! git worktrees head/ and base/ of the repo's clone, in <cache>/checkouts/<owner>-<repo>/ask-<n>/,
//! or swarm-<n>/ for the asks a swarm starts (Pool), beside the review's checkout folders
//! (src/checkouts.rs), whose put and clean they reuse.
//!
//! A repo has at most SLOTS of them, and SWARM_SLOTS of a swarm's. Each belongs to one conversation, the asks that share a thread,
//! from the first ask that takes it until it goes IDLE unused or another conversation needs a folder
//! and every one is taken; ask.json in the folder names the conversation, when its last ask ended,
//! the agent session its asks run in, and the setup script's variables once ask-setup ran it. A
//! follow-up in the same conversation gets the folder as its last ask left it, with the agent's edits,
//! builds, and databases, and resumes the session, whose paths name the folder's files; a new
//! conversation takes a folder no conversation holds, or else the one its conversation used least
//! recently, runs the old conversation's teardown script when its setup ran, and checks its commits
//! out over what is there, discarding changes and removing untracked and ignored files.
//!
//! While an ask runs, it holds its folder by an exclusive flock, which goes with its process, so a
//! killed ask leaves the folder to its conversation and to the next ask. The agent starts the repo's
//! setup script itself with ask-setup when a test needs its services, such as databases, since most
//! questions need none and the script can take minutes. Whooper runs the teardown script when the user
//! stops an ask, when the folder goes to another conversation, and when whooper run, or the next ask,
//! finds the folder IDLE unused (free_idle). The last two also end the conversation's session, so its
//! next ask starts a new one whose prompt carries the conversation so far.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::lock::{self, Flock};
use crate::proc::{self, Ended};
use eevee_os::spawn::Spawn;

/// How many conversations of one repo have a checkout folder at once. Each holds two worktrees, about
/// 840 MB for example-org/widgets, and possibly its setup script's databases. A constant; make it a setting
/// should the user keep more conversations going at once and see their follow-ups lose their folder.
pub const SLOTS: usize = 2;

/// How many conversations of one repo that Whooper starts itself, a swarm's agents and a change
/// capture's, have a checkout folder at once: swarm-0 to swarm-<SWARM_SLOTS - 1>, apart from the
/// user's ask-<n> folders, so they run beside each other and beside the user's questions without
/// taking a folder from one. As many as a swarm has angles (swarm::ANGLES).
pub const SWARM_SLOTS: usize = 6;

/// Which folders an ask's conversation takes: ask-<n> for the user's own Ask conversations (chats),
/// swarm-<n> for the asks a swarm, a change capture, or the fix agent starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pool {
    Ask,
    Swarm,
}

impl Pool {
    fn prefix(self) -> &'static str {
        match self {
            Pool::Ask => "ask-",
            Pool::Swarm => "swarm-",
        }
    }

    fn slots(self) -> usize {
        match self {
            Pool::Ask => SLOTS,
            Pool::Swarm => SWARM_SLOTS,
        }
    }
}

/// Whether folder, in a repo's checkouts folder, is a conversation's checkout folder of either pool.
fn is_conversation_folder(folder: &Path) -> bool {
    let name = fsx::name_of(folder);
    [Pool::Ask, Pool::Swarm]
        .iter()
        .any(|pool| name.starts_with(pool.prefix()))
}

/// How long a conversation keeps its folder, and its databases running, after its last ask ended.
pub const IDLE: Duration = Duration::from_secs(30 * 60);

/// The file in a folder that names the conversation it belongs to.
pub(crate) const RECORD: &str = "ask.json";

/// The environment variable that names an ask's folder for the commands its agent runs, such as
/// ask-setup.
pub const ENV: &str = "WHOOPER_ASK_WORKSPACE";

/// A checkout folder an ask holds while its agent runs.
pub struct Workspace {
    /// The folder, with no symbolic link in its path.
    pub folder: PathBuf,
    _flock: Flock,
    /// Whether take checked the conversation's commits out in it afresh (prepare), or took the review's
    /// checkout handed over to it, at the head: with none of the commits its agent made before, nor the
    /// fixes carried from an earlier review (fixes::carry).
    fresh: bool,
    /// The fixes restore_fixes could not commit again, each a patch's subject and file.
    unrestored: Vec<String>,
    /// What git am said of the first of them.
    why_unrestored: String,
}

impl Workspace {
    pub fn head(&self) -> PathBuf {
        self.folder.join("head")
    }

    pub fn base(&self) -> PathBuf {
        self.folder.join("base")
    }

    /// The file ask-setup leaves the setup script's KEY=value lines in.
    pub fn setup_env(&self) -> PathBuf {
        self.folder.join("setup.env")
    }

    /// Records that the conversation's ask ended now, which starts its IDLE time, and lets the folder go.
    pub fn done(self) {
        if let Some(mut record) = fsx::read_json(&self.folder.join(RECORD)) {
            record["used_at"] = json!(jiff::Timestamp::now().as_second());
            let _ = eevee_os::fs::write_atomic(
                &self.folder.join(RECORD),
                fsx::pretty(&record).as_bytes(),
                0o600,
            );
        }
    }

    /// The session the conversation's asks run in when agent ran them, as keep_session saved it.
    pub fn session(&self, agent: &str) -> Option<Session> {
        let record = fsx::read_json(&self.folder.join(RECORD))?;
        let session = &record["session"];
        if session["agent"] != agent {
            return None;
        }
        Some(Session {
            id: session["id"].as_str()?.to_string(),
            asked_at: session["asked_at"].as_i64().unwrap_or(0),
            drafts: session.get("drafts").cloned(),
        })
    }

    /// Saves id as the session of the conversation's asks, which agent ran from asked_at, a Unix time in
    /// milliseconds, on, with the review's draft comments then (prompt::draft_comments); a session it
    /// replaces is deleted (agent::forget_session).
    pub fn keep_session(
        &self,
        whooper: &Whooper,
        agent: &str,
        id: &str,
        asked_at: i64,
        drafts: Option<&Value>,
    ) {
        let path = self.folder.join(RECORD);
        let Some(mut record) = fsx::read_json(&path) else {
            return;
        };
        if let Some(old) = record["session"]["id"].as_str()
            && old != id
        {
            crate::agent::forget_session(
                whooper,
                record["session"]["agent"].as_str().unwrap_or(""),
                old,
            );
        }
        record["session"] =
            json!({"agent": agent, "id": id, "asked_at": asked_at, "drafts": drafts});
        let _ = eevee_os::fs::write_atomic(&path, fsx::pretty(&record).as_bytes(), 0o600);
    }

    /// Commits the fixes of run's fix conversation again on the head of a folder take checked out
    /// afresh, as git am does, in the order they apply (fixes::patches_in_order), so a follow-up after
    /// the conversation let its folder go, or another conversation took it, finds its commits on top of
    /// the review's head as before, and its agent's fixes.json naming them (fixes::restore_list). The
    /// first patch that fails stops it; that one and the rest are unrestored, which the prompt names
    /// with why (prompt_section), and fixes.json leaves out, so they no longer count as fixed.
    pub fn restore_fixes(&mut self, run: &Path) {
        if !self.fresh {
            return;
        }
        let head = self.head();
        // What git printed, or the first line of its error output.
        let git = |args: &[&std::ffi::OsStr]| -> std::result::Result<String, String> {
            let out = Command::new("git")
                .arg("-C")
                .arg(&head)
                .args(["-c", "core.hooksPath=/dev/null"])
                // Restored commits are the agent's, never the user's, so a user who signs commits
                // doesn't lose every restore to a signing prompt or a missing key.
                .args(["-c", "commit.gpgsign=false"])
                // As push.rs: no automatic maintenance, which takes minutes on a large clone.
                .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .stdin(Stdio::null())
                .output_locked()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
            } else {
                let err = String::from_utf8_lossy(&out.stderr);
                let line = err
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("failed");
                Err(line.trim().to_string())
            }
        };
        let patches = crate::fixes::patches_in_order(run);
        // Each patch committed again, with its new commit.
        let mut restored = Vec::new();
        for patch in &patches {
            let am = ["am".as_ref(), "--keep-cr".as_ref(), patch.as_os_str()];
            match git(&am).and_then(|_| git(&["rev-parse".as_ref(), "HEAD".as_ref()])) {
                Ok(commit) => restored.push((patch.clone(), commit)),
                Err(why) => {
                    if let Err(abort) = git(&["am".as_ref(), "--abort".as_ref()]) {
                        eprintln!(
                            "whooper-ask: git am --abort failed in {}: {abort}",
                            head.display()
                        );
                    }
                    self.why_unrestored = why;
                    break;
                }
            }
        }
        self.unrestored = patches[restored.len()..]
            .iter()
            .map(|patch| {
                let subject = fsx::read_text(patch)
                    .unwrap_or_default()
                    .lines()
                    .find_map(|l| l.strip_prefix("Subject: "))
                    .map(|s| s.trim_start_matches("[PATCH] ").to_string())
                    .unwrap_or_default();
                format!("{subject} (`{}`)", patch.display())
            })
            .collect();
        crate::fixes::restore_list(run, &head, &restored);
    }

    /// Runs the teardown script when ask-setup ran the setup script, as when the user stops an ask:
    /// the conversation keeps its folder, with the agent's changes, and a later ask runs ask-setup again.
    pub fn tear_down(&self, whooper: &Whooper) {
        tear_down(whooper, &self.folder);
    }
}

/// The sessions agent's conversations keep for their next ask, in every repo's ask folders.
pub fn kept_sessions(agent: &str) -> Vec<String> {
    fsx::entries(&crate::checkouts::checkouts_dir())
        .iter()
        .flat_map(|top| fsx::entries(top))
        .filter(|folder| is_conversation_folder(folder))
        .filter_map(|folder| fsx::read_json(&folder.join(RECORD)))
        .filter(|record| record["session"]["agent"] == agent)
        .filter_map(|record| record["session"]["id"].as_str().map(str::to_string))
        .collect()
}

/// A conversation's agent session: its ID, and when the ask that last ran in it started, as a Unix
/// time in milliseconds, with the review's draft comments then, from which its next ask tells it what
/// changed in the review's record and drafts. A session saved before Whooper kept the drafts has none.
pub struct Session {
    pub id: String,
    pub asked_at: i64,
    pub drafts: Option<Value>,
}

/// The checkout folders of repo in pool, such as ask-0 to ask-<SLOTS - 1>.
fn slots(repo: &str, pool: Pool) -> Vec<PathBuf> {
    let top = crate::checkouts::checkouts_dir().join(repo.replace('/', "-"));
    (0..pool.slots())
        .map(|n| top.join(format!("{}{n}", pool.prefix())))
        .collect()
}

/// The conversation a folder belongs to: its review's run and the conversation's key there, the
/// number of the ask that started an old-format conversation, such as 3, or chat-<id> for an Ask
/// conversation on eevee-chat (src/ask_chat.rs).
fn conversation(run_id: &str, key: &str) -> String {
    format!("{run_id}/{key}")
}

/// Takes the checkout folder of the conversation `key` of run run_id about repo, from pool, with head
/// and merge_base checked out in it: the conversation's own folder as its last ask left it, or another,
/// made ready for it. A fix generation's ask, fixes, first claims the folder a review handed its
/// checkout to for it (hand_over), as it is. Waits while every folder of the pool is held by a running
/// ask, as when the user asks a third question at once with SLOTS 2; a stop ends the wait.
#[allow(clippy::too_many_arguments)]
pub fn take(
    whooper: &Whooper,
    repo: &str,
    run: &Path,
    run_id: &str,
    key: &str,
    head: &str,
    merge_base: &str,
    pool: Pool,
    fixes: Option<u64>,
) -> Result<Workspace> {
    free_idle(whooper);
    let owner = conversation(run_id, key);
    let folders = slots(repo, pool);
    for folder in &folders {
        fs::create_dir_all(folder)?;
    }
    loop {
        let owned_by = |folder: &Path| {
            fsx::read_json(&folder.join(RECORD))
                .and_then(|r| r["conversation"].as_str().map(str::to_string))
        };
        if let Some(folder) = folders
            .iter()
            .find(|f| owned_by(f).as_deref() == Some(&owner))
        {
            // Another ask of the conversation, such as a retry while the first still runs, holds it
            // until it ends.
            if let Some(flock) = lock::try_exclusive(folder)? {
                return Ok(Workspace {
                    folder: fs::canonicalize(folder)?,
                    _flock: flock,
                    fresh: false,
                    unrestored: Vec::new(),
                    why_unrestored: String::new(),
                });
            }
        } else if let Some(folder) = folders.iter().find(|f| reserved_for(f, run_id, fixes)) {
            // The review's checkout, with its packages and services, becomes the conversation's.
            if let Some(flock) = lock::try_exclusive(folder)? {
                // free_idle or another run's hand_over may have taken it before the flock; then the
                // loop looks again, and takes a folder as any conversation does.
                if !reserved_for(folder, run_id, fixes) {
                    continue;
                }
                let path = folder.join(RECORD);
                let mut record = fsx::read_json(&path).unwrap_or_default();
                if let Some(object) = record.as_object_mut() {
                    object.remove("reserved");
                }
                record["conversation"] = json!(owner);
                record["run"] = json!(run);
                record["head_sha"] = json!(head);
                record["merge_base"] = json!(merge_base);
                record["used_at"] = json!(jiff::Timestamp::now().as_second());
                eevee_os::fs::write_atomic(&path, fsx::pretty(&record).as_bytes(), 0o600)?;
                return Ok(Workspace {
                    folder: fs::canonicalize(folder)?,
                    _flock: flock,
                    fresh: true,
                    unrestored: Vec::new(),
                    why_unrestored: String::new(),
                });
            }
        } else {
            for folder in by_last_use(&folders) {
                if let Some(flock) = lock::try_exclusive(folder)? {
                    let workspace = Workspace {
                        folder: fs::canonicalize(folder)?,
                        _flock: flock,
                        fresh: true,
                        unrestored: Vec::new(),
                        why_unrestored: String::new(),
                    };
                    prepare(whooper, &workspace, repo, run, &owner, head, merge_base)?;
                    return Ok(workspace);
                }
            }
        }
        proc::check()?;
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Whether hand_over reserved folder for fix generation fixes of run run_id.
fn reserved_for(folder: &Path, run_id: &str, fixes: Option<u64>) -> bool {
    fixes.is_some_and(|n| {
        fsx::read_json(&folder.join(RECORD))
            .is_some_and(|r| r["reserved"] == json!({"run_id": run_id, "fixes": n}))
    })
}

/// The folders, one no conversation holds first, then the one whose conversation used it least recently.
fn by_last_use(folders: &[PathBuf]) -> Vec<&PathBuf> {
    let mut order: Vec<(i64, &PathBuf)> = folders
        .iter()
        .map(|f| {
            let used = fsx::read_json(&f.join(RECORD))
                .map_or(i64::MIN, |r| r["used_at"].as_i64().unwrap_or(0));
            (used, f)
        })
        .collect();
    order.sort();
    order.into_iter().map(|(_, f)| f).collect()
}

/// How long hand_over waits for the clone's flock before the review lets its checkout go as usual.
const HAND_OVER_WAIT: Duration = Duration::from_secs(60);

/// The variables a review gives its setup script, rather than those the script leaves in setup.env.
const SCRIPT_VARS: [&str; 7] = [
    "WHOOPER_RUN_ID",
    "WHOOPER_RUN",
    "WHOOPER_HEAD",
    "WHOOPER_BASE",
    "WHOOPER_CHANGED",
    "WHOOPER_SETUP_ENV",
    "GOCACHE",
];

/// Hands the review run_id's checkout, slot, to the conversation of its fix generation fixes, which
/// saves that ask the checkout and the setup script's minutes: moves slot's worktrees, as git worktree
/// move, with their installed packages, to a swarm folder no ask holds, the one used least recently,
/// letting its old conversation go as take does, and reserves the folder for that ask (take). setup_env
/// is the environment the review's setup script ran with, empty when none ran; the folder records it
/// as ask-setup does, with the paths of the folder's own head, base, changed.txt, and setup.env, so
/// its services stop as an ask's do (let_go), and leaves the script's own lines in setup.env for the
/// agent. A reservation no ask claims within IDLE is let go as an idle conversation is (free_idle).
/// Returns the folder; an error, such as every folder held, leaves the slot as it was but for a
/// worktree git moved.
pub fn hand_over(
    whooper: &Whooper,
    repo: &str,
    run_id: &str,
    fixes: u64,
    slot: &crate::checkouts::Slot,
    setup_env: &[(String, String)],
) -> Result<PathBuf> {
    let clone = whooper.repo(repo)?.clone;
    let folders = slots(repo, Pool::Swarm);
    for folder in &folders {
        fs::create_dir_all(folder)?;
    }
    let mut taken = None;
    // With every other folder held, this may take one reserved for another run, whose fix ask then
    // prepares a folder of its own (take).
    for folder in by_last_use(&folders) {
        if let Some(flock) = lock::try_exclusive(folder)? {
            taken = Some((fs::canonicalize(folder)?, flock));
            break;
        }
    }
    let Some((folder, _flock)) = taken else {
        return Err(Exit::new(
            1,
            format!("whooper: every swarm checkout folder of {repo} is in use"),
        ));
    };
    let_go(whooper, &folder);
    {
        let _held = lock::clone_write_for(&clone.join(".git"), HAND_OVER_WAIT)
            .ok_or_else(|| Exit::new(1, format!("whooper: {} stayed busy", clone.display())))?;
        crate::checkouts::move_tree(&clone, &slot.head(), &folder.join("head"))?;
        crate::checkouts::move_tree(&clone, &slot.base(), &folder.join("base"))?;
    }
    for name in ["setup.env", "changed.txt", "setup.log", "teardown.log"] {
        let _ = fs::remove_file(folder.join(name));
    }
    let shown = |name: &str| folder.join(name).display().to_string();
    let mut env = serde_json::Map::new();
    let mut lines = String::new();
    for (key, value) in setup_env {
        let value = match key.as_str() {
            "WHOOPER_HEAD" | "WHOOPER_BASE" => shown(&key["WHOOPER_".len()..].to_lowercase()),
            "WHOOPER_CHANGED" => {
                let _ = fs::copy(value, folder.join("changed.txt"));
                shown("changed.txt")
            }
            "WHOOPER_SETUP_ENV" => shown("setup.env"),
            _ => value.clone(),
        };
        if !SCRIPT_VARS.contains(&key.as_str()) {
            lines += &format!("{key}='{}'\n", value.replace('\'', r"'\''"));
        }
        env.insert(key.clone(), json!(value));
    }
    let set_up = !setup_env.is_empty();
    if set_up {
        eevee_os::fs::write_atomic(&folder.join("setup.env"), lines.as_bytes(), 0o600)?;
    }
    let record = json!({
        "reserved": {"run_id": run_id, "fixes": fixes},
        "repo": repo,
        "run": whooper.state.join("runs").join(run_id),
        "used_at": jiff::Timestamp::now().as_second(),
        "session": null,
        "setup": if set_up { json!({"env": env}) } else { Value::Null },
    });
    eevee_os::fs::write_atomic(&folder.join(RECORD), fsx::pretty(&record).as_bytes(), 0o600)?;
    Ok(folder)
}

/// whooper hand-over <run-id> <n> [--env KEY=value]...: checks the review's head and merge base out in
/// a review checkout folder, as a review does, and hands it to fix generation n (hand_over), with the
/// variables as its setup script's environment; prints the folder. For tests, until reviews hand
/// their checkouts over themselves.
pub fn hand_over_command(run_id: &str, fixes: u64, env: &[String]) -> Result<()> {
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, run_id, "whooper-hand-over")?;
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().unwrap_or_default().to_string();
    let repo = text("repo");
    let clone = whooper.repo(&repo)?.clone;
    let slot = crate::checkouts::take(&repo)?;
    {
        let _held = lock::clone_write(&clone.join(".git"))?;
        crate::checkouts::put(&clone, &slot.head(), &text("head_sha"), true)?;
        crate::checkouts::put(&clone, &slot.base(), &text("merge_base"), true)?;
    }
    let env: Vec<(String, String)> = env
        .iter()
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let folder = hand_over(&whooper, &repo, run_id, fixes, &slot, &env)?;
    println!("{}", folder.display());
    Ok(())
}

/// Lets folder go at once (let_go), with its services, while hand_over's reservation for fix
/// generation fixes of run run_id holds it still, as when that generation's ask failed to start; one
/// an ask claimed or holds stays.
pub fn release(whooper: &Whooper, folder: &Path, run_id: &str, fixes: u64) {
    if let Ok(Some(_held)) = lock::try_exclusive(folder)
        && reserved_for(folder, run_id, Some(fixes))
    {
        let_go(whooper, folder);
    }
}

/// Makes the folder ready for a new conversation: the old one's teardown script, when its setup ran,
/// then the commits checked out over what is there, under the clone's flock, as a review's checkouts.
fn prepare(
    whooper: &Whooper,
    workspace: &Workspace,
    repo: &str,
    run: &Path,
    owner: &str,
    head: &str,
    merge_base: &str,
) -> Result<()> {
    let folder = &workspace.folder;
    let_go(whooper, folder);
    let clone = whooper.repo(repo)?.clone;
    // No packages carry over: an ask runs the setup script only when a test needs its services, so
    // nothing would bring an old conversation's installs up to date for this PR.
    {
        let _held = lock::clone_write(&clone.join(".git"))?;
        crate::checkouts::put(&clone, &workspace.head(), head, false)?;
        crate::checkouts::put(&clone, &workspace.base(), merge_base, false)?;
    }
    for name in ["setup.env", "changed.txt", "setup.log", "teardown.log"] {
        let _ = fs::remove_file(folder.join(name));
    }
    let record = json!({
        "conversation": owner,
        "repo": repo,
        "run": run,
        "head_sha": head,
        "merge_base": merge_base,
        "used_at": jiff::Timestamp::now().as_second(),
        "session": null,
        "setup": null,
    });
    eevee_os::fs::write_atomic(&folder.join(RECORD), fsx::pretty(&record).as_bytes(), 0o600)?;
    Ok(())
}

/// Runs the repo's teardown script with the variables the setup script ran with, when ask-setup ran
/// it in folder, and records that it no longer did. What it prints goes to teardown.log in folder; one
/// that fails or runs over its limit is recorded, so the page's Processes tab can run it again
/// (src/cleanups.rs).
fn tear_down(whooper: &Whooper, folder: &Path) {
    let Some(mut record) = fsx::read_json(&folder.join(RECORD)) else {
        return;
    };
    let Some(env) = record["setup"]["env"].as_object().cloned() else {
        return;
    };
    let script = record["repo"]
        .as_str()
        .and_then(|repo| whooper.repo(repo).ok())
        .and_then(|r| r.teardown);
    if let Some(script) = script {
        let env: Vec<(String, String)> = env
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
            .collect();
        let log = folder.join("teardown.log");
        // A stop does not cut the teardown short: it removes what the setup script started.
        if let Some(why) = crate::cleanups::run(whooper, &script, &env, &log) {
            let top = folder.parent().map(fsx::name_of).unwrap_or_default();
            let run_id = record["run"].as_str().map(|r| fsx::name_of(Path::new(r)));
            crate::cleanups::record(
                &crate::cleanups::Failed {
                    id: format!(
                        "ask-{top}-{}-{}",
                        fsx::name_of(folder),
                        jiff::Timestamp::now().as_second()
                    ),
                    kind: "ask",
                    repo: record["repo"].as_str().unwrap_or_default(),
                    pr: None,
                    run_id: run_id.as_deref().unwrap_or_default(),
                    script: &script,
                    env: &env,
                    folder,
                    log: &log,
                },
                &why,
            );
        }
    }
    record["setup"] = Value::Null;
    let _ =
        eevee_os::fs::write_atomic(&folder.join(RECORD), fsx::pretty(&record).as_bytes(), 0o600);
}

/// Ends the conversation folder belongs to: runs its teardown script when its setup ran, deletes its
/// agent session, and forgets it.
fn let_go(whooper: &Whooper, folder: &Path) {
    tear_down(whooper, folder);
    if let Some(record) = fsx::read_json(&folder.join(RECORD))
        && let Some(id) = record["session"]["id"].as_str()
    {
        crate::agent::forget_session(
            whooper,
            record["session"]["agent"].as_str().unwrap_or(""),
            id,
        );
    }
    let _ = fs::remove_file(folder.join(RECORD));
}

/// Lets go every folder of every repo whose conversation's last ask ended, or that a review handed
/// over (hand_over), more than IDLE ago and that no ask holds (let_go), so the folder holds no service and goes to the next conversation first, and
/// the conversation's next ask starts a new session. The worktrees stay as they are
/// until the next conversation checks out its commits over them.
pub fn free_idle(whooper: &Whooper) {
    let now = jiff::Timestamp::now().as_second();
    for top in fsx::entries(&crate::checkouts::checkouts_dir()) {
        for folder in fsx::entries(&top) {
            if !is_conversation_folder(&folder) {
                continue;
            }
            let Some(record) = fsx::read_json(&folder.join(RECORD)) else {
                continue;
            };
            let used = record["used_at"].as_i64().unwrap_or(0);
            if now - used < IDLE.as_secs() as i64 {
                continue;
            }
            if let Ok(Some(_held)) = lock::try_exclusive(&folder) {
                let_go(whooper, &folder);
            }
        }
    }
}

/// whooper ask-setup [teardown]: runs the repo's setup script for the ask's checkout folder, which the
/// agent's environment names in WHOOPER_ASK_WORKSPACE, with the variables a review's setup script gets:
/// WHOOPER_RUN_ID, unique to the conversation, for naming containers, WHOOPER_RUN, the review's run
/// directory, WHOOPER_HEAD and WHOOPER_BASE, the folder's worktrees, WHOOPER_CHANGED, and
/// WHOOPER_SETUP_ENV, setup.env in the folder, where the script leaves KEY=value lines for the
/// commands that use its services. It passes on what the script prints, then says how to use those
/// lines, and exits with the script's code. A setup that ran already in the conversation only says so.
/// teardown runs the teardown script now. The folder records the variables before the script runs, so
/// the teardown script runs later even for a setup that failed halfway.
pub fn ask_setup(args: &[String]) -> Result<()> {
    let die = |message: String| Exit::new(1, format!("whooper-ask-setup: {message}"));
    let folder = std::env::var_os(ENV)
        .map(PathBuf::from)
        .filter(|f| f.join(RECORD).is_file())
        .ok_or_else(|| {
            die(format!(
                "{ENV} names no ask checkout folder; only an ask's agent runs this"
            ))
        })?;
    let teardown = match args {
        [] => false,
        [word] if word == "teardown" => true,
        _ => return Err(die("usage: ask-setup [teardown]".into())),
    };
    proc::catch_signals();
    let whooper = Whooper::load()?;
    let path = folder.join(RECORD);
    let mut record = fsx::read_json(&path).unwrap_or_default();
    let env_file = folder.join("setup.env");
    let how = format!(
        "Run each command that uses them with the lines loaded, such as: set -a; . '{}'; set +a; go test ./...",
        env_file.display()
    );
    if teardown {
        if record["setup"].is_null() {
            println!(
                "The setup script has not run in this workspace, so there is nothing to tear down."
            );
        } else {
            tear_down(&whooper, &folder);
            print!(
                "{}",
                fsx::read_text(&folder.join("teardown.log")).unwrap_or_default()
            );
            println!("Ran the teardown script.");
        }
        return Ok(());
    }
    if !record["setup"].is_null() {
        println!(
            "The setup script already ran in this workspace; its lines are in {}:\n{}\n{how}",
            env_file.display(),
            fsx::read_text(&env_file).unwrap_or_default().trim_end()
        );
        return Ok(());
    }
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_string();
    let repo = text("repo");
    let Some(script) = whooper.repo(&repo)?.setup else {
        println!("{repo} has no setup script in Whooper's config, so there is nothing to start.");
        return Ok(());
    };
    let clone = whooper.repo(&repo)?.clone;
    let changed = crate::review::changed_files(&clone, &text("merge_base"), &text("head_sha"))?;
    fs::write(folder.join("changed.txt"), changed)?;
    fs::write(&env_file, "")?;
    let shown = |p: PathBuf| p.display().to_string();
    let env = json!({
        // Names the conversation's containers apart from every review's and every other conversation's.
        "WHOOPER_RUN_ID": format!("ask-{}", text("conversation").replace('/', "-")),
        "WHOOPER_RUN": text("run"),
        "WHOOPER_HEAD": shown(folder.join("head")),
        "WHOOPER_BASE": shown(folder.join("base")),
        "WHOOPER_CHANGED": shown(folder.join("changed.txt")),
        "WHOOPER_SETUP_ENV": shown(env_file.clone()),
        "GOCACHE": shown(whooper.go_cache()),
    });
    record["setup"] = json!({"env": env});
    eevee_os::fs::write_atomic(&path, fsx::pretty(&record).as_bytes(), 0o600)?;
    let mut command = Command::new(&script);
    command
        .envs(
            env.as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k, v.as_str().unwrap_or_default())),
        )
        .stdin(Stdio::null());
    let mut child = proc::spawn(&mut command)?;
    let code = match proc::wait(&mut child, None) {
        Ended::Exited(code) => code,
        _ => return Err(proc::stopped()),
    };
    if code != 0 {
        return Err(Exit::new(
            code,
            format!(
                "whooper-ask-setup: {} failed with exit code {code}; see its output above. ask-setup teardown removes what it started.",
                script.display()
            ),
        ));
    }
    let lines = fsx::read_text(&env_file).unwrap_or_default();
    if lines.trim().is_empty() {
        println!("The setup script ran and left no variables.");
    } else {
        println!(
            "The setup script ran. Its lines are in {}:\n{}\n{how}",
            env_file.display(),
            lines.trim_end()
        );
    }
    Ok(())
}

/// The section an ask's prompt gives before the stack: the folder the agent works in, or why it has
/// none.
pub fn prompt_section(taken: &std::result::Result<Workspace, String>, has_setup: bool) -> String {
    let mut lines = vec![String::new(), "## Your workspace".into(), String::new()];
    match taken {
        Ok(workspace) => {
            lines.push(format!(
                "Your working directory, `{}`, is a git worktree of Whooper's clone at the PR's head, and `{}` one at its merge base. Both are yours for this conversation: build, run the tests, add a test, break a line to see a test fail, and run scripts there. Your changes stay for this conversation's follow-ups and are discarded once it ends.",
                workspace.head().display(),
                workspace.base().display()
            ));
            if has_setup {
                lines.push(String::new());
                lines.push(format!(
                    "When a test needs the services the repository's setup script starts, such as databases, run `ask-setup` once. It runs the setup script for this workspace, prints what it started, and leaves the variables those services need in `{}`. Whooper stops the services once the conversation ends; `ask-setup teardown` stops them sooner.",
                    workspace.setup_env().display()
                ));
            }
            if !workspace.unrestored.is_empty() {
                lines.push(String::new());
                lines.push(format!(
                    "Whooper checked the PR out afresh for this conversation and committed its fixes again on the head, but these fixes did not apply (git am: {}), so their commits are missing and Whooper left them out of your fixes.json; make them again: {}.",
                    workspace.why_unrestored,
                    workspace.unrestored.join("; ")
                ));
            }
        }
        Err(why) => lines.push(format!(
            "Whooper could not check the PR out for you, so you have no workspace: {why}. Read the code with `ask-read pr` instead."
        )),
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reservation_is_only_its_runs_generations() {
        let folder = tempfile::tempdir().unwrap();
        let record = json!({"reserved": {"run_id": "r1", "fixes": 1}});
        fs::write(folder.path().join(RECORD), record.to_string()).unwrap();
        assert!(reserved_for(folder.path(), "r1", Some(1)));
        assert!(!reserved_for(folder.path(), "r2", Some(1)));
        assert!(!reserved_for(folder.path(), "r1", Some(2)));
        assert!(!reserved_for(folder.path(), "r1", None));
        fs::remove_file(folder.path().join(RECORD)).unwrap();
        assert!(!reserved_for(folder.path(), "r1", Some(1)));
    }
}
