//! Dependency stores: for a repo whose environment file names a `store`, a provider snapshot of the
//! default branch's checkout after the store's setup installed its dependencies there, which a
//! review of the repo on that provider starts from instead of running its own setup and making its
//! own snapshot. eevee-env's stores module keeps what is generic: the index, the recipe key, when a
//! store is due, the fit rule (hit, near miss, or miss), the checkout pack, and which stores eviction
//! picks. Whooper keeps where they live, how they are built, and what reviews say of them.
//!
//! A store is built (build) from the default branch's newest commit, X, on origin, never from a PR's
//! code: a setup environment of the environment file's image, with its setup_secrets and
//! setup_network, gets a shallow repository of X checked out at /workspace/head, runs the store's
//! setup there (every project for steps, and WHOOPER_STORE=1 for a command), and is snapshotted, as a
//! review's setup is (src/review/env_place.rs), but with no merge base checked out. The index is
//! <state>/stores/index.json.
//!
//! `whooper store sync`, which whooper run starts every SYNC_EVERY (src/round.rs), reads the default
//! branch's head on origin for each repo with a store recipe and starts a build, in a process of its
//! own (one per repo at a time, by a flock), when a store is due there, then evicts: past `keep` per
//! repo, least recently used first, and past [review] store_budget_gb, which also counts the setup
//! snapshots runs keep for their asks (run_snapshots), stores across repos and then those snapshots,
//! but never a store a running review, swarm agent, or ask uses, one used in the last RECENT_USE, a
//! repo's newest, or a snapshot an ask uses. A snapshot the provider has no room for evicts the same
//! way, as much as it needs (make_room). `whooper store rebuild <repo>` builds now; `whooper store
//! status` lists the stores, the builds, and how many recent reviews started from one.
//!
//! A review (lookup) starts from a store that fits its head and merge base: a HIT, whose
//! environments start from the store and check the head and the merge base out over it from a pack
//! made here from the clone (env_place's store checkout). A NEAR MISS, when a store of the recipe
//! exists but none fits, has the review's setup environment start from the newest and run the repo's
//! setup on top, which installs only the difference, before the review's own snapshot
//! (env_place::Place::prepare_near); the store itself is never written. With no store of the recipe,
//! a MISS, the review sets up from the image. run.json's place.store and the review's log say which,
//! and why.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use eevee_env::StoreRecipe;
use eevee_env::stores::{Git, Index, Policy, Spared, Target, choose, digest, recipe_key};
pub use eevee_env::stores::{Lookup, Store};
use serde_json::{Value, json};

use crate::config::{ReviewPlace, Whooper};
use crate::environment_file::EnvironmentFile;
use crate::fsx::{self, Result};
use crate::{lock, proc};

/// The folder of the stores' index, builds, and locks, in Whooper's state.
const FOLDER: &str = "stores";
const INDEX: &str = "index.json";
/// How long a store's build may take, from its environment's create to its snapshot.
pub const BUILD_LIMIT: Duration = Duration::from_secs(60 * 60);
/// [review] store_budget_gb when the config leaves it out.
pub const BUDGET_GB: f64 = 50.0;
/// eevee-env's RECENT_USE, how recently a store was used for eviction to leave it, or the shorter
/// time WHOOPER_STORE_RECENT_SECONDS gives: the black-box tests set it, so a test of eviction needn't
/// wait 10 minutes.
fn recent_use() -> i64 {
    use eevee_env::stores::RECENT_USE;
    std::env::var("WHOOPER_STORE_RECENT_SECONDS")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&n| (0..RECENT_USE).contains(&n))
        .unwrap_or(RECENT_USE)
}

/// How long after a build failed a sync waits to build the same recipe and lockfiles again.
const RETRY_AFTER: i64 = 6 * 3600;
/// What the store's setup gets in its environment, so a setup shared with reviews installs
/// everything a typical review needs rather than what one PR changes.
pub const STORE_VARIABLE: &str = "WHOOPER_STORE";

fn folder(state: &Path) -> PathBuf {
    state.join(FOLDER)
}

/// The index of stores, <state>/stores/index.json.
pub fn index(state: &Path) -> Index {
    Index::new(folder(state).join(INDEX))
}

/// The stores the index records.
pub fn read(state: &Path) -> Vec<Store> {
    index(state).read()
}

/// Changes the index with change, under the flock of the stores' folder.
fn change<T>(state: &Path, change: impl FnOnce(&mut Vec<Store>) -> T) -> Result<T> {
    Ok(index(state).change(change)?)
}

/// git on clone, Whooper's clone of a repo, ending a command at a stop.
pub fn git(clone: &Path) -> Git {
    Git::new(clone).stop_when(proc::stopping)
}

/// The newest store of repo on provider built by env's recipe, which most of its reviews start
/// from: the review's sandbox is asked for from it before lookup decides
/// (env_place::Place::ask_sandbox_early).
pub fn newest(state: &Path, provider: &str, repo: &str, env: &EnvironmentFile) -> Option<Store> {
    index(state).newest(Target {
        provider,
        repo,
        file: &env.file,
    })
}

/// Where a review of repo on provider, whose environment file is env, of head with merge base base,
/// from clone, starts (eevee-env's Index::lookup): None when env names no store, else a store, with
/// a hit's checkout pack small enough to go in with the agent step's other files, in one put of at
/// most 64 MiB, or why none.
pub fn lookup(
    state: &Path,
    provider: &str,
    repo: &str,
    env: &EnvironmentFile,
    clone: &Path,
    head: &str,
    base: &str,
) -> Option<Lookup> {
    let target = Target {
        provider,
        repo,
        file: &env.file,
    };
    index(state).lookup(
        target,
        &git(clone),
        head,
        base,
        eevee_env::stores::PACK_MOST,
    )
}

/// A pack of the objects head and base hold that commit, a store's, lacks, from clone
/// (eevee-env's Git::pack, which env_place's store checkout takes).
pub fn checkout_pack(
    clone: &Path,
    commit: &str,
    head: &str,
    base: &str,
) -> std::result::Result<Vec<u8>, String> {
    git(clone).pack(commit, &[head, base])
}

/// The folder of repo's builds and its build's flock.
fn repo_folder(state: &Path, repo: &str) -> PathBuf {
    folder(state).join(repo.replace('/', "-"))
}

/// Whether the store whose snapshot is id is still in the index.
pub fn exists(state: &Path, snapshot: &str) -> bool {
    read(state).iter().any(|s| s.snapshot == snapshot)
}

/// What a repo's last build left: building now, or how the last one ended.
fn build_record(state: &Path, repo: &str) -> Value {
    fsx::read_json(&repo_folder(state, repo).join("build.json")).unwrap_or_default()
}

fn write_build_record(state: &Path, repo: &str, record: Value) -> Result<()> {
    let dir = repo_folder(state, repo);
    fs::create_dir_all(&dir)?;
    fsx::write_file(
        &dir.join("build.json"),
        &(fsx::pretty(&record) + "\n"),
        false,
    )?;
    Ok(())
}

/// The flock a build of repo holds, the folder of its builds' records.
fn build_lock(state: &Path, repo: &str) -> Result<PathBuf> {
    let dir = repo_folder(state, repo);
    fs::create_dir_all(&dir)?;
    let file = dir.join("build.lock");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)?;
    Ok(file)
}

/// Whether a build of repo runs now.
pub fn building(state: &Path, repo: &str) -> bool {
    build_lock(state, repo)
        .ok()
        .is_some_and(|l| matches!(lock::try_exclusive(&l), Ok(None)))
}

/// Whether the store build whose run label is run runs now, so whooper clean leaves its
/// environment alone.
pub fn build_runs(state: &Path, run: &str) -> bool {
    fsx::entries(&folder(state)).into_iter().any(|dir| {
        let record = fsx::read_json(&dir.join("build.json")).unwrap_or_default();
        record["run"] == run
            && dir.join("build.lock").is_file()
            && matches!(lock::try_exclusive(&dir.join("build.lock")), Ok(None))
    })
}

/// Where repo's reviews run and the store recipe they take, or why none.
fn recipe_place(
    whooper: &Whooper,
    repo: &str,
) -> std::result::Result<(ReviewPlace, StoreRecipe), String> {
    let config = whooper.repo(repo).map_err(|e| e.message)?;
    let place = whooper
        .review_place(repo, &config)
        .map_err(|e| e.message)?
        .ok_or_else(|| "its reviews run on this Mac".to_string())?;
    let recipe = place
        .environment
        .file
        .store
        .clone()
        .ok_or_else(|| "its environment file names no store".to_string())?;
    Ok((place, recipe))
}

/// whooper store build <repo>: builds a store of repo from its default branch's newest commit on
/// origin, unless another build of repo runs, then evicts. Prints a line saying what it did.
pub fn build(repo: &str) -> Result<()> {
    proc::catch_signals();
    let whooper = Whooper::load()?;
    let state = whooper.state.clone();
    let lock_file = build_lock(&state, repo)?;
    let Some(_held) = lock::try_exclusive(&lock_file)? else {
        println!("{repo}: a build of its store runs already");
        return Ok(());
    };
    let (place, recipe) = match recipe_place(&whooper, repo) {
        Ok(found) => found,
        Err(why) => crate::fail!("whooper-store: {repo} has no store to build: {why}"),
    };
    let clone = whooper.repo(repo)?.clone;
    let started = jiff::Timestamp::now();
    let run_id = format!(
        "store-{}-{:04x}",
        started.strftime("%Y%m%dT%H%M%SZ"),
        std::process::id() & 0xffff
    );
    let key = recipe_key(&place.environment.file).unwrap_or_default();
    let mut record = json!({"run": run_id, "recipe": key, "started_at": started.as_second()});
    write_build_record(&state, repo, record.clone())?;
    let built = build_in(&whooper, repo, place, &recipe, &clone, &run_id, &mut record);
    let ended = jiff::Timestamp::now();
    record["ended_at"] = json!(ended.as_second());
    record["seconds"] = json!(ended.as_second() - started.as_second());
    match &built {
        Ok(store) => {
            record["ok"] = json!(true);
            record["snapshot"] = json!(store.snapshot);
            record["size_bytes"] = json!(store.size_bytes);
            println!(
                "{repo}: built a store of {} in {} s, {}, snapshot {}",
                store.short_commit(),
                record["seconds"],
                crate::clean::size(store.size_bytes),
                store.snapshot
            );
        }
        Err(e) => {
            record["ok"] = json!(false);
            record["error"] = json!(e.message.trim_start_matches("whooper-review: "));
        }
    }
    write_build_record(&state, repo, record)?;
    for line in evict(&whooper)? {
        println!("{line}");
    }
    built.map(|_| ())
}

/// The build itself: the default branch's head, the build's environment, its snapshot, and the
/// index's record.
fn build_in(
    whooper: &Whooper,
    repo: &str,
    place: ReviewPlace,
    recipe: &StoreRecipe,
    clone: &Path,
    run_id: &str,
    record: &mut Value,
) -> Result<Store> {
    let failed = |why: String| fsx::Exit::new(1, format!("whooper-store: {repo}: {why}"));
    let git = git(clone);
    let branch = git
        .branch(&place.environment.file)
        .unwrap_or_else(|| Err("its environment file names no store".into()))
        .map_err(failed)?;
    record["commit"] = json!(branch.head);
    record["lockfiles"] = json!(digest(&branch.lockfiles));
    record["invalidated"] = json!(branch.invalidated);
    write_build_record(&whooper.state, repo, record.clone())?;
    git.fetch_contents(&branch.head).map_err(failed)?;
    let key = recipe_key(&place.environment.file).unwrap_or_default();
    // The build runs the store's setup (Place::prepare_in gives it every project and STORE_VARIABLE).
    let mut environment = place.environment.clone();
    environment.file.setup = match place.environment.file.store_setup() {
        Some(setup) => Some(setup.clone()),
        None => {
            return Err(failed(
                "its environment file's store names no setup, and the file none either".into(),
            ));
        }
    };
    let image = environment.file.image.clone();
    let provider = place.provider.name.clone();
    let dir = repo_folder(&whooper.state, repo)
        .join("builds")
        .join(run_id);
    let work = dir.join("work");
    fs::create_dir_all(&work)?;
    let mut place = crate::review::env_place::Place::start(
        ReviewPlace {
            provider: place.provider,
            environment,
        },
        crate::review::env_place::Job::Store,
        &whooper.state,
        run_id,
        &dir,
        &work,
        BUILD_LIMIT,
    )?;
    let built = place.build_store(clone, &branch.head, &recipe.archive, recipe.prune);
    place.end();
    let built = built?;
    let now = jiff::Timestamp::now().as_second();
    let store = Store {
        repo: repo.to_string(),
        provider,
        recipe: key,
        commit: branch.head,
        lockfiles: branch.lockfiles,
        invalidated: branch.invalidated,
        snapshot: built.snapshot,
        path: built.path,
        image,
        size_bytes: built.size_bytes,
        built_at: now,
        last_used_at: now,
        setup_output: built.printed,
    };
    change(&whooper.state, |stores| stores.push(store.clone()))?;
    let _ = fs::remove_dir_all(&work);
    Ok(store)
}

/// What a store's build made: the snapshot, the image's PATH, the size of /workspace, and what the
/// setup printed.
pub struct Built {
    pub snapshot: String,
    pub path: String,
    pub size_bytes: u64,
    pub printed: String,
}

/// The repos whose config names an environment file.
fn configured(whooper: &Whooper) -> Vec<String> {
    crate::config::table(&whooper.values, "repos")
        .iter()
        .filter(|(_, v)| v.get("environment").is_some_and(Value::is_string))
        .map(|(k, _)| k.clone())
        .collect()
}

/// whooper store sync [--quiet]: for each repo with a store recipe whose reviews run on a provider,
/// starts a build in a process of its own when the default branch's lockfiles match no store of
/// the recipe's, then evicts. Prints a line per repo, with quiet only for one where it started a
/// build or a build failed.
pub fn sync(quiet: bool) -> Result<()> {
    proc::catch_signals();
    let whooper = Whooper::load()?;
    let now = jiff::Timestamp::now().as_second();
    for repo in configured(&whooper) {
        proc::check()?;
        let Ok((place, _)) = recipe_place(&whooper, &repo) else {
            continue;
        };
        let (line, loud) = sync_one(&whooper, &repo, &place, now);
        if !quiet || loud {
            println!("{repo}: {line}");
        }
    }
    for line in evict(&whooper)? {
        println!("{line}");
    }
    Ok(())
}

/// What sync does for repo: the line it says, and whether quiet says it too.
fn sync_one(whooper: &Whooper, repo: &str, place: &ReviewPlace, now: i64) -> (String, bool) {
    let state = &whooper.state;
    if building(state, repo) {
        return ("its store is building".into(), false);
    }
    let clone = match whooper.repo(repo) {
        Ok(r) => r.clone,
        Err(e) => return (e.message, true),
    };
    if !clone.join(".git").is_dir() {
        return (
            "it has no clone yet, which its first review makes".into(),
            false,
        );
    }
    let key = recipe_key(&place.environment.file).unwrap_or_default();
    let branch = match git(&clone).branch(&place.environment.file) {
        Some(Ok(branch)) => branch,
        Some(Err(why)) => return (format!("couldn't read its default branch: {why}"), true),
        None => return ("its environment file names no store".into(), false),
    };
    let target = Target {
        provider: &place.provider.name,
        repo,
        file: &place.environment.file,
    };
    let why = match index(state).due(target, &branch) {
        Ok(store) => {
            return (
                format!(
                    "its store of {} matches the default branch's lockfiles",
                    store.short_commit()
                ),
                false,
            );
        }
        Err(why) => why,
    };
    let last = build_record(state, repo);
    if last["ok"] == false
        && last["recipe"] == key.as_str()
        && last["lockfiles"] == digest(&branch.lockfiles).as_str()
        && last["invalidated"] == branch.invalidated.as_str()
        && last["ended_at"]
            .as_i64()
            .is_some_and(|t| now - t < RETRY_AFTER)
    {
        return (
            format!(
                "its last build failed, so it builds again {} after: {}",
                RETRY_AFTER / 3600,
                last["error"].as_str().unwrap_or("")
            ),
            false,
        );
    }
    match spawn_build(state, repo) {
        Ok(()) => (
            format!(
                "started a build of its store at {}, as {why}",
                &branch.head[..branch.head.len().min(12)]
            ),
            true,
        ),
        Err(e) => (format!("couldn't start a build of its store: {e}"), true),
    }
}

/// Starts whooper store build <repo> in a session of its own, which outlives whooper run's restarts,
/// its output in the repo's build.log.
fn spawn_build(state: &Path, repo: &str) -> std::io::Result<()> {
    let dir = repo_folder(state, repo);
    fs::create_dir_all(&dir)?;
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(dir.join("build.log"))
        .arg(fsx::me()?)
        .args(["store", "build", repo])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = proc::spawn(&mut command)?;
    child.wait()?;
    Ok(())
}

/// The snapshots of the stores a review, swarm agent, or ask that runs now started from.
fn used_now(state: &Path) -> BTreeSet<String> {
    let live = crate::clean::live_runs(state);
    fsx::entries(&state.join("runs"))
        .into_iter()
        .filter_map(|run| {
            let ran = fsx::read_json(&run.join("run.json"))?;
            let place = &ran["place"];
            let snapshot = place["store"]["snapshot"].as_str()?.to_string();
            (live.runs.contains(&fsx::name_of(&run))
                || !live.complete
                || crate::swarm_place::in_use(place))
            .then_some(snapshot)
        })
        .collect()
}

/// [review] store_budget_gb, in bytes.
fn budget(whooper: &Whooper) -> u64 {
    let gb = crate::config::table(&whooper.values, "review")
        .get("store_budget_gb")
        .and_then(Value::as_f64)
        .unwrap_or(BUDGET_GB);
    (gb * 1024.0 * 1024.0 * 1024.0) as u64
}

/// Deletes the stores choose picks, each from its provider and then from the index; then, while
/// the stores kept and the setup snapshots runs keep for their asks (run_snapshots) take more than
/// [review] store_budget_gb, the least recently used of those snapshots that nothing uses. The
/// budget counts them all, as a provider's room for snapshots is one; choose evicts stores past a
/// repo's newest first. Returns a line for each it deleted or couldn't.
pub fn evict(whooper: &Whooper) -> Result<Vec<String>> {
    let state = &whooper.state;
    let stores = read(state);
    let runs = run_snapshots(state);
    if stores.is_empty() && runs.is_empty() {
        return Ok(vec![]);
    }
    let mut policies = BTreeMap::new();
    // A repo whose environment file can't be read now, as while someone edits it or after it moved,
    // keeps its stores until it reads again or the config no longer names it: only a file that
    // reads without a store gives them up. Each file is read once, so a save between two reads
    // can't count as both.
    let mut unknown = BTreeSet::new();
    for repo in configured(whooper) {
        match whooper
            .repo(&repo)
            .and_then(|r| whooper.review_place(&repo, &r))
        {
            Err(_) => {
                unknown.insert(repo);
            }
            Ok(Some(place)) => {
                if let Some(policy) = Policy::of(&place.environment.file) {
                    policies.insert(repo, policy);
                }
            }
            Ok(None) => {}
        }
    }
    let now = jiff::Timestamp::now().as_second();
    let estimate = largest(&stores, &runs);
    // A running review's own snapshot goes as it ends, so it counts for nothing.
    let in_runs: u64 = runs
        .iter()
        .filter(|r| !r.reviewing)
        .map(|r| r.bytes.unwrap_or(estimate))
        .sum();
    let budget = budget(whooper);
    let spared = Spared {
        in_use: used_now(state),
        unknown,
        recent: recent_use(),
    };
    let doomed = choose(
        &stores,
        &policies,
        &spared,
        budget.saturating_sub(in_runs),
        now,
    );
    let mut providers = Providers::default();
    let mut lines = vec![];
    for &i in &doomed {
        lines.push(providers.delete_store(state, &stores[i], now));
    }
    let mut total = in_runs
        + (0..stores.len())
            .filter(|i| !doomed.contains(i))
            .map(|i| stores[i].size_bytes)
            .sum::<u64>();
    for r in runs.iter().filter(|r| !r.in_use) {
        if total <= budget {
            break;
        }
        if let Some(line) = providers.delete_run_snapshot(r) {
            total = total.saturating_sub(r.bytes.unwrap_or(estimate));
            lines.push(line);
        }
    }
    Ok(lines)
}

/// A setup snapshot a run keeps on a provider for its asks: one an ask or a swarm agent made, or a
/// review's that an ask still used when it ended, or one an older Whooper kept.
pub struct RunSnapshot {
    pub run: PathBuf,
    pub provider: String,
    pub snapshot: String,
    /// /workspace's size when it was made, when measured.
    pub bytes: Option<u64>,
    /// When an ask last started from it, or it was made, in Unix seconds.
    pub used: i64,
    /// Whether its run still runs, or an ask or a swarm agent uses it.
    pub in_use: bool,
    /// Whether its run's review runs now: its own snapshot then, which goes as it ends.
    pub reviewing: bool,
}

/// The setup snapshots runs keep, least recently used first.
pub fn run_snapshots(state: &Path) -> Vec<RunSnapshot> {
    let live = crate::clean::live_runs(state);
    let mut found: Vec<RunSnapshot> = fsx::entries(&state.join("runs"))
        .into_iter()
        .filter_map(|run| {
            let ran = fsx::read_json(&run.join("run.json"))?;
            let place = &ran["place"];
            let snapshot = place[crate::review::env_place::SNAPSHOT]
                .as_str()?
                .to_string();
            let provider = place["provider"].as_str()?.to_string();
            let at = |k: &str| place[k].as_i64().unwrap_or_default();
            let reviewing = live.runs.contains(&fsx::name_of(&run));
            Some(RunSnapshot {
                in_use: !live.complete || reviewing || crate::swarm_place::in_use(place),
                reviewing,
                bytes: place[crate::review::env_place::SNAPSHOT_BYTES].as_u64(),
                used: at(crate::review::env_place::SNAPSHOT_USED_AT)
                    .max(at(crate::review::env_place::SNAPSHOT_AT)),
                run,
                provider,
                snapshot,
            })
        })
        .collect();
    found.sort_by_key(|r| r.used);
    found
}

/// The size counted for a snapshot whose size wasn't measured: the largest one known, a store's or a
/// run's, or 0 with none.
fn largest(stores: &[Store], runs: &[RunSnapshot]) -> u64 {
    (stores.iter().map(|s| s.size_bytes))
        .chain(runs.iter().filter_map(|r| r.bytes))
        .max()
        .unwrap_or_default()
}

/// Makes room for a snapshot of about needed bytes on provider, which answered that it has no room
/// for one (a `quota` error), for the run whose run directory is run: deletes Whooper's least
/// recently used snapshots there that nothing uses, first stores past their repo's newest, then
/// setup snapshots runs keep (but run's own), until they free needed bytes (without needed, the
/// largest snapshot known), or one with nothing known. Never a store a running review, swarm agent,
/// or ask uses, one used in the last RECENT_USE, or a repo's newest. Returns a line for each it
/// deleted or couldn't, which the caller's log keeps.
pub fn make_room(state: &Path, provider: &str, needed: Option<u64>, run: &Path) -> Vec<String> {
    let stores = read(state);
    let runs = run_snapshots(state);
    let needed = needed.unwrap_or_else(|| largest(&stores, &runs)).max(1);
    let now = jiff::Timestamp::now().as_second();
    let in_use = used_now(state);
    let recent = recent_use();
    let mut newest: BTreeMap<&str, &Store> = BTreeMap::new();
    for s in stores.iter().filter(|s| s.provider == provider) {
        if newest
            .get(s.repo.as_str())
            .is_none_or(|n| n.built_at < s.built_at)
        {
            newest.insert(&s.repo, s);
        }
    }
    let mut old: Vec<&Store> = stores
        .iter()
        .filter(|s| {
            s.provider == provider
                && !in_use.contains(&s.snapshot)
                && now - s.used() >= recent
                && newest.get(s.repo.as_str()).map(|n| &n.snapshot) != Some(&s.snapshot)
        })
        .collect();
    old.sort_by_key(|s| s.used());
    let mut providers = Providers::default();
    let (mut freed, mut lines) = (0u64, vec![]);
    for s in old {
        if freed >= needed {
            break;
        }
        let line = providers.delete_store(state, s, now);
        if !exists(state, &s.snapshot) {
            freed += s.size_bytes.max(1);
        }
        lines.push(line);
    }
    for r in runs
        .iter()
        .filter(|r| r.provider == provider && !r.in_use && r.run != run)
    {
        if freed >= needed {
            break;
        }
        if let Some(line) = providers.delete_run_snapshot(r) {
            freed += r.bytes.unwrap_or(needed).max(1);
            lines.push(line);
        }
    }
    if lines.is_empty() {
        lines.push(format!(
            "found no snapshot of Whooper's on provider {provider} that nothing uses to delete"
        ));
    }
    lines
}

/// The providers eviction deletes from, each started once.
#[derive(Default)]
struct Providers(BTreeMap<String, std::result::Result<eevee_sandbox::client::Provider, String>>);

impl Providers {
    fn get(&mut self, name: &str) -> std::result::Result<&eevee_sandbox::client::Provider, String> {
        let started = self.0.entry(name.to_string()).or_insert_with(|| {
            match crate::config::provider_named(name) {
                Ok(Some(spec)) => crate::review::env_place::spawn(&spec).map_err(|e| e.message),
                Ok(None) => Err(format!("eevee's config no longer names provider {name}")),
                Err(e) => Err(e.message),
            }
        });
        started.as_ref().map_err(|e| e.clone())
    }

    /// Deletes store s from its provider and then from the index; says what it did.
    fn delete_store(&mut self, state: &Path, s: &Store, now: i64) -> String {
        let provider = match self.get(&s.provider) {
            Ok(provider) => provider,
            Err(why) => {
                return format!(
                    "{}: couldn't delete the store of {}: {why}",
                    s.repo, s.commit
                );
            }
        };
        match provider.delete_snapshot(&eevee_sandbox::types::SnapshotId(s.snapshot.clone())) {
            Ok(()) => match change(state, |stores| stores.retain(|x| x.snapshot != s.snapshot)) {
                Ok(()) => format!(
                    "{}: deleted the store of {} ({}), last used {}",
                    s.repo,
                    s.short_commit(),
                    crate::clean::size(s.size_bytes),
                    ago(now - s.used())
                ),
                Err(e) => format!(
                    "{}: deleted the store of {} but couldn't drop it from the index: {}",
                    s.repo, s.commit, e.message
                ),
            },
            Err(e) => format!("{}: couldn't delete the store of {}: {e}", s.repo, s.commit),
        }
    }

    /// Deletes run snapshot r, unless an ask or a swarm agent took it up meanwhile; says what it
    /// deleted.
    fn delete_run_snapshot(&mut self, r: &RunSnapshot) -> Option<String> {
        let provider = self.get(&r.provider).ok()?;
        crate::swarm_place::delete_unused(&r.run, &r.provider, provider).map(|_| {
            format!(
                "run {}: deleted its setup snapshot {}{}, last used {}",
                fsx::name_of(&r.run),
                r.snapshot,
                r.bytes
                    .map(|b| format!(" ({})", crate::clean::size(b)))
                    .unwrap_or_default(),
                ago(jiff::Timestamp::now().as_second() - r.used)
            )
        })
    }
}

/// seconds as "3 minutes ago" and so on.
fn ago(seconds: i64) -> String {
    let (n, unit) = match seconds.max(0) {
        s if s < 120 => (s, "second"),
        s if s < 7200 => (s / 60, "minute"),
        s if s < 2 * 86400 => (s / 3600, "hour"),
        s => (s / 86400, "day"),
    };
    format!("{} ago", fsx::plural(n as usize, unit, &format!("{unit}s")))
}

/// How many of the reviews of each repo that started in the last days looked for a store, how
/// many started from one, and how many topped one up (near misses).
fn hits(state: &Path, days: i64) -> BTreeMap<String, (usize, usize, usize)> {
    let since = jiff::Timestamp::now().as_second() - days * 86400;
    let mut counts: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for run in fsx::entries(&state.join("runs")) {
        let Some(ran) = fsx::read_json(&run.join("run.json")) else {
            continue;
        };
        let store = &ran["place"]["store"];
        let (Some(hit), Some(repo)) = (store["hit"].as_bool(), ran["repo"].as_str()) else {
            continue;
        };
        if store["at"].as_i64().is_some_and(|at| at < since) {
            continue;
        }
        let entry = counts.entry(repo.to_string()).or_default();
        entry.0 += 1;
        if hit {
            entry.1 += 1;
        } else if store["near"] == true && store["top_up_failed"].is_null() {
            entry.2 += 1;
        }
    }
    counts
}

/// The lines whooper store status prints.
fn status_lines(whooper: &Whooper) -> Vec<String> {
    let state = &whooper.state;
    let now = jiff::Timestamp::now().as_second();
    let stores = read(state);
    let hits = hits(state, 7);
    let mut repos: BTreeSet<String> = configured(whooper)
        .into_iter()
        .filter(|r| recipe_place(whooper, r).is_ok())
        .collect();
    repos.extend(stores.iter().map(|s| s.repo.clone()));
    let mut lines = vec![];
    for repo in repos {
        lines.push(format!("{repo}:"));
        let mut mine: Vec<&Store> = stores.iter().filter(|s| s.repo == repo).collect();
        mine.sort_by_key(|s| std::cmp::Reverse(s.built_at));
        for s in &mine {
            lines.push(format!(
                "  store of {} on {}, {}, built {}, last used {}, snapshot {}",
                s.short_commit(),
                s.provider,
                crate::clean::size(s.size_bytes),
                ago(now - s.built_at),
                ago(now - s.used()),
                s.snapshot
            ));
        }
        if mine.is_empty() {
            lines.push("  no store yet".into());
        }
        let last = build_record(state, &repo);
        if building(state, &repo) {
            lines.push(format!(
                "  building{} since {}",
                last["commit"]
                    .as_str()
                    .map(|c| format!(" {}", &c[..c.len().min(12)]))
                    .unwrap_or_default(),
                ago(now - last["started_at"].as_i64().unwrap_or(now))
            ));
        } else if last["ok"] == false {
            lines.push(format!(
                "  last build failed {}: {}",
                ago(now - last["ended_at"].as_i64().unwrap_or(now)),
                last["error"].as_str().unwrap_or("")
            ));
        } else if last["ok"] == true {
            lines.push(format!(
                "  last build took {} s, {}",
                last["seconds"],
                ago(now - last["ended_at"].as_i64().unwrap_or(now))
            ));
        }
        let (looked, hit, near) = hits.get(&repo).copied().unwrap_or_default();
        if looked > 0 {
            lines.push(format!(
                "  reviews in the last 7 days: {hit} of {looked} started from a store, {near} topped one up"
            ));
        }
    }
    if lines.is_empty() {
        lines.push("No repo's environment file names a store, and no store is left.".into());
    }
    lines
}

/// whooper store <action> [repo]: status, sync, rebuild <repo>, and build <repo>, which rebuild
/// starts in a process of its own.
pub fn command(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["status"] | ["list"] => {
            let whooper = Whooper::load()?;
            for line in status_lines(&whooper) {
                println!("{line}");
            }
            Ok(())
        }
        ["sync"] => sync(false),
        ["sync", "--quiet"] => sync(true),
        ["rebuild", repo] => {
            let whooper = Whooper::load()?;
            if let Err(why) = recipe_place(&whooper, repo) {
                crate::fail!("whooper-store: {repo} has no store to build: {why}")
            }
            if building(&whooper.state, repo) {
                println!("{repo}: a build of its store runs already");
                return Ok(());
            }
            spawn_build(&whooper.state, repo)?;
            println!(
                "{repo}: started a build of its store from the default branch; whooper store status shows it, and {} its output",
                repo_folder(&whooper.state, repo)
                    .join("build.log")
                    .display()
            );
            Ok(())
        }
        ["build", repo] => build(repo),
        _ => crate::fail!("usage: whooper store [status | sync [--quiet] | rebuild <owner/name>]"),
    }
}

/// The review's log line for a HIT on store, with a checkout pack of pack bytes.
pub fn hit_line(store: &Store, pack: usize) -> String {
    format!(
        "store: hit, the store of {} built {}, with {} of objects to check out",
        store.short_commit(),
        ago(jiff::Timestamp::now().as_second() - store.built_at),
        crate::clean::size(pack as u64)
    )
}

/// The review's log line for a near miss on store, why no store matched, before its setup tops
/// the store up.
pub fn near_line(store: &Store, why: &str) -> String {
    format!(
        "store: near miss, {why}; the setup tops up the store of {} built {}",
        store.short_commit(),
        ago(jiff::Timestamp::now().as_second() - store.built_at),
    )
}

/// What a review that starts from store says of its setup, in the prompt and setup.log: that a
/// store stood for it, and what the store's setup printed.
pub fn setup_text(store: &Store) -> String {
    format!(
        "The environment started from a dependency store: the repo's store setup ran on the default branch at {}, and the head and the merge base were then checked out over it, keeping what the setup installed.\n{}",
        store.short_commit(),
        store.setup_output
    )
}

/// What a HIT or a MISS records in run.json's place, as `store`.
pub fn record(found: &Lookup) -> Value {
    let at = jiff::Timestamp::now().as_second();
    match found {
        Lookup::Hit(store, pack) => json!({
            "hit": true, "at": at, "snapshot": store.snapshot, "commit": store.commit,
            "path": store.path, "built_at": store.built_at, "pack_bytes": pack.len(),
        }),
        Lookup::Near(store, pack, why) => json!({
            "hit": false, "near": true, "at": at, "why": why, "snapshot": store.snapshot,
            "commit": store.commit, "built_at": store.built_at, "pack_bytes": pack.len(),
        }),
        Lookup::Miss(why) => json!({"hit": false, "at": at, "why": why}),
    }
}

/// What a near miss says once its setup topped the store up in took: the status line, which
/// run.json's store also keeps.
pub fn topped_line(why: &str, took: Duration) -> String {
    format!(
        "store: near miss, {why} (topped up in {} s)",
        took.as_secs()
    )
}

/// The store a review's run.json records it started from: its snapshot, commit, and the image's
/// PATH, while the index still has it.
pub fn recorded(state: &Path, place: &Value) -> Option<(String, String, String)> {
    let store = &place["store"];
    let snapshot = store["snapshot"].as_str()?;
    (store["hit"] == true && exists(state, snapshot)).then(|| {
        (
            snapshot.to_string(),
            store["commit"].as_str().unwrap_or_default().to_string(),
            store["path"].as_str().unwrap_or_default().to_string(),
        )
    })
}
