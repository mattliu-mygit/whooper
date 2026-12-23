//! Where an ask runs.
//!
//! An Ask conversation the user starts about a review whose agent ran on a provider (run.json's
//! place.ran.agent) is a chat that runs there too (src/ask_chat.rs): its settings name the provider
//! as it starts (review_provider), and each time its session opens `on` says whether it still can.
//! One whose provider can't run it as it starts runs on this Mac on Whooper's own path (src/ask.rs),
//! saying why (ask_chat::runs_as_chat).
//! A swarm agent's own run goes where `[whooper] swarm` says (src/swarm_place.rs), and its
//! follow-ups follow it, as its first ask's record names as `place`. The fix conversation and a
//! capture's run on this Mac: the fix agent pushes with the user's git login, which never goes into
//! a provider's environment, and a capture's frames are read from the Mac's checkout.
//!
//! On a provider a conversation is one eevee Session in an environment from the review's setup
//! snapshot, which the review keeps for its asks (src/review/env_place.rs), at level full, the
//! environment being the boundary: a chat's, which whooper run's host holds between messages
//! (src/ask_chat.rs), or a swarm agent's, which a host process of its conversation's own holds
//! (src/ask_host.rs). Its follow-ups go to the live session; after [ask] provider_idle_minutes
//! without a message the session closes, its environment deleted, and the next message resumes it,
//! with the agent's edits to the checkouts, in a new one. Builds and services don't carry across:
//! the repo's start command runs again.
//!
//! The review's own snapshot goes as the review ends (a near miss's or a miss's; a hit's review
//! made none), and Remove, whooper clean, and eviction delete what is kept: the conversation's first
//! message then sets up there again, from a dependency store that fits, topping the newest up, or
//! from the image, and keeps that snapshot for the run's later asks (src/swarm_place.rs). When the
//! conversation can't go on there, as when eevee's config no longer names the provider, the message
//! runs on this Mac, in a checkout folder of the conversation's (src/ask_workspace.rs), and says why.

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

impl Where {
    fn here() -> Where {
        Where {
            provider: None,
            why_here: None,
        }
    }
}

/// Where ask n, whose record is record, of the conversation thread, whose first ask's record is
/// first, about the review whose run directory is run, runs on agent: a swarm agent's own run
/// where `[whooper] swarm` says, a follow-up of it where it ran, and any other on this Mac. One
/// whose conversation would run on a provider says why it runs here: its review's provider can no
/// longer run it, which is why it isn't a chat (ask_chat::runs_as_chat), or it ran there before
/// conversations on a provider were chats, and whooper run hasn't converted it to one yet
/// (src/ask_convert.rs).
pub fn place(
    whooper: &Whooper,
    run: &Path,
    agent: &str,
    record: &Value,
    first: &Value,
    n: u64,
    thread: u64,
) -> Result<Where> {
    if record["fixes"].is_u64() || first["fixes"].is_u64() || first["capture"].is_u64() {
        return Ok(Where::here());
    }
    if crate::swarm_place::is_agent(record) {
        return Ok(Where {
            provider: crate::swarm_place::place(whooper, run, agent)?,
            why_here: None,
        });
    }
    let name = match thread == n {
        true => review_provider(run),
        false => first["place"].as_str().map(str::to_string),
    };
    let Some(name) = name else {
        return Ok(Where::here());
    };
    let placed = on(whooper, run, &name, thread != n)?;
    if crate::swarm_place::is_agent(first) {
        return Ok(placed);
    }
    Ok(Where {
        provider: None,
        why_here: Some(placed.why_here.unwrap_or_else(|| format!(
            "This answer ran on this Mac, not on provider {name}, where the conversation ran: a conversation on a provider runs as a chat now, which whooper run makes this one as it next starts."
        ))),
    })
}

/// The provider the agent of the review in run ran on, where a conversation about it runs; None
/// when it ran on this Mac.
pub fn review_provider(run: &Path) -> Option<String> {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    ran["place"]["provider"]
        .as_str()
        .filter(|_| ran["place"]["ran"]["agent"] == "provider")
        .map(str::to_string)
}

/// Where a message of a conversation about the review in run that runs on provider name goes:
/// there, or this Mac, saying why, when it no longer can; later says the conversation ran there
/// before, whose edits then don't carry.
pub fn on(whooper: &Whooper, run: &Path, name: &str, later: bool) -> Result<Where> {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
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
            match later {
                true => ", so the conversation's earlier edits don't carry here",
                false => "",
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
