//! A swarm on a provider: where eevee's config names a provider for `[whooper] swarm`, each swarm
//! agent's ask (src/ask.rs) runs its agent in an environment of its own on that provider, made from
//! the repo's environment file as a review's agent step is (src/review/env_place.rs), while its
//! record, its GitHub reads, and its answer stay on this Mac. Its conversation is one eevee session
//! there, which the conversation's host holds (src/ask_host.rs), so a follow-up goes to the same
//! environment, or resumes in a new one from the same snapshot after a pause (src/ask_place.rs).
//!
//! A swarm's agents share one setup snapshot: the review's, while a process that uses it, such as
//! review-local-work waiting to start the swarm (hold), kept the review from deleting it as it ended
//! (end_review); one an earlier ask or agent of the run kept; a dependency store that fits the PR;
//! else one the first agent makes as the review would now (set_up_again), topping up the repo's
//! newest store or from the image, with the checkouts and the repo's setup command in a setup
//! environment of its own, while the swarm's other agents wait for it. run.json's place records the
//! snapshot, the image's PATH the setup saw, and the processes that use it (snapshot_users), the
//! asks on a provider among them (start_ask): each adds itself before it reads or makes the
//! snapshot and takes itself out as it ends (release), the last deleting the review's own snapshot
//! when the review ended meanwhile (ENDED_REVIEWS). A snapshot an ask or an agent made stays for the
//! run's later asks until the review is removed or cleaned (src/clean.rs), or [review]
//! store_budget_gb's eviction deletes it (src/stores.rs), each of which leaves it alone while a
//! process uses it; a process that is gone, as one a SIGKILL ended, no longer counts.
//!
//! Each agent runs as a review's agent step does: from the snapshot, holding only its CLI's login
//! secret, reaching only the environment file's work_network hosts, after the repo's start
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
/// The key of run.json's place that says the review whose snapshot it is ended while an ask or a
/// swarm agent used it, so the last of them to end deletes it (release).
pub const ENDED_REVIEWS: &str = "snapshot_review_ended";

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
    /// An ask's use of its review's kept sandbox (src/kept.rs), where its agent runs.
    lease: Option<crate::kept::Lease>,
}

impl Agent {
    /// Counts a message of the conversation as activity in the kept sandbox it runs in, if any.
    pub fn touch(&self) {
        if let Some(lease) = &self.lease {
            crate::kept::touch(lease.state(), &lease.id);
        }
    }

    /// Leaves the clean a stop starts to the end of the agent's use (Place::reap_at_end).
    pub fn reap_at_end(&self) {
        if let Some(place) = &self.place {
            place.reap_at_end();
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // The kept sandbox's /workspace goes back to root, its steps' and checks' copies to
        // their users, as after a review's agent (env_place::GIVE_BACK).
        if self.lease.is_some() {
            self.step.give_back(true);
        }
        drop(self.lease.take());
        if let Some(place) = self.place.take() {
            place.reap_if_stopping();
            place.end_agent();
            release(&self.run, std::process::id() as i64);
        }
    }
}

/// Starts swarm agent ask n of the run whose run directory is run, at angle, on chosen, its agent on
/// the AI agent, within deadline: adds this process to the users of the run's snapshot, makes the
/// snapshot when there is none, as a review's setup does, and returns the agent's step from it,
/// carrying carry, with the staging in work.
#[allow(clippy::too_many_arguments)]
pub fn start(
    whooper: &Whooper,
    chosen: ReviewPlace,
    agent: &str,
    run: &Path,
    n: u64,
    angle: &str,
    work: &Path,
    deadline: Instant,
    carry: Carry,
    progress: &dyn Fn(&str),
) -> Result<Agent> {
    let name = chosen.provider.name.clone();
    let start = chosen.environment.file.start.is_some();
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
        agent,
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
            used_now(run, &name);
            Ok(())
        }
        // A snapshot recorded without the image's PATH is one a review, or a swarm's setup, left
        // before Whooper recorded it: whooper clean's, which this swarm deletes for its own.
        (Some(id), None, true) => match delete_snapshot(place.provider(), &SnapshotId(id.into())) {
            true => {
                env_place::drop_snapshot(run, &name)?;
                set_up_again(whooper, &mut place, run, &recorded, progress)
            }
            false => Err(Exit::new(
                1,
                format!(
                    "whooper-swarm: run.json records a snapshot, {id}, that an earlier review or swarm left, which the provider couldn't delete; run whooper clean --yes, then start the swarm again"
                ),
            )),
        },
        _ => set_up_again(whooper, &mut place, run, &recorded, progress),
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
        lease: None,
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

/// Readies place for a swarm agent or an ask of the review whose run directory is run, whose
/// run.json place is recorded, when the review left no snapshot for it, as a near miss's or a
/// miss's review deletes its own as it ends, or the store it started from is gone: as the review
/// would start now (stores::lookup), from a store that fits, with no setup; topping the repo's
/// newest store up, as a near miss's review does, and from the image when that fails; or setting up
/// from the image. A setup is snapshotted, and run.json records the snapshot, with its size, for
/// the run's later asks, which eevee's [stores] budget_gb's eviction counts. progress gets a line
/// saying what it does and about how long it takes.
fn set_up_again(
    whooper: &Whooper,
    place: &mut Place,
    run: &Path,
    recorded: &Value,
    progress: &dyn Fn(&str),
) -> Result<()> {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let (Some(repo), Some(head), Some(base)) = (text("repo"), text("head_sha"), text("merge_base"))
    else {
        crate::fail!("whooper-swarm: the review's run.json names no repo, head, or merge base")
    };
    // As a review's setup, which reads the commits from the clone with git fetch, without its lock.
    let clone = whooper.repo(repo)?.clone;
    let found = crate::stores::lookup(
        &whooper.state,
        &place.name,
        repo,
        place.environment(),
        &clone,
        head,
        base,
    );
    let about = setup_minutes(recorded)
        .map(|n| format!(", about {}", fsx::plural(n as usize, "minute", "minutes")))
        .unwrap_or_default();
    // The setup's lines go to no progress file: a swarm's or an ask's has no setup step of its own.
    match found {
        Some(crate::stores::Lookup::Hit(store, pack)) => {
            progress(&format!(
                "Starting from the repo's dependency store of {}, which fits the review's head",
                &store.commit[..store.commit.len().min(12)]
            ));
            place.use_store(&store.snapshot, &store.path, &pack, head, base)
        }
        Some(crate::stores::Lookup::Near(store, pack, why)) => {
            progress(&format!(
                "Setting up the review's environment again{about}: its snapshot is gone, so the setup tops up the repo's dependency store of {} ({why})",
                &store.commit[..store.commit.len().min(12)]
            ));
            match place.prepare_near(&clone, head, base, &store, &pack, &|_| {}) {
                Ok(_) => Ok(()),
                Err(e) if !proc::stopping() && place.setup_time_left() => {
                    let reason = e.message.trim_start_matches("whooper-review: ").to_string();
                    progress(&format!(
                        "The top-up failed, so the setup runs from the image: {reason}"
                    ));
                    place.prepare(&clone, head, base, true, &|_| {}).map(|_| ())
                }
                Err(e) => Err(e),
            }
        }
        _ => {
            progress(&format!(
                "Setting up the review's environment again{about}: its snapshot is gone, so the setup runs from the image"
            ));
            place.prepare(&clone, head, base, true, &|_| {}).map(|_| ())
        }
    }
}

/// About how many minutes the review's own setup took, from the parts run.json's place notes.
fn setup_minutes(recorded: &Value) -> Option<u64> {
    let seconds: f64 = [
        "setup_create",
        "setup_checkouts",
        "setup_command",
        "setup_archive_and_check",
        "setup_snapshot",
    ]
    .iter()
    .filter_map(|k| recorded["seconds"][k].as_f64())
    .sum();
    (seconds > 0.0).then(|| ((seconds / 60.0).ceil() as u64).max(1))
}

/// Notes in run's place, of provider name, that an ask or a swarm agent starts from the run's
/// snapshot now, which eviction reads as its last use.
fn used_now(run: &Path, name: &str) {
    let _ = env_place::update_place(run, name, |p| {
        p.insert(
            env_place::SNAPSHOT_USED_AT.into(),
            json!(jiff::Timestamp::now().as_second()),
        );
    });
}

/// Starts ask n, of the run whose run directory is run, on chosen (src/ask_place.rs), its agent on the
/// AI agent, within deadline: adds this process to the snapshot's users, so whooper clean and
/// eviction leave it alone, and returns the ask's step, carrying carry, with the staging in work.
/// It starts from the snapshot run.json records with the image's PATH, else the dependency store
/// the review started from, else sets the review's environment up again (set_up_again), saying so
/// to progress.
#[allow(clippy::too_many_arguments)]
pub fn start_ask(
    whooper: &Whooper,
    chosen: ReviewPlace,
    agent: &str,
    run: &Path,
    n: u64,
    work: &Path,
    deadline: Instant,
    carry: Carry,
    progress: &dyn Fn(&str),
) -> Result<Agent> {
    let name = chosen.provider.name.clone();
    let start = chosen.environment.file.start.is_some();
    let held = lock_until(run, deadline)?;
    let recorded = place_of(run);
    let store = crate::stores::recorded(&whooper.state, &recorded).is_some();
    let archived = recorded[SNAPSHOT_ARCHIVES] == true;
    if let Some(other) = recorded["provider"].as_str().filter(|p| *p != name) {
        crate::fail!(
            "whooper-ask: the review ran on provider {other}, not {name}, so the ask can't run there"
        )
    }
    let own = match (
        recorded["snapshot"].as_str(),
        recorded[SNAPSHOT_PATH].as_str(),
    ) {
        (Some(id), Some(path)) => Some((id.to_string(), path.to_string())),
        _ => None,
    };
    let limit = deadline.saturating_duration_since(Instant::now());
    let mut place = Place::start(
        chosen,
        Job::Ask { ask: n },
        agent,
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
    // The review's sandbox, while it is kept for its follow-ups and no other ask uses it, holds
    // the ask's agent (src/kept.rs); a conversation that resumes from its archive needs an
    // environment it can pause in.
    let lease = match carry.restore {
        true => None,
        false => kept_for_ask(whooper, &name, agent, run, n, deadline)?,
    };
    let used = match (&lease, own) {
        (Some(lease), _) => {
            let record = &lease.record;
            let snapshot = record
                .get("snapshot")
                .and_then(Value::as_str)
                .or(recorded["store"]["snapshot"].as_str())
                .unwrap_or("kept");
            place.use_kept(
                crate::kept::str(record, "id"),
                snapshot,
                crate::kept::str(record, "path"),
            );
            progress("The ask runs in the review's sandbox, kept for its follow-ups.");
            ready_kept(&place, lease, n);
            Ok(())
        }
        (None, Some((id, path))) => {
            place.use_snapshot(SnapshotId(id), path, archived);
            used_now(run, &name);
            Ok(())
        }
        (None, None) if store => from_store(whooper, &mut place, run, &recorded),
        // The review's snapshot is gone, as a near miss's or a miss's review deletes it as it
        // ends, or the store it started from is: the ask sets up again, which the run's next asks
        // then start from.
        (None, None) => set_up_again(whooper, &mut place, run, &recorded, progress),
    };
    drop(held);
    if let Err(e) = used {
        place.end_agent();
        release(run, me);
        return Err(reworded(e, "whooper-ask"));
    }
    let skills = crate::skills::of_run(&whooper.values, run);
    let step = place.ask_step(&skills, carry);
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
        lease,
    })
}

/// A lease on the sandbox the review of run keeps for its follow-ups on provider name, for ask n
/// on agent, whose CLI's login it holds, when one is kept that lasts until deadline and no other
/// ask uses it.
fn kept_for_ask(
    whooper: &Whooper,
    name: &str,
    agent: &str,
    run: &Path,
    n: u64,
    deadline: Instant,
) -> Result<Option<crate::kept::Lease>> {
    let run_id = fsx::name_of(run);
    let follow_up = format!("ask:{run_id}:{n}");
    let want = crate::kept::Want {
        what: "ask",
        follow_up: &follow_up,
        alone: true,
        need: deadline.saturating_duration_since(Instant::now()),
    };
    let pick = |r: &serde_json::Map<String, Value>| {
        crate::kept::str(r, "kind") == crate::kept::REVIEW
            && crate::kept::str(r, "run_id") == run_id
            && crate::kept::str(r, "provider") == name
            && crate::kept::str(r, "agent") == agent
    };
    Ok(
        match crate::kept::try_lease(&whooper.state, &pick, &want)? {
            crate::kept::Leased::Got(lease) => Some(lease),
            _ => None,
        },
    )
}

/// Readies the kept sandbox lease holds for ask n's agent: what the follow-up before it left
/// running stops, and the checkouts go back as the review left them (kept::reset).
fn ready_kept(place: &Place, lease: &crate::kept::Lease, n: u64) {
    let hooks = crate::kept::KeptHooks {
        labels: std::collections::BTreeMap::new(),
        created: None,
        command: "whooper-ask",
    };
    let Some(runner) = crate::kept::runner_of(place.provider_arc(), &lease.record, hooks) else {
        return;
    };
    let follow_up = format!("ask:{}:{n}", crate::kept::str(&lease.record, "run_id"));
    crate::kept::reset(
        &runner,
        &lease.record,
        lease,
        &follow_up,
        &[eevee::user::AGENT_ID],
        true,
        "whooper-ask",
    );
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
                "whooper: couldn't delete the run's setup snapshot {}, which run.json keeps for whooper clean and eviction: {e}",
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

/// Whether process pid still runs a whooper ask, a whooper review-local-work, or review-local, its
/// name before, which a copy from before the rename still runs across an update, or a whooper run,
/// whose host holds the Ask chats on a provider (src/ask_chat.rs), as a user of the snapshot does; a
/// process that exists counts too when ps couldn't say what it runs, so a failed ps never deletes a
/// snapshot in use.
fn live(processes: &lock::Processes, pid: i64) -> bool {
    // SAFETY: kill with signal 0 only asks whether the process exists.
    let exists = pid > 0 && pid <= i32::MAX as i64 && unsafe { libc::kill(pid as i32, 0) } == 0;
    exists
        && (processes.is_empty()
            || processes.runs(pid, "whooper-ask")
            || processes.runs(pid, "whooper-review-local-work")
            || processes.runs(pid, "whooper-review-local")
            || processes.runs(pid, "whooper-run"))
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

/// Takes process me out of the users of run's snapshot once, as it added itself once for each use,
/// such as each of whooper run's chats, with those that are gone, under the flock.
/// The last user of the snapshot of a review that ended while it was in use deletes it
/// (ENDED_REVIEWS); any other stays for the run's asks until the review is removed or cleaned
/// (src/clean.rs) or eevee's [stores] budget_gb's eviction deletes it (src/stores.rs).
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
    let mut users: Vec<i64> = place[USERS]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    if let Some(at) = users.iter().position(|&pid| pid == me) {
        users.remove(at);
    }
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
    // The last user of the snapshot of a review that ended while it was in use deletes it.
    if left.is_empty() && place[ENDED_REVIEWS] == true && place["snapshot"].is_string() {
        let spec = crate::config::provider_named(name).ok().flatten();
        match spec.map(|spec| env_place::spawn(&spec)) {
            Some(Ok(provider)) => {
                if let Some(line) = delete_held(run, name, &provider) {
                    eprintln!("whooper-ask: {line}");
                }
            }
            _ => eprintln!(
                "whooper-ask: couldn't reach provider {name} to delete the review's snapshot, which whooper clean deletes"
            ),
        }
    }
}

/// Ends the review whose run directory is run's hold on its own snapshot, on provider: deletes it,
/// when run.json's place records one, unless an ask or a swarm agent uses it now, which then
/// deletes it as the last of them ends (ENDED_REVIEWS, release). Says what it did.
pub fn end_review(run: &Path, provider: &eevee_sandbox::client::Provider) -> Option<String> {
    let place = place_of(run);
    let id = place["snapshot"].as_str()?.to_string();
    let name = place["provider"].as_str()?.to_string();
    let file = run.join(LOCK);
    let _ = fs::OpenOptions::new().create(true).append(true).open(&file);
    let Some(_held) = lock::wait_exclusive_for(&file, RELEASE_WAIT) else {
        return Some(format!(
            "kept the review's snapshot {id}, as an ask or a swarm agent was starting from it; whooper clean deletes it once it is older than [ask] provider_snapshot_days"
        ));
    };
    if in_use(&place_of(run)) {
        let _ = env_place::update_place(run, &name, |p| {
            p.insert(ENDED_REVIEWS.into(), json!(true));
        });
        return Some(format!(
            "kept the review's snapshot {id} while an ask or a swarm agent uses it; the last of them deletes it"
        ));
    }
    delete_held(run, &name, provider)
}

/// Deletes run's snapshot on provider, named name, holding the run's flock, and drops it from
/// run.json; says what it did.
fn delete_held(
    run: &Path,
    name: &str,
    provider: &eevee_sandbox::client::Provider,
) -> Option<String> {
    let id = place_of(run)["snapshot"].as_str()?.to_string();
    match delete_snapshot(provider, &SnapshotId(id.clone())) {
        true => {
            let _ = env_place::drop_snapshot(run, name);
            Some(format!(
                "deleted the review's setup snapshot {id}; an ask about the review sets up again"
            ))
        }
        false => None,
    }
}

/// Deletes the snapshot run.json's place, on provider name, records, when no process uses it and
/// no other process holds the run's flock, which an ask or a swarm agent starting from it does;
/// says what it deleted, or None when it left it. For eviction (stores::make_room, stores::evict).
pub fn delete_unused(
    run: &Path,
    name: &str,
    provider: &eevee_sandbox::client::Provider,
) -> Option<String> {
    let file = run.join(LOCK);
    let _ = fs::OpenOptions::new().create(true).append(true).open(&file);
    let _held = lock::try_exclusive(&file).ok()??;
    let place = place_of(run);
    if place["provider"] != name || in_use(&place) {
        return None;
    }
    delete_held(run, name, provider)
}

/// Adds this process, review-local-work, to the users of the snapshot of the review whose run
/// directory is run, once the review names its provider, so the review leaves it for the swarm's
/// agents and the capture review-local-work starts once it ends; release takes it out. Gives up once
/// the review ends without naming one, as one on this Mac.
pub fn hold(run: &Path, ended: &dyn Fn() -> bool) {
    let me = std::process::id() as i64;
    loop {
        let name = place_of(run)["provider"].as_str().map(str::to_string);
        if let Some(name) = name {
            let file = run.join(LOCK);
            let _ = fs::OpenOptions::new().create(true).append(true).open(&file);
            let Some(_held) = lock::wait_exclusive_for(&file, RELEASE_WAIT) else {
                return;
            };
            let _ = env_place::update_place(run, &name, |p| {
                let users = p.entry(USERS).or_insert_with(|| json!([]));
                if let Some(list) = users.as_array_mut()
                    && !list.contains(&json!(me))
                {
                    list.push(json!(me));
                }
            });
            return;
        }
        if ended() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_of_local_work_holds_the_snapshot_by_its_name_now_or_before_the_rename() {
        let me = std::process::id() as i64;
        let runs = |line: &str| live(&lock::Processes::listing(&[(me, line)]), me);
        assert!(runs("/x/bin/whooper review-local-work --wait"));
        assert!(runs("/x/bin/whooper review-local --wait --swarm 2"));
        assert!(runs("/x/bin/whooper ask 20310727T010246Z-local q"));
        assert!(!runs("/x/bin/whooper reviews"));
    }
}
