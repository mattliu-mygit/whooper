//! Where an ask runs, and what an ask on a provider carries from one message of its conversation to
//! the next.
//!
//! An ask runs where its review did: a new conversation about a review whose agent ran on a provider
//! (run.json's place.ran.agent) runs there, and every later message of a conversation runs where its
//! first did, which its first ask's record names as `place`. A swarm agent's own run goes where
//! `[whooper] swarm` says (src/swarm_place.rs), and its follow-ups follow it. The fix conversation and
//! a capture's run on this Mac: the fix agent pushes with the user's git login, which never goes into
//! a provider's environment, and a capture's frames are read from the Mac's checkout.
//!
//! On a provider each message runs in an environment of its own from the review's setup snapshot,
//! which the review keeps for its asks (src/review/env_place.rs), at level full, the environment being
//! the boundary, and nothing is left there between messages. The conversation's state lives in the
//! run's asks/ folder instead: the CLI's session as <thread>.state.tar.gz, which eevee restores before
//! the CLI and saves after it (eevee's session carry), with the session's id beside it in
//! <thread>.state.json; and what the agent changed in the checkouts as <thread>.workspace.tar.gz, a
//! gzip tar of head.patch and base.patch, which the next message's before command applies over the
//! snapshot's checkouts (env_place::BEFORE_ASK). Builds and services don't carry: the repo's start
//! command runs again for each message. A message holds the conversation's flock, <thread>.state.lock,
//! while it runs, so of two follow-ups sent at once the second resumes what the first saved. A
//! message that was stopped or failed before the CLI ended saves nothing, so the last saved state
//! stays.
//!
//! When the conversation can't go on there, as when the review's snapshot is gone (Remove and
//! whooper clean delete it), the message runs on this Mac, in a checkout folder of the conversation's
//! (src/ask_workspace.rs), from the conversation so far, and says why.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::ask_workspace::Session;
use crate::config::{ReviewPlace, Whooper};
use crate::fsx::{self, Result};
use crate::lock::{self, Flock};
use crate::review::env_place::{Carry, SNAPSHOT_PATH};

/// Where an ask runs: on provider, or, with None, on this Mac, and why on this Mac when its
/// conversation ran on a provider.
pub struct Where {
    pub provider: Option<ReviewPlace>,
    pub why_here: Option<String>,
}

/// Where ask n, whose record is record, of the conversation thread, whose first ask's record is
/// first, about the review whose run directory is run, runs on agent.
pub fn place(
    whooper: &Whooper,
    run: &Path,
    agent: &str,
    record: &Value,
    first: &Value,
    n: u64,
    thread: u64,
) -> Result<Where> {
    let here = Where {
        provider: None,
        why_here: None,
    };
    if record["fixes"].is_u64() || first["fixes"].is_u64() || first["capture"].is_u64() {
        return Ok(here);
    }
    if crate::swarm_place::is_agent(record) {
        return Ok(Where {
            provider: crate::swarm_place::place(whooper, run, agent)?,
            why_here: None,
        });
    }
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let name = match thread == n {
        true => ran["place"]["provider"]
            .as_str()
            .filter(|_| ran["place"]["ran"]["agent"] == "provider"),
        false => first["place"].as_str(),
    };
    let Some(name) = name else {
        return Ok(here);
    };
    let away = |why: String| {
        Ok(Where {
            provider: None,
            why_here: Some(format!(
                "This answer ran on this Mac, not on provider {name}, where the review ran: {why}."
            )),
        })
    };
    let Some(provider) = crate::config::provider_named(name)? else {
        return away("eevee's config no longer names that provider".into());
    };
    let Some(repo) = ran["repo"].as_str() else {
        return away("the review's run.json names no repo".into());
    };
    let Some(path) = whooper.repo(repo)?.environment else {
        return away(format!(
            "[repos.\"{repo}\"] environment names no environment file"
        ));
    };
    let environment = match crate::environment_file::read(&path) {
        Ok(environment) => environment,
        Err(e) => return away(e.message.trim_start_matches("whooper: ").to_string()),
    };
    let place = &ran["place"];
    if place["provider"] != name
        || !place["snapshot"].is_string()
        || !place[SNAPSHOT_PATH].is_string()
    {
        return away(format!(
            "the review's setup snapshot there is gone, as Remove and whooper clean delete it{}",
            match thread == n {
                true => "",
                false => ", so the conversation's earlier edits don't carry here",
            }
        ));
    }
    Ok(Where {
        provider: Some(ReviewPlace {
            provider,
            environment,
        }),
        why_here: None,
    })
}

/// The note an answer starts with when the conversation's earlier edits no longer applied.
pub const STALE: &str = "The conversation's earlier edits no longer apply to the review's checkouts, so this answer started from the PR's head.";

/// A conversation on a provider, held by its flock while one of its messages runs.
pub struct Conversation {
    asks: PathBuf,
    thread: u64,
    _flock: Flock,
}

impl Conversation {
    /// Takes conversation thread of the run whose asks folder is asks, waiting while another of its
    /// messages runs, until deadline; a stop ends the wait.
    pub fn take(asks: &Path, thread: u64, deadline: Instant) -> Result<Conversation> {
        let file = asks.join(format!("{thread}.state.lock"));
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)?;
        match lock::wait_exclusive_for(&file, deadline.saturating_duration_since(Instant::now())) {
            Some(flock) => Ok(Conversation {
                asks: asks.to_path_buf(),
                thread,
                _flock: flock,
            }),
            None if crate::proc::stopping() => Err(crate::proc::stopped()),
            None => crate::fail!(
                "whooper-ask: another message of the conversation took the ask's whole time limit"
            ),
        }
    }

    fn file(&self, suffix: &str) -> PathBuf {
        self.asks.join(format!("{}.{suffix}", self.thread))
    }

    /// The archive of the CLI's session, which eevee restores and saves.
    pub fn state(&self) -> PathBuf {
        self.file("state.tar.gz")
    }

    /// The archive of the checkouts' patches.
    pub fn workspace(&self) -> PathBuf {
        self.file("workspace.tar.gz")
    }

    /// The session the conversation's messages resume when agent ran them, as keep saved it, while
    /// its archive is there.
    pub fn session(&self, agent: &str) -> Option<Session> {
        if !self.state().is_file() {
            return None;
        }
        let record = fsx::read_json(&self.file("state.json"))?;
        if record["agent"] != agent {
            return None;
        }
        Some(Session {
            id: record["id"].as_str()?.to_string(),
            asked_at: record["asked_at"].as_i64().unwrap_or(0),
            drafts: record.get("drafts").cloned(),
        })
    }

    /// What this message carries, staged in work: the session archive to restore when agent ran the
    /// last one, and the patches the last message left, unpacked.
    pub fn carry(&self, agent: &str, work: &Path) -> Result<Carry> {
        let patches = work.join("patches");
        let _ = fs::remove_dir_all(&patches);
        let unpacked = self.workspace().is_file() && unpack(&self.workspace(), &patches).is_ok();
        Ok(Carry {
            restore: self.session(agent).map(|_| self.state()),
            save: work.join("state.tar.gz"),
            patches: unpacked.then_some(patches),
            back: work.join("back"),
        })
    }

    /// Keeps what the message carried in carry, once it ended: the session archive eevee saved, with
    /// the session's id, which agent ran from asked_at, a Unix time in milliseconds, on, and the
    /// review's draft comments then; and the patches that came back. Returns the notes the answer
    /// starts with: that the last message's patches no longer applied, and that this message's
    /// can't carry, whose archive then goes, so the next message starts from the PR's head.
    pub fn keep(
        &self,
        carry: &Carry,
        agent: &str,
        session: Option<String>,
        asked_at: i64,
        drafts: Option<&Value>,
    ) -> Result<Vec<String>> {
        if carry.save.is_file()
            && let Some(id) = session
        {
            fs::rename(&carry.save, self.state())?;
            let record = json!({"agent": agent, "id": id, "asked_at": asked_at, "drafts": drafts});
            fsx::write_file(&self.file("state.json"), &fsx::pretty(&record), false)?;
        }
        let mut notes = Vec::new();
        if carry.back.join("stale").is_file() {
            notes.push(STALE.to_string());
        }
        if let Some(why) = fsx::read_text(&carry.back.join("lost")) {
            let _ = fs::remove_file(self.workspace());
            notes.push(format!(
                "This message's edits to the checkouts don't carry to the conversation's next message, which starts from the PR's head: {}.",
                why.trim().trim_end_matches('.')
            ));
        } else if carry.back.join("head.patch").is_file() {
            let packed = self.file("workspace.tar.gz.new");
            pack(&carry.back, &packed)?;
            fs::rename(&packed, self.workspace())?;
        }
        Ok(notes)
    }
}

/// The patches in an ask's workspace archive.
const PATCHES: [&str; 2] = ["head.patch", "base.patch"];

/// Writes the patches in folder to archive, a gzip tar.
fn pack(folder: &Path, archive: &Path) -> Result<()> {
    let file = fs::File::create(archive)?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        file,
        flate2::Compression::default(),
    ));
    for name in PATCHES {
        let path = folder.join(name);
        if path.is_file() {
            tar.append_path_with_name(&path, name)?;
        }
    }
    tar.into_inner()?.finish()?;
    Ok(())
}

/// The most of a patch unpack takes, eevee's cap on a file a run reads back.
const MOST: u64 = 64 * 1024 * 1024;

/// Unpacks the patches of archive into folder, taking only PATCHES as plain files.
fn unpack(archive: &Path, folder: &Path) -> Result<()> {
    fs::create_dir_all(folder)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(archive)?));
    for entry in tar.entries()? {
        let entry = entry?;
        let name = entry.path()?.display().to_string();
        if entry.header().entry_type().is_file()
            && let Some(name) = PATCHES.iter().find(|p| **p == name)
        {
            let mut bytes = Vec::new();
            entry.take(MOST).read_to_end(&mut bytes)?;
            fs::write(folder.join(name), bytes)?;
        }
    }
    Ok(())
}
