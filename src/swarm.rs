//! whooper swarm: starts several asks about a review at once, each an agent that tries to break the
//! PR from one angle in a checkout of its own (ask_workspace::Pool::Swarm).

use std::fs;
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

/// How many agents a swarm starts when the command does not say.
pub const DEFAULT_AGENTS: usize = 4;

/// How long a started ask has to write its record before whooper swarm gives up on it.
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

/// What an ask record says of the swarm agent it is: its angle and that angle's title.
pub fn record_of(angle: &Angle) -> Value {
    json!({"angle": angle.id, "title": angle.title})
}

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-swarm: {}", message.into()))
}

/// whooper swarm <run-id> [--agents N] [--json]: starts N asks about the review, DEFAULT_AGENTS
/// unless N says, one for each of the first N ANGLES, each `whooper ask <run-id> --swarm <angle>` in a
/// session of its own, so they go on after this command ends, and returns once each has written its
/// record, saying which ask each is. An ask that ends before it wrote one, as when the review still
/// runs, stops the swarm with its reason; the asks started before it go on.
pub fn swarm(args: &[String]) -> Result<()> {
    let usage = || die("usage: whooper swarm <run-id> [--agents N] [--json]");
    let (mut run_id, mut agents, mut as_json) = (None, DEFAULT_AGENTS, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--agents" => {
                let n = rest.next().ok_or_else(usage)?;
                agents = n
                    .parse()
                    .ok()
                    .filter(|n| (1..=ANGLES.len()).contains(n))
                    .ok_or_else(|| {
                        die(format!(
                            "--agents takes a number from 1 to {}, not {n}",
                            ANGLES.len()
                        ))
                    })?;
            }
            "--json" => as_json = true,
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    let run_id = run_id.ok_or_else(usage)?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-swarm")?;
    let me = fsx::me()?;
    let mut started = Vec::new();
    for angle in &ANGLES[..agents] {
        let before: Vec<Value> = known(&run);
        let errors = tempfile::NamedTempFile::new()?;
        let mut command = Command::new(&me);
        command
            .args(["ask", &run_id, "--swarm", angle.id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(errors.reopen()?);
        let mut child = proc::spawn(&mut command)?;
        let waited = Instant::now();
        let n = loop {
            if let Some(n) = new_record(&run, &before, angle) {
                break n;
            }
            if let Some(status) = child.try_wait()? {
                // An ask that answered at once has its record too.
                if let Some(n) = new_record(&run, &before, angle) {
                    break n;
                }
                let said = fs::read_to_string(errors.path()).unwrap_or_default();
                let said = said.trim();
                return Err(die(format!(
                    "the {} agent's ask ended before it started (exit {}){}",
                    angle.id,
                    proc::code(status),
                    if said.is_empty() {
                        String::new()
                    } else {
                        format!(": {said}")
                    }
                )));
            }
            if waited.elapsed() > RECORD_WAIT {
                return Err(die(format!(
                    "the {} agent's ask, process {}, wrote no record in {} s",
                    angle.id,
                    child.id(),
                    RECORD_WAIT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        started.push(json!({"id": n, "angle": angle.id, "title": angle.title}));
    }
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

/// The numbers of the run's saved asks now.
fn known(run: &std::path::Path) -> Vec<Value> {
    crate::ask::ask_files(run)
        .iter()
        .filter_map(|p| crate::ask::read_ask(p))
        .map(|a| a["id"].clone())
        .collect()
}

/// The number of the ask about angle that started since before, once its record is saved.
fn new_record(run: &std::path::Path, before: &[Value], angle: &Angle) -> Option<u64> {
    crate::ask::ask_files(run)
        .iter()
        .filter_map(|p| crate::ask::read_ask(p))
        .find(|a| !before.contains(&a["id"]) && a["swarm"]["angle"] == angle.id)
        .and_then(|a| a["id"].as_u64())
}
