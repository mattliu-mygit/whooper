//! Where an ask runs.
//!
//! An ask runs where its review did: a new conversation about a review whose agent ran on a provider
//! (run.json's place.ran.agent) runs there, and every later message of a conversation runs where its
//! first did, which its first ask's record names as `place`. A swarm agent's own run goes where
//! `[whooper] swarm` says (src/swarm_place.rs), and its follow-ups follow it. The fix conversation and
//! a capture's run on this Mac: the fix agent pushes with the user's git login, which never goes into
//! a provider's environment, and a capture's frames are read from the Mac's checkout.
//!
//! On a provider a conversation is one eevee Session in an environment from the review's setup
//! snapshot, which the review keeps for its asks (src/review/env_place.rs), at level full, the
//! environment being the boundary, held between messages by a host process of the conversation's own
//! (src/ask_host.rs). Its follow-ups go to the live session; after [ask] provider_idle_minutes without
//! a message the session pauses, its environment deleted, and the next message resumes it, with the
//! agent's edits to the checkouts, in a new one. Builds and services don't carry across a pause: the
//! repo's start command runs again.
//!
//! The review's own snapshot goes as the review ends (a near miss's or a miss's; a hit's review
//! made none), and Remove, whooper clean, and eviction delete what is kept: the conversation's first
//! message then sets up there again, from a dependency store that fits, topping the newest up, or
//! from the image, and keeps that snapshot for the run's later asks (src/swarm_place.rs). When the
//! conversation can't go on there, as when eevee's config no longer names the provider, the message
//! runs on this Mac, in a checkout folder of the conversation's (src/ask_workspace.rs), from the
//! conversation so far, and says why, and the conversation's host, if one runs, stops.

use std::path::Path;

use serde_json::Value;

use crate::config::{ReviewPlace, Whooper};
use crate::fsx::{self, Result};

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
    // The review's snapshot, or the dependency store it started from, may be gone: the ask then
    // sets up there again (src/swarm_place.rs).
    if ran["place"]["provider"] != name {
        return away(format!(
            "the review's record there is gone{}",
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
