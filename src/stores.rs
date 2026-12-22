//! Dependency stores: for a repo whose environment file names a `store`, a provider snapshot of the
//! default branch's checkout after the store's setup installed its dependencies there, which a
//! review of the repo on that provider starts from instead of running its own setup and making its
//! own snapshot. eevee owns them for every product on this Mac (eevee-env's shared module, eevee's
//! README "Stores on a machine"): the index (<eevee state>/stores/index.json), the environment files
//! (environments/<owner>/<name>.json beside eevee's config), the builds, which only `eevee-env store
//! sync` starts, and eviction. Whooper is one of its products: it finds the store a review starts
//! from (lookup), checks the head and the merge base out over it (src/review/env_place.rs), says
//! what reviews did with stores, and reports what its runs use and the setup snapshots they keep
//! for their asks (report), which count against eevee's [stores] budget_gb.
//!
//! `whooper store sync`, which whooper run starts every 15 minutes (src/round.rs), reports, runs
//! eevee's sync in this process (`whooper eevee-env store sync`, eevee-env's cli), which starts each
//! build due as `whooper eevee-env store build <repo>` in a session of its own and evicts, then
//! deletes the setup snapshots eviction asked Whooper to (requests), unless an ask or a swarm agent
//! took one up meanwhile. A snapshot the provider has no room for has eevee delete old stores and
//! Whooper its least recently used setup snapshots that nothing uses (make_room).
//!
//! A review (lookup) starts from a store that fits its head and merge base: a HIT, whose
//! environments start from the store and check the head and the merge base out over it from a pack
//! made here from the clone (env_place's store checkout). A NEAR MISS, when a store of the recipe
//! exists but none fits, has the review's setup environment start from the newest and run the repo's
//! setup on top, which installs only the difference, before the review's own snapshot
//! (env_place::Place::prepare_near); the store itself is never written. With no store of the recipe
//! yet, a near miss starts from the repo's newest store of an earlier recipe of the same image. With
//! neither, a MISS, the review sets up from the image. run.json's place.store and the review's log
//! say which, and why.
//!
//! Whooper built stores itself before eevee did, into <state>/stores/index.json, from the files
//! [repos."<owner>/<name>"] environment names. `whooper store migrate` moves both to eevee's
//! folders (migrate); until then, for one release, a review reads that index, with a warning, and
//! no store builds. A store Whooper built keeps Whooper's layout (.whooper-store), which the index
//! records by leaving out `archives` and `settings_file`; one eevee built is checked out in it too
//! (env_place's adopt_store).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use eevee_env::shared::{Report, Stores};
use eevee_env::stores::{Git, Index, Kept, Target};
pub use eevee_env::stores::{Lookup, Store};
use serde_json::{Value, json};

use crate::config::Whooper;
use crate::environment_file::EnvironmentFile;
use crate::fsx::{self, Result};
use crate::proc;

/// Whooper's name among eevee's products, in its usage and requests files.
pub const PRODUCT: &str = "whooper";
/// The variable a store's setup saw set to 1 when Whooper built stores, which a migrated file names
/// as its store's `variable` when its setup tests it.
pub const LEGACY_VARIABLE: &str = "WHOOPER_STORE";

/// The stores on this Mac, eevee's: with WHOOPER_STORE_RECENT_SECONDS, which the black-box tests
/// set, sparing a store from eviction for fewer seconds after its use than eevee's 10 minutes.
pub fn shared() -> Result<Stores> {
    let stores = Stores::open().map_err(|e| fsx::Exit::new(1, format!("whooper: {e}")))?;
    Ok(
        match std::env::var("WHOOPER_STORE_RECENT_SECONDS")
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
        {
            Some(seconds) => stores.recent_use(seconds),
            None => stores,
        },
    )
}

/// The index Whooper kept before eevee owned stores.
fn legacy_index(state: &Path) -> PathBuf {
    state.join("stores").join("index.json")
}

/// Whether Whooper's own index is still there: its stores haven't moved to eevee's yet, whether or
/// not eevee has an index of its own, as another product's.
fn unmigrated(state: &Path) -> bool {
    legacy_index(state).is_file()
}

/// The index a review reads: eevee's, or, until `whooper store migrate` moves it, Whooper's own,
/// saying so once per process.
fn index(state: &Path) -> Option<(Index, bool)> {
    let stores = shared().ok()?;
    if unmigrated(state) {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            eprintln!(
                "whooper: warning: Whooper's dependency stores are still in {}; run `whooper store migrate` to move them to eevee, which builds and evicts them now",
                legacy_index(state).display()
            )
        });
        return Some((Index::new(legacy_index(state)), true));
    }
    Some((stores.index(), false))
}

/// git on clone, Whooper's clone of a repo, ending a command at a stop.
pub fn git(clone: &Path) -> Git {
    Git::new(clone).stop_when(proc::stopping)
}

/// The newest store of repo on provider built by env's recipe, which most of its reviews start
/// from: the review's sandbox is asked for from it before lookup decides
/// (env_place::Place::ask_sandbox_early).
pub fn newest(state: &Path, provider: &str, repo: &str, env: &EnvironmentFile) -> Option<Store> {
    index(state)?.0.newest(Target {
        provider,
        repo,
        file: &env.file,
    })
}

/// Where a review of repo on provider, whose environment file is env, of head with merge base base,
/// from clone, starts (eevee-env's Stores::find, which records the store as used by Whooper): None
/// when env names no store, else a store, with a hit's checkout pack small enough to go in with the
/// agent step's other files, in one put of at most 64 MiB, or why none.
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
    let most = eevee_env::stores::PACK_MOST;
    match index(state)? {
        (index, true) => {
            let found = index.lookup(target, &git(clone), head, base, most);
            if let Some(Lookup::Hit(s, _) | Lookup::Near(s, _, _)) = &found {
                let _ = index.mark_used(&s.snapshot, jiff::Timestamp::now().as_second());
            }
            found
        }
        (_, false) => shared()
            .ok()?
            .find(PRODUCT, target, &git(clone), head, base, most),
    }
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

/// Whether the store whose snapshot is id is still in the index.
pub fn exists(state: &Path, snapshot: &str) -> bool {
    index(state).is_some_and(|(index, _)| index.exists(snapshot))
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

/// The setup snapshots runs keep, as eevee-env's eviction counts them: a running review's own goes
/// as it ends, so it counts for nothing.
fn kept(runs: &[RunSnapshot]) -> Vec<Kept> {
    runs.iter()
        .map(|r| Kept {
            provider: r.provider.clone(),
            snapshot: r.snapshot.clone(),
            bytes: r.bytes,
            used: r.used,
            in_use: r.in_use,
            counts: !r.reviewing,
        })
        .collect()
}

/// Makes room for a snapshot of about needed bytes on provider, which answered that it has no room
/// for one (a `quota` error), for the run whose run directory is run (eevee-env's
/// Stores::make_room): eevee deletes stores there past their repo's newest that nothing uses, then
/// Whooper the setup snapshots runs keep there that nothing uses (but run's own), least recently
/// used first, until they free needed bytes. Returns a line for each it deleted or couldn't, which
/// the caller's log keeps.
pub fn make_room(state: &Path, provider: &str, needed: Option<u64>, run: &Path) -> Vec<String> {
    let runs = run_snapshots(state);
    let mut report = report(state, &runs);
    // The run's own snapshot is never one to delete.
    for (k, r) in report.kept.iter_mut().zip(&runs) {
        k.in_use |= r.run == run;
    }
    let stores = match shared() {
        Ok(stores) => stores,
        Err(e) => return vec![e.message],
    };
    let mut deleted = vec![];
    let mut lines = stores.make_room(provider, needed, &report, &mut |i| {
        delete_run_snapshot(&runs[i])
            .map(|line| deleted.push(line))
            .is_some()
    });
    lines.extend(deleted);
    if lines.is_empty() {
        lines.push(format!(
            "found no snapshot on provider {provider} that nothing uses to delete"
        ));
    }
    lines
}

/// Deletes run snapshot r, unless an ask or a swarm agent took it up meanwhile; says what it
/// deleted.
fn delete_run_snapshot(r: &RunSnapshot) -> Option<String> {
    let spec = crate::config::provider_named(&r.provider).ok()??;
    let provider = crate::review::env_place::spawn(&spec).ok()?;
    crate::swarm_place::delete_unused(&r.run, &r.provider, &provider).map(|_| {
        format!(
            "run {}: deleted its setup snapshot {}{}, last used {}",
            fsx::name_of(&r.run),
            r.snapshot,
            r.bytes
                .map(|b| format!(" ({})", crate::clean::size(b)))
                .unwrap_or_default(),
            eevee_env::shared::ago(jiff::Timestamp::now().as_second() - r.used)
        )
    })
}

/// whooper store sync [--quiet]: unless stores haven't moved to eevee yet, reports what Whooper's
/// runs use and keep, runs eevee's sync, which starts the builds due and evicts, and deletes the
/// setup snapshots eviction asked Whooper to. Prints a line per repo, with quiet only for one where
/// a build started or something failed.
pub fn sync(quiet: bool) -> Result<()> {
    // eevee's sync stops at a signal by its own flag, as its git and builds read it.
    eevee_env::shared::stop_on_signals();
    let whooper = Whooper::load()?;
    let state = &whooper.state;
    let stores = shared()?;
    if unmigrated(state) {
        println!(
            "Whooper's dependency stores are still in {}, so none builds; run `whooper store migrate` to move them to eevee",
            legacy_index(state).display()
        );
        return Ok(());
    }
    let runs = run_snapshots(state);
    if let Err(why) = stores.report(PRODUCT, &report(state, &runs)) {
        eprintln!("whooper-store: {why}");
    }
    let me = vec![fsx::me()?.display().to_string(), "eevee-env".to_string()];
    match stores.sync(&me, quiet) {
        Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
        Err(why) => eprintln!("whooper-store: {why}"),
    }
    for asked in stores.requests(PRODUCT) {
        let found = runs
            .iter()
            .find(|r| r.snapshot == asked.snapshot && r.provider == asked.provider);
        if let Some(line) = found.and_then(delete_run_snapshot) {
            println!("{line}");
        }
    }
    Ok(())
}

/// What Whooper reports to eevee: the stores its runs use now, and the setup snapshots runs keep.
fn report(state: &Path, runs: &[RunSnapshot]) -> Report {
    Report {
        in_use: used_now(state).into_iter().collect(),
        kept: kept(runs),
    }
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

/// The lines whooper store status prints: eevee's status, then how reviews used each repo's stores.
fn status_lines(whooper: &Whooper) -> Result<Vec<String>> {
    let state = &whooper.state;
    let stores = shared()?;
    let mut lines = vec![];
    if unmigrated(state) {
        lines.push(format!(
            "Whooper's dependency stores are still in {}; run `whooper store migrate` to move them to eevee.",
            legacy_index(state).display()
        ));
    }
    lines.extend(stores.status());
    let hits = hits(state, 7);
    if !hits.is_empty() {
        lines.push("Reviews in the last 7 days:".into());
    }
    for (repo, (looked, hit, near)) in hits {
        lines.push(format!(
            "  {repo}: {hit} of {looked} started from a store, {near} topped one up"
        ));
    }
    Ok(lines)
}

/// whooper store <action> [repo]: status, sync, rebuild <repo>, which starts eevee's build in a
/// process of its own, and migrate.
pub fn command(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["status"] | ["list"] => {
            let whooper = Whooper::load()?;
            for line in status_lines(&whooper)? {
                println!("{line}");
            }
            Ok(())
        }
        ["sync"] => sync(false),
        ["sync", "--quiet"] => sync(true),
        ["rebuild", repo] => {
            let whooper = Whooper::load()?;
            if unmigrated(&whooper.state) {
                crate::fail!(
                    "whooper-store: Whooper's dependency stores are still in {}; run `whooper store migrate` first",
                    legacy_index(&whooper.state).display()
                )
            }
            let stores = shared()?;
            if stores.building(repo) {
                println!("{repo}: a build of its store runs already");
                return Ok(());
            }
            let me = vec![fsx::me()?.display().to_string(), "eevee-env".to_string()];
            stores
                .spawn_build(&me, repo)
                .map_err(|e| fsx::Exit::new(1, format!("whooper-store: {e}")))?;
            println!(
                "{repo}: started a build of its store from the default branch; whooper store status shows it, and {} its output",
                stores.folder().join("repos").display()
            );
            Ok(())
        }
        ["migrate"] => crate::store_migrate::migrate(),
        _ => crate::fail!(
            "usage: whooper store [status | sync [--quiet] | rebuild <owner/name> | migrate]"
        ),
    }
}

/// whooper eevee-env <args>: eevee-env's command (`eevee-env store ...`), which a sync's builds run
/// as, so a build runs the eevee-env Whooper ships.
pub fn eevee_env(args: &[String]) -> Result<()> {
    let stores = shared()?;
    let me = vec![fsx::me()?.display().to_string(), "eevee-env".to_string()];
    match eevee_env::cli::run(args, &stores, &me) {
        0 => Ok(()),
        code => Err(fsx::Exit::new(code, String::new())),
    }
}

/// The review's log line for a HIT on store, with a checkout pack of pack bytes.
pub fn hit_line(store: &Store, pack: usize) -> String {
    format!(
        "store: hit, the store of {} built {}, with {} of objects to check out",
        store.short_commit(),
        eevee_env::shared::ago(jiff::Timestamp::now().as_second() - store.built_at),
        crate::clean::size(pack as u64)
    )
}

/// The review's log line for a near miss on store, why no store matched, before its setup tops
/// the store up.
pub fn near_line(store: &Store, why: &str) -> String {
    format!(
        "store: near miss, {why}; the setup tops up the store of {} built {}",
        store.short_commit(),
        eevee_env::shared::ago(jiff::Timestamp::now().as_second() - store.built_at),
    )
}

/// What a review that starts from store says of its setup, in the prompt and setup.log: that a
/// store stood for it, and what the store's setup printed.
pub fn setup_text(store: &Store) -> String {
    format!(
        "The environment started from a dependency store: the repo's store setup ran on the default branch at {}, and the head and the merge base were then checked out over it, keeping what the setup installed.\n{}",
        store.short_commit(),
        match store.setup_output.is_empty() {
            true => "the environment's setup printed nothing",
            false => &store.setup_output,
        }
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
