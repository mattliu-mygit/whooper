//! whooper swarm: starts several agents on a review at once, each a chat (src/ask_chat.rs) that tries
//! to break the PR from one angle, in a checkout of its own (ask_workspace::Pool::Swarm) or on the
//! provider eevee's config names for `[whooper] swarm` (src/swarm_place.rs).

use std::path::Path;

use serde_json::{Value, json};

use crate::ask_chat::{Job, Kind};
use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};

/// One way a swarm's agent attacks the PR: its name in records and on the command line, its title on
/// the page, and what its brief asks it to try.
pub struct Angle {
    pub id: &'static str,
    pub title: &'static str,
    focus: &'static str,
}

/// The angles a swarm's agents take, the first --agents of them, in this order.
pub const ANGLES: [Angle; 6] = [
    Angle {
        id: "inputs",
        title: "Edge-case inputs",
        focus: "Feed the changed code the inputs its author likely did not try: empty, missing, null, huge, negative, zero, duplicate, malformed, and non-ASCII values, and values right at each limit the code checks.",
    },
    Angle {
        id: "failures",
        title: "Failure paths",
        focus: "Make what the changed code depends on fail: errors, timeouts, partial writes, a dependency that is down or slow, a retry, a cancel halfway. Check what the code leaves behind and what the caller sees.",
    },
    Angle {
        id: "concurrency",
        title: "Concurrency and ordering",
        focus: "Run the changed code at the same time as itself and as the code around it: parallel calls, repeated calls, events out of order, a restart in the middle. Look for races, lost updates, double work, and deadlocks.",
    },
    Angle {
        id: "callers",
        title: "Callers and stored data",
        focus: "Check everything that already uses what the PR changes: each caller, data stored in the old shape, old clients and configs, an upgrade or a rollback while the old version still runs.",
    },
    Angle {
        id: "trust",
        title: "Trust boundaries",
        focus: "Treat every input that crosses a trust boundary as hostile: injection into queries, shells, paths, and templates; permission checks a caller can skip; secrets that leak into logs or errors; input that exhausts memory, disk, or time.",
    },
    Angle {
        id: "tests",
        title: "The PR's own tests",
        focus: "Find out what the PR's tests miss: change the new code so it is wrong in a way that matters, one change at a time, and see whether a test fails; find behavior the PR adds that no test pins down.",
    },
];

/// How many agents a swarm starts when the command does not say.
pub const DEFAULT_AGENTS: usize = 4;

/// What every swarm agent's brief asks after its angle.
const RULES: &str = "Work in your workspace at the PR's head, with its merge base beside it: build, run the tests, write new tests or scripts, and run them; start the repo's services with ask-setup when a test needs them. Other agents attack other angles at the same time, each in a workspace of its own, so stay on yours.

Report each break you reproduced, most serious first: what breaks and for whom, the exact command or test that shows it with the output you got, what should happen instead, and the changed line that causes it, as path:line. Put each test you wrote in your answer as code. Then list what you suspect but could not reproduce, each with why you suspect it. If nothing broke, say so and list what you tried. Push, post, and comment nowhere.";

pub fn angle(id: &str) -> Option<&'static Angle> {
    ANGLES.iter().find(|a| a.id == id)
}

/// The first message of a swarm agent's chat: break the PR from angle's side.
pub fn brief(angle: &Angle) -> String {
    format!(
        "Swarm mode: try to break this pull request. Your angle: {}. {}\n\n{RULES}",
        angle.title, angle.focus
    )
}

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-swarm: {}", message.into()))
}

/// The options of whooper swarm, which whooper review-local-work passes on for its --swarm.
#[derive(Default)]
pub struct Options {
    pub agents: Option<usize>,
    pub angles: Option<Vec<String>>,
    pub ai: Option<String>,
    pub model: Option<String>,
    pub minutes: Option<f64>,
}

impl Options {
    /// Takes the option arg, one of --agents, --angles, --ai, --model, and --timeout, with its value
    /// from rest, under the name `prefix` adds (such as --swarm-ai for "swarm-"); false for any other
    /// arg.
    pub fn take<'a>(
        &mut self,
        prefix: &str,
        arg: &str,
        rest: &mut impl Iterator<Item = &'a String>,
    ) -> Result<bool> {
        let Some(name) = arg.strip_prefix("--").and_then(|a| a.strip_prefix(prefix)) else {
            return Ok(false);
        };
        if !["agents", "angles", "ai", "model", "timeout"].contains(&name) {
            return Ok(false);
        }
        let value = rest
            .next()
            .ok_or_else(|| die(format!("{arg} needs a value")))?;
        match name {
            "agents" => {
                self.agents = Some(
                    value
                        .parse()
                        .ok()
                        .filter(|n| (1..=ANGLES.len()).contains(n))
                        .ok_or_else(|| {
                            die(format!(
                                "{arg} takes a number from 1 to {}, not {value}",
                                ANGLES.len()
                            ))
                        })?,
                );
            }
            "angles" => {
                let list: Vec<String> = value.split(',').map(|a| a.trim().to_string()).collect();
                if let Some(bad) = list.iter().find(|a| angle(a).is_none()) {
                    return Err(die(format!(
                        "no swarm angle {bad}; the angles are {}",
                        ANGLES.map(|a| a.id).join(", ")
                    )));
                }
                self.angles = Some(list);
            }
            "ai" => {
                if crate::agent::Agent::from_name(value).is_none() {
                    return Err(die(format!(
                        "{arg} takes {}, not {value}",
                        crate::agent::names()
                    )));
                }
                self.ai = Some(value.clone());
            }
            "model" => self.model = Some(value.clone()),
            _ => {
                self.minutes = Some(
                    value
                        .parse()
                        .ok()
                        .filter(|&n: &f64| n > 0.0 && n <= crate::config::MAX_ASK_MINUTES)
                        .ok_or_else(|| {
                            die(format!(
                                "{arg} takes a number of minutes above 0, at most {}, not {value}",
                                crate::config::MAX_ASK_MINUTES
                            ))
                        })?,
                );
            }
        }
        Ok(true)
    }

    /// The job of kind these options start: on their AI, model, and time limit, else the swarm's,
    /// [jobs] swarm's AI with its swarm_model and [swarm] timeout_minutes. The fix agent has its own
    /// model and limit (fixes::launch).
    pub fn job(&self, whooper: &Whooper, kind: Kind) -> Job {
        let agent = self.ai.clone().unwrap_or_else(|| whooper.agent("swarm"));
        Job {
            kind,
            model: self.model.clone().or_else(|| whooper.swarm_model(&agent)),
            minutes: self.minutes.or(whooper.limits.swarm_timeout),
            agent,
        }
    }
}

/// whooper swarm <run-id> [--agents N] [--angles a,b] [--ai AI] [--model M] [--timeout MIN] [--json]:
/// starts N agents on the review, [swarm] agents unless N says, one for each of the first N angles,
/// [swarm] angles unless --angles says, each a chat whose brief a host runs after this command ends
/// (ask_chat::start_job), saying which chat each is. --ai, --model, and --timeout replace the
/// swarm's settings for these agents (Options::job). A chat that can't start, as when the review
/// still runs, stops the swarm with its reason; the agents started before it go on.
pub fn swarm(args: &[String]) -> Result<()> {
    let usage = || {
        die(
            "usage: whooper swarm <run-id> [--agents N] [--angles a,b] [--ai AI] [--model M] [--timeout MIN] [--json]",
        )
    };
    let (mut run_id, mut options, mut as_json) = (None, Options::default(), false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => as_json = true,
            _ if options.take("", arg, &mut rest)? => {}
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    let run_id = run_id.ok_or_else(usage)?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-swarm")?;
    // A swarm on a provider that can't run there is refused before any agent starts.
    let agent = options.ai.clone().unwrap_or_else(|| whooper.agent("swarm"));
    crate::swarm_place::place(&whooper, &run, &agent)?;
    let started = start(&whooper, &run, &run_id, &options)?;
    if as_json {
        println!(
            "{}",
            fsx::pretty(&json!({"run_id": run_id, "asks": started}))
        );
    } else {
        let names: Vec<String> = started
            .iter()
            .map(|a| {
                format!(
                    "chat {} ({})",
                    a["chat"].as_str().unwrap_or(""),
                    a["title"].as_str().unwrap_or("")
                )
            })
            .collect();
        println!(
            "Started {} agents trying to break the PR: {}.",
            started.len(),
            names.join(", ")
        );
    }
    Ok(())
}

/// How many agents a swarm on options starts and the angles they take, from options or else the
/// [swarm] settings, refusing more agents than angles, since each agent takes an angle of its own;
/// without a number of agents, fewer angles start one agent each.
pub fn agents_and_angles(whooper: &Whooper, options: &Options) -> Result<(usize, Vec<String>)> {
    let angles = options
        .angles
        .clone()
        .unwrap_or_else(|| whooper.limits.swarm_angles.clone());
    let agents = options
        .agents
        .unwrap_or(whooper.limits.swarm_agents.min(angles.len()));
    if agents > angles.len() {
        return Err(die(format!(
            "{agents} agents need {agents} angles, and only {} are chosen: {}",
            angles.len(),
            angles.join(", ")
        )));
    }
    Ok((agents, angles))
}

/// Starts the swarm's agents on run (whooper swarm), returning {chat, angle, title} of each.
pub fn start(whooper: &Whooper, run: &Path, run_id: &str, options: &Options) -> Result<Vec<Value>> {
    let (agents, angles) = agents_and_angles(whooper, options)?;
    let mut started = Vec::new();
    for angle in angles[..agents].iter().filter_map(|id| angle(id)) {
        let kind = Kind::Swarm {
            angle: angle.id.to_string(),
        };
        let chat = crate::ask_chat::start_job(
            &whooper.state,
            run,
            run_id,
            options.job(whooper, kind),
            &brief(angle),
        )
        .map_err(|e| {
            Exit::new(
                e.code,
                e.message.replacen("whooper-ask:", "whooper-swarm:", 1),
            )
        })?;
        started.push(json!({"chat": chat.as_str(), "angle": angle.id, "title": angle.title}));
    }
    Ok(started)
}
