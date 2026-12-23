//! whooper swarm: starts several asks about a review at once, each an agent that tries to break the
//! PR from one angle in a checkout of its own (ask_workspace::Pool::Swarm).

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::proc;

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

/// A capture's agent (whooper capture), which is no angle of the swarm's, but runs as a swarm's agent
/// does, in a swarm checkout on the swarm's AI and model, and is labeled with this title.
pub const CAPTURE: Angle = Angle {
    id: "capture",
    title: "Change capture",
    focus: "",
};

/// A fix agent (whooper fixes), which runs as a capture's does, labeled with this title.
pub const FIXES: Angle = Angle {
    id: "fixes",
    title: "Fixes",
    focus: "",
};

/// How many agents a swarm starts when the command does not say.
pub const DEFAULT_AGENTS: usize = 4;

/// How long a started ask has to write its record before whooper swarm gives up on it;
/// proc::give_up_after scales it in the tests.
const RECORD_WAIT: Duration = Duration::from_secs(60);

/// What every swarm agent's brief asks after its angle.
const RULES: &str = "Work in your workspace at the PR's head, with its merge base beside it: build, run the tests, write new tests or scripts, and run them; start the repo's services with ask-setup when a test needs them. Other agents attack other angles at the same time, each in a workspace of its own, so stay on yours.

Report each break you reproduced, most serious first: what breaks and for whom, the exact command or test that shows it with the output you got, what should happen instead, and the changed line that causes it, as path:line. Put each test you wrote in your answer as code. Then list what you suspect but could not reproduce, each with why you suspect it. If nothing broke, say so and list what you tried. Push, post, and comment nowhere.";

pub fn angle(id: &str) -> Option<&'static Angle> {
    ANGLES.iter().find(|a| a.id == id)
}

/// The question a swarm agent's ask asks: break the PR from angle's side.
pub fn brief(angle: &Angle) -> String {
    format!(
        "Swarm mode: try to break this pull request. Your angle: {}. {}\n\n{RULES}",
        angle.title, angle.focus
    )
}

/// What an ask record says of the swarm agent it is: its angle and that angle's title, and the AI,
/// model, and time limit it runs on, which its conversation's follow-ups and retries keep. A model of
/// None runs on the AI's own default, and a limit of None on [ask] timeout_minutes.
pub fn record_of(angle: &Angle, ai: &str, model: Option<&str>, minutes: Option<f64>) -> Value {
    json!({"angle": angle.id, "title": angle.title, "ai": ai, "model": model, "timeout_minutes": minutes})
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

    /// The settings these options lay over the config for the swarm's asks (config::OVERLAY): the
    /// AI as [jobs] swarm, the model as every AI's swarm_model, the limit as [swarm] timeout_minutes.
    fn overlay(&self) -> Value {
        let mut overlay = json!({});
        if let Some(ai) = &self.ai {
            overlay["jobs"] = json!({"swarm": ai});
        }
        if let Some(model) = &self.model {
            overlay["agents"] = crate::agent::Agent::ALL
                .iter()
                .map(|agent| (agent.name().to_string(), json!({"swarm_model": model})))
                .collect::<serde_json::Map<String, Value>>()
                .into();
        }
        if let Some(minutes) = self.minutes {
            overlay["swarm"] = json!({"timeout_minutes": minutes});
        }
        overlay
    }
}

/// whooper swarm <run-id> [--agents N] [--angles a,b] [--ai AI] [--model M] [--timeout MIN] [--json]:
/// starts N asks about the review, [swarm] agents unless N says, one for each of the first N angles,
/// [swarm] angles unless --angles says, each `whooper ask <run-id> --swarm <angle>` in a session of
/// its own, so they go on after this command ends, and returns once each has written its record,
/// saying which ask each is. --ai, --model, and --timeout reach the asks as settings over the config
/// (Options::overlay). An ask that ends before it wrote one, as when the review still runs, stops the
/// swarm with its reason; the asks started before it go on.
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
    let reviewed_by = fsx::read_json(&run.join("run.json"))
        .and_then(|r| r["agent"].as_str().map(str::to_string))
        .unwrap_or_else(|| whooper.agent("review"));
    let agent = options
        .ai
        .clone()
        .unwrap_or_else(|| whooper.agent_on_review("swarm", &reviewed_by));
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
            .map(|a| format!("ask {} ({})", a["id"], a["title"].as_str().unwrap_or("")))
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

/// Starts the swarm's asks on run (whooper swarm), returning {id, angle, title} of each.
pub fn start(whooper: &Whooper, run: &Path, run_id: &str, options: &Options) -> Result<Vec<Value>> {
    let (agents, angles) = agents_and_angles(whooper, options)?;
    let mut started = Vec::new();
    for angle in angles[..agents].iter().filter_map(|id| angle(id)) {
        let n = start_ask(
            run,
            run_id,
            &["--swarm".to_string(), angle.id.to_string()],
            options,
            angle.id,
            |ask| ask["swarm"]["angle"] == angle.id,
        )?;
        started.push(json!({"id": n, "angle": angle.id, "title": angle.title}));
    }
    Ok(started)
}

/// Starts `whooper ask <run-id> <args>` in a session of its own, with options' settings laid over
/// the config, and returns the number of the ask once its record shows, the first new one mine
/// matches; an ask that ends before, or writes no record in RECORD_WAIT, fails with why, naming it
/// as name.
pub fn start_ask(
    run: &Path,
    run_id: &str,
    args: &[String],
    options: &Options,
    name: &str,
    mine: impl Fn(&Value) -> bool,
) -> Result<u64> {
    // Over any settings this command itself runs with, as under whooper review-local-work.
    let mut overlay = std::env::var(crate::config::OVERLAY)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Value::Object(own) = options.overlay() {
        crate::config::lay_over(&mut overlay, &own);
    }
    let before: Vec<Value> = known(run);
    let new_record = || {
        crate::ask::ask_files(run)
            .iter()
            .filter_map(|p| crate::ask::read_ask(p))
            .find(|a| !before.contains(&a["id"]) && mine(a))
            .and_then(|a| a["id"].as_u64())
    };
    // The ask's own error output, which becomes asks/<n>.whooper.log once its record names n, so what
    // it prints after it started, such as the error a crash ends it with, stays (ask::whooper_log).
    let asks = run.join("asks");
    fs::create_dir_all(&asks)?;
    let errors = tempfile::Builder::new()
        .prefix(".starting-")
        .suffix(".whooper.log")
        .tempfile_in(&asks)?;
    let kept = |errors: tempfile::NamedTempFile, n: u64| {
        let _ = errors.persist(crate::ask::whooper_log(&asks, n));
        n
    };
    let mut command = Command::new(fsx::me()?);
    command
        .args(["ask", run_id])
        .args(args)
        .env(crate::config::OVERLAY, Value::Object(overlay).to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(errors.reopen()?);
    let mut child = proc::spawn(&mut command)?;
    let waited = Instant::now();
    loop {
        if let Some(n) = new_record() {
            return Ok(kept(errors, n));
        }
        if let Some(status) = child.try_wait()? {
            // An ask that answered at once has its record too.
            if let Some(n) = new_record() {
                return Ok(kept(errors, n));
            }
            let said = fs::read_to_string(errors.path()).unwrap_or_default();
            let said = said.trim();
            return Err(die(format!(
                "the {name} agent's ask ended before it started (exit {}){}",
                proc::code(status),
                if said.is_empty() {
                    String::new()
                } else {
                    format!(": {said}")
                }
            )));
        }
        if waited.elapsed() > proc::give_up_after(RECORD_WAIT) {
            return Err(die(format!(
                "the {name} agent's ask, process {}, wrote no record in {} s",
                child.id(),
                proc::give_up_after(RECORD_WAIT).as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The numbers of the run's saved asks now.
fn known(run: &std::path::Path) -> Vec<Value> {
    crate::ask::ask_files(run)
        .iter()
        .filter_map(|p| crate::ask::read_ask(p))
        .map(|a| a["id"].clone())
        .collect()
}
