//! A swarm on a provider: where eevee's config names a provider for `[whooper] swarm`, each swarm
//! agent's ask (src/ask.rs) runs its agent in an environment of its own on that provider, made from
//! the repo's environment file as a review's agent step is (src/review/env_place.rs), while its
//! record, its GitHub reads, and its answer stay on this Mac. Its conversation is one eevee session
//! there, which the conversation's host holds (src/ask_host.rs), so a follow-up goes to the same
//! environment, or resumes in a new one from the same snapshot after a pause (src/ask_place.rs).
//!
//! A swarm's agents share one setup snapshot: the review's, when the review ran on the same
//! provider, which keeps its snapshot once it ends, else one the first agent makes as a review does,
//! with the checkouts and the repo's setup command in a setup environment of its own, while the
//! swarm's other agents wait for it. run.json's place records the snapshot, the image's PATH the
//! setup saw, and the processes that use it (snapshot_users), the asks on a provider among them
//! (start_ask): each adds itself before it reads or makes the snapshot and takes itself out as it
//! ends (release). The snapshot stays for the run's asks until the review is removed or cleaned
//! (src/clean.rs), which leaves it alone while a process uses it; a process that is gone, as one a
//! SIGKILL ended, no longer counts.
//!
//! Each agent runs as a review's agent step does: from the snapshot, holding only its CLI's login
//! secret, reaching only the environment file's review_network hosts, after the repo's start
//! command, in /workspace/head, at its AI's review_level (env_place::check_level refuses what can't
//! run there), with the review's record at /whooper/run and GitHub read through the broker's bridge.
//! Its output streams back only through eevee's line redactor, and its edits to the checkouts through
//! eevee's redaction at each save; nothing else of the environment comes back. Its environments carry
//! the labels owner, product=whooper, run, job=swarm, angle, ask (the conversation's number), and
//! phase (setup or swarm). A stop of its ask stops the conversation's host, whose session saves and
//! deletes its environment, then starts whooper clean --run <id> --ask <n>, which deletes what is left
//! (src/clean.rs).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eevee_sandbox::types::SnapshotId;
use serde_json::{Value, json};

use crate::config::{ReviewPlace, Whooper};
use crate::fsx::{self, Exit, Result};
use crate::lock::{self, Flock};
use crate::proc;
use crate::review::env_place::{self, Carry, Job, Place, SNAPSHOT_ARCHIVES, SNAPSHOT_PATH, Step};

/// The file in the run directory whose flock one process at a time holds while it reads or changes
/// the snapshot's users, and while it makes the snapshot.
const LOCK: &str = ".swarm-snapshot.lock";
/// The key of run.json's place that says who uses the snapshot.
const USERS: &str = "snapshot_users";
/// The key of run.json's place that keeps why the swarm's last setup failed, and when, in Unix
/// milliseconds, so the agents that waited for it fail with its error rather than run it again.
const SETUP_FAILED: &str = "swarm_setup_failed";
/// How long a release waits for the flock, a stop notwithstanding; a release that can't get it
/// leaves its process ID, which counts as gone once the process is.
const RELEASE_WAIT: Duration = Duration::from_secs(30);

/// Whether the ask record is a swarm agent's own run, which runs where `[whooper] swarm` says: its
/// first ask, or a retry of it, rather than a follow-up, a capture's, or a fix agent's.
pub fn is_agent(record: &Value) -> bool {
    record["swarm"]["angle"]
        .as_str()
        .is_some_and(|angle| crate::swarm::angle(angle).is_some())
}

/// Where the swarm agents of run run: None on this Mac, else the provider eevee's config names for
/// `[whooper] swarm` with the repo's environment file (for_repo).
pub fn place(whooper: &Whooper, run: &Path, agent: &str) -> Result<Option<ReviewPlace>> {
    if crate::config::provider_for("swarm")?.is_none() {
        return Ok(None);
    }
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let Some(repo) = ran["repo"].as_str() else {
        crate::fail!(
            "whooper-swarm: {} names no repo, which a swarm on a provider needs for its environment file",
            run.join("run.json").display()
        )
    };
    for_repo(whooper, repo, agent)
}

/// Where a swarm of repo on agent runs: None on this Mac, else the provider eevee's config names for
/// `[whooper] swarm` with the repo's environment file, refusing a repo without one and an agent
/// eevee can't run there at its review_level (env_place::check_level).
pub fn for_repo(whooper: &Whooper, repo: &str, agent: &str) -> Result<Option<ReviewPlace>> {
    let Some(chosen) = whooper.place_for("swarm", repo, &whooper.repo(repo)?)? else {
        return Ok(None);
    };
    env_place::check_level(
        agent,
        whooper.review_level(agent),
        &chosen.provider.name,
        "swarm",
    )?;
    Ok(Some(chosen))
}

/// The prompt's workspace section for a swarm agent or another ask on provider name, in place of the
/// section of an ask's checkout folder (ask_workspace::prompt_section); start says the environment file has a
/// start command, and idle is [ask] provider_idle_minutes.
pub fn prompt_section(name: &str, start: bool, setup_log: &str, idle: f64) -> String {
    let services = match start {
        true => {
            " The environment's start command ran before you started, so the services the repository's tests need are up."
        }
        false => "",
    };
    format!(
        "\n## Your workspace\n\nYou run in an environment of your own on provider {name}, not on Whooper's Mac, so none of the user's settings, MCP servers, or sessions load. Your working directory, `{}`, is a checkout of the PR's head, and `{}` one of its merge base, after the repository's setup ran there: build, run the tests, add a test, break a line to see a test fail, and run scripts.{services} What the setup printed is in `{}/{setup_log}`. `ask-setup` and `ask-read pr` are not there; use `ask-read git` to read other commits. The review's record is in `{}`. The environment stays while the conversation goes on; after {} without a message Whooper pauses it and deletes it, and the next message starts a new one. What you change in the two checkouts carries across a pause, but builds, running processes, and the services the start command runs don't, so put each test you wrote in your answer too.\n",
        env_place::HEAD_AT,
        env_place::BASE_AT,
        env_place::RUN_AT,
        env_place::RUN_AT,
        match idle == 1.0 {
            true => "1 minute".to_string(),
            false => format!("{} minutes", crate::fsx::number(idle)),
        }
    )
}

/// The prompt's text with this Mac's path of run directory replaced by the environment's.
pub fn shown(text: &str, run: &Path) -> String {
    text.replace(&run.display().to_string(), env_place::RUN_AT)
}

/// A swarm agent's or an ask's use of its provider: the place, and the step its agent runs as.
/// Dropping it ends the agent's use: what of its own the provider still lists goes, and it takes
/// itself out of the snapshot's users.
pub struct Agent {
    place: Option<Place>,
    run: PathBuf,
    pub step: Step,
    pub provider: String,
    pub start: bool,
    /// The file in the run directory that keeps what the snapshot's setup printed.
    pub setup_log: &'static str,
}

impl Agent {
    /// Leaves the clean a stop starts to the end of the agent's use (Place::reap_at_end).
    pub fn reap_at_end(&self) {
        if let Some(place) = &self.place {
            place.reap_at_end();
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if let Some(place) = self.place.take() {
            place.reap_if_stopping();
            place.end_agent();
            release(&self.run, std::process::id() as i64);
        }
    }
}

/// Starts swarm agent ask n of the run whose run directory is run, at angle, on chosen, within
/// deadline: adds this process to the users of the run's snapshot, makes the snapshot when there is
/// none, as a review's setup does, and returns the agent's step from it, carrying carry, with the
/// staging in work.
#[allow(clippy::too_many_arguments)]
pub fn start(
    whooper: &Whooper,
    chosen: ReviewPlace,
    run: &Path,
    n: u64,
    angle: &str,
    work: &Path,
    deadline: Instant,
    carry: Carry,
) -> Result<Agent> {
    let name = chosen.provider.name.clone();
    let start = chosen.environment.start.is_some();
    let run_id = fsx::name_of(run);
    let asked_at = jiff::Timestamp::now().as_millisecond();
    let held = lock_until(run, deadline)?;
    let recorded = place_of(run);
    // A setup that failed while this agent waited for it failed for this agent too.
    if let Some(error) = recorded[SETUP_FAILED]["error"]
        .as_str()
        .filter(|_| recorded[SETUP_FAILED]["at"].as_i64() >= Some(asked_at))
    {
        crate::fail!("whooper-swarm: the swarm's setup failed in another agent's ask: {error}")
    }
    // run.json keeps one provider's records: another's that still has something to delete stays
    // for whooper clean, under that provider's name, rather than be lost.
    if let Some(other) = recorded["provider"].as_str().filter(|p| *p != name)
        && (recorded["snapshot"].is_string()
            || recorded["environments"]
                .as_array()
                .is_some_and(|e| !e.is_empty()))
    {
        crate::fail!(
            "whooper-swarm: run.json's place still records what this run made on provider {other}, and the swarm runs on {name}; run whooper clean --yes with eevee's config naming {other}, then start the swarm again"
        )
    }
    let limit = deadline.saturating_duration_since(Instant::now());
    let mut place = Place::start(
        chosen,
        Job::Swarm {
            angle: angle.to_string(),
            ask: n,
        },
        &whooper.state,
        &run_id,
        run,
        work,
        limit,
    )
    .map_err(|e| reworded(e, "whooper-swarm"))?;
    let me = std::process::id() as i64;
    // This process uses the snapshot before anything is made, so whooper clean leaves the run alone.
    env_place::update_place(run, &name, |p| {
        let users = p.entry(USERS).or_insert_with(|| json!([]));
        if let Some(list) = users.as_array_mut() {
            list.push(json!(me));
        }
    })?;
    let made = match (
        recorded["snapshot"].as_str(),
        recorded[SNAPSHOT_PATH].as_str(),
        recorded["provider"] == name,
    ) {
        // A review that started from a dependency store: its agents start from the store too.
        (None, _, true) if crate::stores::recorded(&whooper.state, &recorded).is_some() => {
            from_store(whooper, &mut place, run, &recorded)
        }
        (Some(id), Some(path), true) => {
            place.use_snapshot(
                SnapshotId(id.to_string()),
                path.to_string(),
                recorded[SNAPSHOT_ARCHIVES] == true,
            );
            Ok(())
        }
        // A snapshot recorded without the image's PATH is one a review, or a swarm's setup, left
        // before Whooper recorded it: whooper clean's, which this swarm deletes for its own.
        (Some(id), None, true) => match delete_snapshot(place.provider(), &SnapshotId(id.into())) {
            true => {
                env_place::drop_snapshot(run, &name)?;
                make_snapshot(whooper, &mut place, run)
            }
            false => Err(Exit::new(
                1,
                format!(
                    "whooper-swarm: run.json records a snapshot, {id}, that an earlier review or swarm left, which the provider couldn't delete; run whooper clean --yes, then start the swarm again"
                ),
            )),
        },
        _ => make_snapshot(whooper, &mut place, run),
    };
    // A stop or a provider with no room is no failure of the setup's, which the next agent tries.
    let _ = env_place::update_place(run, &name, |p| match &made {
        Ok(()) => {
            p.remove(SETUP_FAILED);
        }
        Err(e) if e.code == proc::stopped().code || e.code == env_place::QUOTA => {}
        Err(e) => {
            p.insert(
                SETUP_FAILED.into(),
                json!({"error": e.message.trim_start_matches("whooper-review: ").trim_start_matches("whooper-swarm: "),
                       "at": jiff::Timestamp::now().as_millisecond()}),
            );
        }
    });
    drop(held);
    if let Err(e) = made {
        place.end_agent();
        release(run, me);
        return Err(reworded(e, "whooper-swarm"));
    }
    env_place::note_ran(run, &name, "swarm", "provider");
    let skills = crate::skills::of_run(&whooper.values, run);
    let step = place.swarm_step(&skills, carry);
    let setup_log = match run.join(env_place::SWARM_SETUP_LOG).is_file() {
        true => env_place::SWARM_SETUP_LOG,
        false => "setup.log",
    };
    Ok(Agent {
        setup_log,
        place: Some(place),
        run: run.to_path_buf(),
        step,
        provider: name,
        start,
    })
}

/// Starts place's environments from the dependency store the review whose run directory is run
/// started from, as its run.json's place, recorded, says, checking out its head and merge base.
fn from_store(whooper: &Whooper, place: &mut Place, run: &Path, recorded: &Value) -> Result<()> {
    let Some((snapshot, commit, path)) = crate::stores::recorded(&whooper.state, recorded) else {
        crate::fail!("whooper-swarm: the review's dependency store is gone")
    };
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let (Some(repo), Some(head), Some(base)) = (text("repo"), text("head_sha"), text("merge_base"))
    else {
        crate::fail!("whooper-swarm: the review's run.json names no repo, head, or merge base")
    };
    let clone = whooper.repo(repo)?.clone;
    let pack = crate::stores::checkout_pack(&clone, &commit, head, base).map_err(|why| {
        Exit::new(
            1,
            format!("whooper-swarm: couldn't make the checkout from the review's dependency store: {why}"),
        )
    })?;
    place.use_store(&snapshot, &path, &pack, head, base)
}

/// Makes the swarm's snapshot in place, as a review's setup does, of the head and merge base run.json
/// names from the repo's clone; prepare records it with the image's PATH.
fn make_snapshot(whooper: &Whooper, place: &mut Place, run: &Path) -> Result<()> {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let (Some(repo), Some(head), Some(base)) = (text("repo"), text("head_sha"), text("merge_base"))
    else {
        crate::fail!("whooper-swarm: the review's run.json names no repo, head, or merge base")
    };
    // As a review's setup, which reads the commits from the clone with git fetch, without its lock.
    let clone = whooper.repo(repo)?.clone;
    // The setup's lines go to no progress file: a swarm's has no setup step of its own.
    place.prepare(&clone, head, base, true, &|_| {})?;
    Ok(())
}

/// Starts ask n, of the run whose run directory is run, on chosen, from the snapshot its run.json
/// records with the image's PATH (src/ask_place.rs), within deadline: adds this process to the
/// snapshot's users, so whooper clean leaves it alone, and returns the ask's step, carrying carry,
/// with the staging in work. Fails when run.json no longer records the snapshot, as when a clean
/// deleted it meanwhile.
#[allow(clippy::too_many_arguments)]
pub fn start_ask(
    whooper: &Whooper,
    chosen: ReviewPlace,
    run: &Path,
    n: u64,
    work: &Path,
    deadline: Instant,
    carry: Carry,
) -> Result<Agent> {
    let name = chosen.provider.name.clone();
    let start = chosen.environment.start.is_some();
    let held = lock_until(run, deadline)?;
    let recorded = place_of(run);
    let store = crate::stores::recorded(&whooper.state, &recorded).is_some();
    let archived = recorded[SNAPSHOT_ARCHIVES] == true;
    let own = match (
        recorded["snapshot"].as_str(),
        recorded[SNAPSHOT_PATH].as_str(),
        recorded["provider"] == name.as_str(),
    ) {
        (Some(id), Some(path), true) => Some((id.to_string(), path.to_string())),
        (None, _, true) if store => None,
        _ => crate::fail!(
            "whooper-ask: the review's setup snapshot on provider {name} is gone, so the ask can't run there"
        ),
    };
    let limit = deadline.saturating_duration_since(Instant::now());
    let mut place = Place::start(
        chosen,
        Job::Ask { ask: n },
        &whooper.state,
        &fsx::name_of(run),
        run,
        work,
        limit,
    )
    .map_err(|e| reworded(e, "whooper-ask"))?;
    let me = std::process::id() as i64;
    env_place::update_place(run, &name, |p| {
        let users = p.entry(USERS).or_insert_with(|| json!([]));
        if let Some(list) = users.as_array_mut() {
            list.push(json!(me));
        }
    })?;
    let used = match own {
        Some((id, path)) => {
            place.use_snapshot(SnapshotId(id), path, archived);
            Ok(())
        }
        None => from_store(whooper, &mut place, run, &recorded),
    };
    drop(held);
    if let Err(e) = used {
        place.end_agent();
        release(run, me);
        return Err(reworded(e, "whooper-ask"));
    }
    let skills = crate::skills::of_run(&whooper.values, run);
    let step = place.ask_step(&skills, carry);
    Ok(Agent {
        setup_log: "setup.log",
        place: Some(place),
        run: run.to_path_buf(),
        step,
        provider: name,
        start,
    })
}

/// A provider's message, said by whooper-review, as command's.
fn reworded(mut e: Exit, command: &str) -> Exit {
    if let Some(rest) = e.message.strip_prefix("whooper-review: ") {
        e.message = format!("{command}: {rest}");
    }
    e
}

/// Deletes snapshot id on provider, saying whether it is gone.
fn delete_snapshot(provider: &eevee_sandbox::client::Provider, id: &SnapshotId) -> bool {
    match provider.delete_snapshot(id) {
        Err(e) if e.kind != eevee_sandbox::error::ErrorKind::NotFound => {
            eprintln!(
                "whooper-swarm: couldn't delete the swarm's snapshot {}, which run.json keeps for whooper clean: {e}",
                id.0
            );
            false
        }
        _ => true,
    }
}

/// run.json's place, or null.
fn place_of(run: &Path) -> Value {
    fsx::read_json(&run.join("run.json")).unwrap_or_default()["place"].clone()
}

/// The flock on run's LOCK, waited for until deadline; a stop ends the wait.
fn lock_until(run: &Path, deadline: Instant) -> Result<Flock> {
    let file = run.join(LOCK);
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)?;
    match lock::wait_exclusive_for(&file, deadline.saturating_duration_since(Instant::now())) {
        Some(held) => Ok(held),
        None if proc::stopping() => Err(proc::stopped()),
        None => crate::fail!(
            "whooper-swarm: another swarm agent's setup on the provider took the whole time limit"
        ),
    }
}

/// Whether process pid still runs a whooper ask or a whooper review-local, as a user of the snapshot
/// does; a process that exists counts too when ps couldn't say what it runs, so a failed ps never
/// deletes a snapshot in use.
fn live(processes: &lock::Processes, pid: i64) -> bool {
    // SAFETY: kill with signal 0 only asks whether the process exists.
    let exists = pid > 0 && pid <= i32::MAX as i64 && unsafe { libc::kill(pid as i32, 0) } == 0;
    exists
        && (processes.is_empty()
            || processes.runs(pid, "whooper-ask")
            || processes.runs(pid, "whooper-review-local"))
}

/// Whether a process still uses the snapshot run.json's place records, so whooper clean leaves the
/// run's environments alone.
pub fn in_use(place: &Value) -> bool {
    let users: Vec<i64> = place[USERS]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let processes = lock::Processes::of(users.iter().copied());
    users.iter().any(|&pid| live(&processes, pid))
}

/// Takes process me out of the users of run's snapshot, with those that are gone, under the flock.
/// The snapshot stays for the run's asks until the review is removed or cleaned (src/clean.rs).
pub fn release(run: &Path, me: i64) {
    let file = run.join(LOCK);
    let deadline = Instant::now() + RELEASE_WAIT;
    // A stop doesn't end this wait, which a stopped agent's cleanup makes.
    let _held = loop {
        match lock::try_exclusive(&file) {
            Ok(Some(held)) => break held,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => return,
        }
    };
    let place = place_of(run);
    let Some(name) = place["provider"].as_str() else {
        return;
    };
    let users: Vec<i64> = place[USERS]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter(|&pid| pid != me)
        .collect();
    let processes = lock::Processes::of(users.iter().copied());
    let left: Vec<i64> = users
        .into_iter()
        .filter(|&pid| live(&processes, pid))
        .collect();
    let _ = env_place::update_place(run, name, |p| match left.is_empty() {
        true => {
            p.remove(USERS);
        }
        false => {
            p.insert(USERS.into(), json!(left));
        }
    });
}
