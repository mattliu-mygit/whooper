//! Dependency stores: for a repo whose environment file names a `store` (src/environment_file.rs),
//! a provider snapshot of the default branch's checkout after the store's setup installed its
//! dependencies there, which a review of the repo on that provider starts from instead of running
//! its own setup and making its own snapshot.
//!
//! A store is built (build) from the default branch's newest commit, X, on origin, never from a PR's
//! code: a setup environment of the environment file's image, with its setup_secrets and
//! setup_network, gets a shallow repository of X checked out at /workspace/head, runs the store's
//! setup there with WHOOPER_STORE=1, and is snapshotted, as a review's setup is
//! (src/review/env_place.rs), but with no merge base checked out. The index, <state>/stores/index.json,
//! records each store: its repo, provider, X, the recipe (a hash of the image, the setup, and the
//! lockfile globs, so a changed recipe builds again), each lockfile's git blob ID at X, the snapshot,
//! the image's PATH, its size, its setup's output, and when it was built and last used.
//!
//! `whooper store sync`, which whooper run starts every SYNC_EVERY (src/round.rs), reads the default
//! branch's head on origin for each repo with a store recipe and starts a build, in a process of its
//! own (one per repo at a time, by a flock), when the lockfiles there, or the files `invalidate`
//! matches, match no store of the recipe's,
//! then evicts: past `keep` per repo, least recently used first, and past [review] store_budget_gb,
//! which also counts the setup snapshots runs keep for their asks (run_snapshots), stores across
//! repos and then those snapshots, but never a store a running review, swarm agent, or ask uses,
//! one used in the last RECENT_USE, a repo's newest, or a snapshot an ask uses. A snapshot the
//! provider has no room for evicts the same way, as much as it needs (make_room). `whooper store rebuild <repo>` builds now; `whooper store status`
//! lists the stores, the builds, and how many recent reviews started from one.
//!
//! A review (lookup) starts from the newest store of its recipe on its provider when, for each file
//! the PR changes and each lockfile name, the lockfile of that name nearest above the file is the
//! same at the PR's head as at X, and no file the recipe's `invalidate` matches differs (decide): a
//! HIT. Each environment the review makes then starts from the store and checks out the head and
//! the merge base from a pack of the objects they hold that X lacks, made here from the clone
//! (checkout_pack; env_place::STORE_CHECKOUT). Otherwise, when a store of the recipe exists, a NEAR
//! MISS: the review's setup environment starts from the newest, checks out over it, and runs the
//! repo's setup on top, which installs only the difference, before the review's own snapshot
//! (env_place::Place::prepare_near); the store itself is never written. With no store of the
//! recipe, a MISS, the review sets up from the image as before. run.json's place.store and the
//! review's log say which, and why.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{ReviewPlace, Whooper};
use crate::environment_file::{EnvironmentFile, StoreRecipe};
use crate::fsx::{self, Result};
use crate::{lock, proc};

/// The folder of the stores' index, builds, and locks, in Whooper's state.
const FOLDER: &str = "stores";
const INDEX: &str = "index.json";
/// The most bytes of objects a review's checkout from a store may take: the pack goes in with the
/// agent step's other files, in one put of at most 64 MiB. A PR further from the store sets up.
pub const PACK_MOST: usize = 48 * 1024 * 1024;
/// How long a store's build may take, from its environment's create to its snapshot.
pub const BUILD_LIMIT: Duration = Duration::from_secs(60 * 60);
/// [review] store_budget_gb when the config leaves it out.
pub const BUDGET_GB: f64 = 50.0;
/// How recently a store was used, in seconds, for eviction to leave it: a review records the store
/// in its run.json moments after it picks it.
const RECENT_USE: i64 = 10 * 60;
/// RECENT_USE, or the shorter time WHOOPER_STORE_RECENT_SECONDS gives: the black-box tests set it,
/// so a test of eviction needn't wait 10 minutes.
fn recent_use() -> i64 {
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
/// How long a git command of a lookup or a build may take.
const GIT_LIMIT: Duration = Duration::from_secs(5 * 60);

/// One store, as the index records it.
#[derive(Clone, Debug, PartialEq)]
pub struct Store {
    pub repo: String,
    /// The provider's name in eevee's config.
    pub provider: String,
    /// recipe_key of the environment file it was built by.
    pub recipe: String,
    /// The default branch's commit it holds, X.
    pub commit: String,
    /// Each lockfile at X, by path, and its git blob ID.
    pub lockfiles: BTreeMap<String, String>,
    /// A digest of the files invalidate matches at X (digest), so the default branch's change to
    /// one, such as a new migration, builds a new store.
    pub invalidated: String,
    pub snapshot: String,
    /// The image's PATH, as the build's environment had it.
    pub path: String,
    pub image: String,
    pub size_bytes: u64,
    /// Unix seconds.
    pub built_at: i64,
    pub last_used_at: i64,
    /// What the store's setup printed on its standard output, for a review's prompt.
    pub setup_output: String,
}

impl Store {
    fn to_json(&self) -> Value {
        json!({
            "repo": self.repo, "provider": self.provider, "recipe": self.recipe,
            "commit": self.commit, "lockfiles": self.lockfiles, "invalidated": self.invalidated,
            "snapshot": self.snapshot,
            "path": self.path, "image": self.image, "size_bytes": self.size_bytes,
            "built_at": self.built_at, "last_used_at": self.last_used_at,
            "setup_output": self.setup_output,
        })
    }

    fn from_json(v: &Value) -> Option<Store> {
        let text = |k: &str| v[k].as_str().map(str::to_string);
        Some(Store {
            repo: text("repo")?,
            provider: text("provider")?,
            recipe: text("recipe")?,
            commit: text("commit")?,
            lockfiles: v["lockfiles"]
                .as_object()?
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect(),
            invalidated: text("invalidated").unwrap_or_default(),
            snapshot: text("snapshot")?,
            path: text("path").unwrap_or_default(),
            image: text("image").unwrap_or_default(),
            size_bytes: v["size_bytes"].as_u64().unwrap_or_default(),
            built_at: v["built_at"].as_i64()?,
            last_used_at: v["last_used_at"].as_i64().unwrap_or_default(),
            setup_output: text("setup_output").unwrap_or_default(),
        })
    }

    /// When it was last used, or built when never.
    fn used(&self) -> i64 {
        self.last_used_at.max(self.built_at)
    }
}

fn folder(state: &Path) -> PathBuf {
    state.join(FOLDER)
}

/// The folder of repo's builds and its build's flock.
fn repo_folder(state: &Path, repo: &str) -> PathBuf {
    folder(state).join(repo.replace('/', "-"))
}

/// The stores the index records.
pub fn read(state: &Path) -> Vec<Store> {
    fsx::read_json(&folder(state).join(INDEX))
        .and_then(|v| v["stores"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Store::from_json)
        .collect()
}

/// Changes the index with change, under the flock of the stores' folder.
fn change<T>(state: &Path, change: impl FnOnce(&mut Vec<Store>) -> T) -> Result<T> {
    let dir = folder(state);
    fs::create_dir_all(&dir)?;
    let _held = lock::wait_exclusive(&dir)?;
    let mut stores = read(state);
    let result = change(&mut stores);
    let stores: Vec<Value> = stores.iter().map(Store::to_json).collect();
    fsx::write_file(
        &dir.join(INDEX),
        &(fsx::pretty(&json!({"format": 1, "stores": stores})) + "\n"),
        false,
    )?;
    Ok(result)
}

/// The setup a store of env runs: the store's own, else the environment file's.
pub fn setup_of(env: &EnvironmentFile, recipe: &StoreRecipe) -> Option<String> {
    recipe.setup.clone().or_else(|| env.setup.clone())
}

/// A hash of what makes a store of env's what it is: the image, the setup, and the lockfile globs.
pub fn recipe_key(env: &EnvironmentFile, recipe: &StoreRecipe) -> String {
    use sha2::{Digest, Sha256};
    let text = match (recipe.archive.is_empty(), recipe.prune) {
        (true, _) => json!([env.image, setup_of(env, recipe), recipe.lockfiles]),
        (false, false) => json!([
            env.image,
            setup_of(env, recipe),
            recipe.lockfiles,
            recipe.archive
        ]),
        (false, true) => json!([
            env.image,
            setup_of(env, recipe),
            recipe.lockfiles,
            recipe.archive,
            "prune"
        ]),
    }
    .to_string();
    crate::review::hex(&Sha256::digest(text.as_bytes())[..8])
}

/// Runs git in clone with args within GIT_LIMIT, and returns its output, or why it failed.
fn git(clone: &Path, args: &[&str], input: Option<&[u8]>) -> std::result::Result<Vec<u8>, String> {
    let mut command = crate::ask_read::git_in(clone);
    command
        .args(args)
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = proc::spawn(&mut command).map_err(|e| format!("git didn't start: {e}"))?;
    let writer = input.map(|bytes| {
        let mut stdin = child.stdin.take().expect("piped");
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        })
    });
    let reader = |mut from: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = from.read_to_end(&mut bytes);
            bytes
        })
    };
    let out = reader(Box::new(child.stdout.take().expect("piped")));
    let err = reader(Box::new(child.stderr.take().expect("piped")));
    let ended = proc::wait(&mut child, Some(GIT_LIMIT));
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let out = out.join().unwrap_or_default();
    let err = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    match ended {
        proc::Ended::Exited(0) => Ok(out),
        proc::Ended::Exited(_) => Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            err.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("it said nothing")
                .trim()
        )),
        proc::Ended::TimedOut => Err(format!(
            "git {} ran over {} minutes",
            args.first().copied().unwrap_or(""),
            GIT_LIMIT.as_secs() / 60
        )),
        proc::Ended::Stopped => Err("Whooper was stopped".into()),
    }
}

/// Each file at commit in clone that a glob matches, with its git blob ID, which git reads from the
/// commit's folders alone, so a blob-less clone needs no file's contents.
pub fn lockfiles_at(
    clone: &Path,
    commit: &str,
    globs: &[String],
) -> std::result::Result<BTreeMap<String, String>, String> {
    let globs: Vec<regex::Regex> = globs.iter().map(|g| crate::skills::glob(g)).collect();
    let listed = git(clone, &["ls-tree", "-r", "-z", "--full-tree", commit], None)?;
    Ok(listed
        .split(|&b| b == 0)
        .filter_map(|entry| {
            let entry = std::str::from_utf8(entry).ok()?;
            let (meta, path) = entry.split_once('\t')?;
            let mut meta = meta.split(' ');
            let (_, kind, oid) = (meta.next()?, meta.next()?, meta.next()?);
            (kind == "blob" && globs.iter().any(|g| g.is_match(path)))
                .then(|| (path.to_string(), oid.to_string()))
        })
        .collect())
}

/// The files that differ between base and head, a renamed file under both names.
fn changed_between(
    clone: &Path,
    base: &str,
    head: &str,
) -> std::result::Result<Vec<String>, String> {
    let listed = git(
        clone,
        &["diff", "--name-only", "-z", "--no-renames", base, head],
        None,
    )?;
    Ok(listed
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

/// For each changed file and each name the known lockfiles have, the known lockfile of that name
/// nearest above the file (in its folder, else its folder's, up to the repository's top), as a
/// setup installs in the nearest folder with a lockfile.
pub fn nearest<'a>(changed: &[String], known: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
    let names: BTreeSet<&str> = known
        .iter()
        .map(|p| p.rsplit('/').next().unwrap_or(p))
        .collect();
    let mut found = BTreeSet::new();
    for file in changed {
        for name in &names {
            let mut dir = file.rsplit_once('/').map(|(d, _)| d);
            loop {
                let candidate = match dir {
                    Some(d) => format!("{d}/{name}"),
                    None => name.to_string(),
                };
                if let Some(hit) = known.get(candidate.as_str()) {
                    found.insert(*hit);
                    break;
                }
                match dir {
                    Some(d) => dir = d.rsplit_once('/').map(|(d, _)| d),
                    None => break,
                }
            }
        }
    }
    found
}

/// Whether a review whose PR changes changed, with at_head its head's lockfiles and drift the files
/// that differ between the store's commit and its head, may start from store: Ok, or why not. A
/// file invalidate matches rules the store out when the PR changes it, or when it differs from the
/// store's in the project of a lockfile nearest the PR's changes, such as a migration the default
/// branch added after the PR branched, which the store's setup applied, in the service the PR
/// changes. A file's project is that of the innermost lockfiles above it, so a lockfile at the top
/// of the repository, such as one for the repo's lint tools, holds only the files no other
/// lockfile's folder does.
pub fn decide(
    store: &Store,
    invalidate: &[String],
    changed: &[String],
    drift: &[String],
    at_head: &BTreeMap<String, String>,
) -> std::result::Result<(), String> {
    let invalidate: Vec<regex::Regex> = invalidate.iter().map(|g| crate::skills::glob(g)).collect();
    let invalid = |f: &&String| invalidate.iter().any(|g| g.is_match(f));
    if let Some(file) = changed.iter().find(invalid) {
        return Err(format!(
            "{file} changed, which the store's invalidate rules out"
        ));
    }
    let known: BTreeSet<&str> = store
        .lockfiles
        .keys()
        .chain(at_head.keys())
        .map(String::as_str)
        .collect();
    let touched = nearest(changed, &known);
    for lockfile in &touched {
        match (store.lockfiles.get(*lockfile), at_head.get(*lockfile)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(_), Some(_)) => return Err(format!("{lockfile} changed")),
            (None, _) => return Err(format!("{lockfile} is new since the store")),
            (_, None) => return Err(format!("{lockfile} is gone at the head")),
        }
    }
    let folder = |l: &str| {
        l.rsplit_once('/')
            .map_or(String::new(), |(d, _)| d.to_string())
    };
    // The lockfiles of the deepest folder above file that holds any.
    let innermost = |file: &str| -> Vec<&str> {
        let mut best: Option<usize> = None;
        let mut found = Vec::new();
        for l in &known {
            let d = folder(l);
            if !(d.is_empty() || file.starts_with(&format!("{d}/"))) {
                continue;
            }
            let depth = match d.is_empty() {
                true => 0,
                false => d.matches('/').count() + 1,
            };
            match best {
                Some(b) if depth < b => {}
                Some(b) if depth == b => found.push(*l),
                _ => {
                    best = Some(depth);
                    found = vec![*l];
                }
            }
        }
        found
    };
    let under = |file: &str| innermost(file).iter().any(|l| touched.contains(l));
    if let Some(file) = drift.iter().filter(invalid).find(|f| under(f)) {
        return Err(format!(
            "{file} differs between the store's commit and the head, which the store's invalidate rules out"
        ));
    }
    Ok(())
}

/// The object IDs commits hold, their folders and files, without their history, listing a file
/// whose contents the clone lacks without fetching it.
fn objects(clone: &Path, commits: &[&str]) -> std::result::Result<BTreeSet<String>, String> {
    let mut args = vec!["rev-list", "--objects", "--no-walk", "--missing=allow-any"];
    args.extend(commits.iter().copied());
    let listed = git(clone, &args, None)?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|l| l.split(' ').next())
        .filter(|oid| !oid.is_empty())
        .map(str::to_string)
        .collect())
}

/// A pack of the objects head and base hold that commit, a store's, lacks, from clone: with it, a
/// store's shallow repository of commit checks out both (env_place::STORE_CHECKOUT). Empty when
/// it needs none.
pub fn checkout_pack(
    clone: &Path,
    commit: &str,
    head: &str,
    base: &str,
) -> std::result::Result<Vec<u8>, String> {
    // The head's and the merge base's file contents a blob-less clone dropped since (src/backfill.rs)
    // come back first, in one fetch each; the store's commit's are only listed.
    fetch_contents(clone, head)?;
    fetch_contents(clone, base)?;
    let have = objects(clone, &[commit])?;
    let wanted: Vec<String> = objects(clone, &[head, base])?
        .into_iter()
        .filter(|oid| !have.contains(oid))
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let list = wanted.join("\n") + "\n";
    git(
        clone,
        &["pack-objects", "--stdout", "-q"],
        Some(list.as_bytes()),
    )
}

/// What a review's lookup found: a store to start from, with the pack its checkouts need, or why
/// none.
pub enum Lookup {
    Hit(Box<Store>, Vec<u8>),
    /// No store matches, but one exists for the repo and recipe: the newest, the pack of its
    /// checkouts, and why none matched. The review's setup tops it up (Place::prepare_near).
    Near(Box<Store>, Vec<u8>, String),
    Miss(String),
}

/// The stores of repo on provider built by env's recipe, newest first; none when env names no
/// store.
fn fitting(state: &Path, provider: &str, repo: &str, env: &EnvironmentFile) -> Vec<Store> {
    let Some(recipe) = env.store.as_ref() else {
        return Vec::new();
    };
    let key = recipe_key(env, recipe);
    let mut stores: Vec<Store> = read(state)
        .into_iter()
        .filter(|s| s.repo == repo && s.provider == provider && s.recipe == key)
        .collect();
    stores.sort_by_key(|s| std::cmp::Reverse(s.built_at));
    stores
}

/// The newest store of repo on provider built by env's recipe, which most of its reviews start
/// from: the review's sandbox is asked for from it before lookup decides
/// (env_place::Place::ask_sandbox_early).
pub fn newest(state: &Path, provider: &str, repo: &str, env: &EnvironmentFile) -> Option<Store> {
    fitting(state, provider, repo, env).into_iter().next()
}

/// Where a review of repo on provider, whose environment file is env, of head with merge base base,
/// from clone, starts: None when env names no store, else a store, which the index then records as
/// used now, or why none.
pub fn lookup(
    state: &Path,
    provider: &str,
    repo: &str,
    env: &EnvironmentFile,
    clone: &Path,
    head: &str,
    base: &str,
) -> Option<Lookup> {
    let recipe = env.store.as_ref()?;
    let stores = fitting(state, provider, repo, env);
    if stores.is_empty() {
        let any = read(state).iter().any(|s| s.repo == repo);
        return Some(Lookup::Miss(match any {
            true => {
                "no store matches the environment file's image, setup, and lockfiles yet".into()
            }
            false => "none is built yet".into(),
        }));
    }
    let found = (|| -> std::result::Result<Lookup, String> {
        let changed = changed_between(clone, base, head)?;
        let at_head = lockfiles_at(clone, head, &recipe.lockfiles)?;
        let mut why = None;
        let newest = stores[0].clone();
        for store in stores {
            let drift = changed_between(clone, &store.commit, head)?;
            if let Err(w) = decide(&store, &recipe.invalidate, &changed, &drift, &at_head) {
                why.get_or_insert(w);
                continue;
            }
            let pack = checkout_pack(clone, &store.commit, head, base)?;
            if pack.len() > PACK_MOST {
                why.get_or_insert(format!(
                    "the head and merge base differ from the store's commit by {} of objects, over the {} a checkout from a store carries",
                    crate::clean::size(pack.len() as u64),
                    crate::clean::size(PACK_MOST as u64)
                ));
                continue;
            }
            return Ok(Lookup::Hit(Box::new(store), pack));
        }
        let why = why.unwrap_or_else(|| "no store fits".into());
        // The checkouts of a near miss go to its setup environment in parts, so no size limit.
        let pack = checkout_pack(clone, &newest.commit, head, base)?;
        Ok(Lookup::Near(Box::new(newest), pack, why))
    })();
    let used = |store: &Store| {
        let now = jiff::Timestamp::now().as_second();
        let _ = change(state, |stores| {
            for s in stores.iter_mut().filter(|s| s.snapshot == store.snapshot) {
                s.last_used_at = now;
            }
        });
    };
    Some(match found {
        Ok(Lookup::Hit(store, pack)) => {
            used(&store);
            Lookup::Hit(store, pack)
        }
        Ok(Lookup::Near(store, pack, why)) => {
            used(&store);
            Lookup::Near(store, pack, why)
        }
        Ok(miss) => miss,
        Err(why) => Lookup::Miss(why),
    })
}

/// Whether the store whose snapshot is id is still in the index.
pub fn exists(state: &Path, snapshot: &str) -> bool {
    read(state).iter().any(|s| s.snapshot == snapshot)
}

/// The default branch's newest commit on origin, fetched into clone with the file contents it
/// lacks, which a build checks out.
fn default_head(clone: &Path) -> std::result::Result<String, String> {
    let listed = git(clone, &["ls-remote", "origin", "HEAD"], None)?;
    let head = String::from_utf8_lossy(&listed)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    if head.is_empty() {
        return Err("origin names no default branch".into());
    }
    let known = crate::ask_read::git_in(clone)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["cat-file", "-e", &format!("{head}^{{commit}}")])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !known {
        git(clone, &fetch_args(false, &["origin", &head]), None)?;
    }
    Ok(head)
}

/// Fetches into clone, a blob-less clone or not, the file contents commit holds that it lacks, in
/// one fetch, so the build's shallow repository of commit can be made from it.
fn fetch_contents(clone: &Path, commit: &str) -> std::result::Result<(), String> {
    let listed = crate::ask_read::git_in(clone)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "rev-list",
            "--objects",
            "--no-walk",
            "--missing=print",
            commit,
        ])
        .output()
        .map_err(|e| format!("git didn't start: {e}"))?;
    let missing: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix('?'))
        .map(str::to_string)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let list = missing.join("\n") + "\n";
    git(
        clone,
        &fetch_args(true, &["--stdin", "origin"]),
        Some(list.as_bytes()),
    )
    .map(|_| ())
}

/// The arguments of a fetch as src/backfill.rs's fetch makes it, with rest after them.
fn fetch_args<'a>(only_named: bool, rest: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![];
    if only_named {
        args.extend(["-c", "fetch.negotiationAlgorithm=noop"]);
    }
    args.extend([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--recurse-submodules=no",
        "--no-auto-gc",
        "--filter=blob:none",
    ]);
    args.extend(rest);
    args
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

/// A digest of a lockfile map, which a build's record keeps.
fn digest(lockfiles: &BTreeMap<String, String>) -> String {
    use sha2::{Digest, Sha256};
    crate::review::hex(&Sha256::digest(json!(lockfiles).to_string().as_bytes())[..8])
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
    let key = recipe_key(&place.environment, &recipe);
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
                &store.commit[..store.commit.len().min(12)],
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
    let commit = default_head(clone).map_err(failed)?;
    let lockfiles = lockfiles_at(clone, &commit, &recipe.lockfiles).map_err(failed)?;
    let invalidated = digest(&lockfiles_at(clone, &commit, &recipe.invalidate).map_err(failed)?);
    record["commit"] = json!(commit);
    record["lockfiles"] = json!(digest(&lockfiles));
    record["invalidated"] = json!(invalidated);
    write_build_record(&whooper.state, repo, record.clone())?;
    fetch_contents(clone, &commit).map_err(failed)?;
    let key = recipe_key(&place.environment, recipe);
    let mut environment = place.environment.clone();
    let Some(setup) = setup_of(&place.environment, recipe) else {
        return Err(failed(
            "its environment file's store names no setup, and the file none either".into(),
        ));
    };
    environment.setup = Some(format!(
        "{STORE_VARIABLE}=1; export {STORE_VARIABLE}\n{setup}"
    ));
    let image = environment.image.clone();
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
    let built = place.build_store(clone, &commit, &recipe.archive, recipe.prune);
    place.end();
    let built = built?;
    let now = jiff::Timestamp::now().as_second();
    let store = Store {
        repo: repo.to_string(),
        provider,
        recipe: key,
        commit,
        lockfiles,
        invalidated,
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
        let Ok((place, recipe)) = recipe_place(&whooper, &repo) else {
            continue;
        };
        let (line, loud) = sync_one(&whooper, &repo, &place, &recipe, now);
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
fn sync_one(
    whooper: &Whooper,
    repo: &str,
    place: &ReviewPlace,
    recipe: &StoreRecipe,
    now: i64,
) -> (String, bool) {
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
    let key = recipe_key(&place.environment, recipe);
    let found = default_head(&clone).and_then(|head| {
        let lockfiles = lockfiles_at(&clone, &head, &recipe.lockfiles)?;
        let invalidated = digest(&lockfiles_at(&clone, &head, &recipe.invalidate)?);
        Ok((head, lockfiles, invalidated))
    });
    let (head, lockfiles, invalidated) = match found {
        Ok(found) => found,
        Err(why) => return (format!("couldn't read its default branch: {why}"), true),
    };
    let stores: Vec<Store> = read(state)
        .into_iter()
        .filter(|s| s.repo == repo && s.provider == place.provider.name && s.recipe == key)
        .collect();
    if let Some(store) = stores
        .iter()
        .find(|s| s.lockfiles == lockfiles && s.invalidated == invalidated)
    {
        return (
            format!(
                "its store of {} matches the default branch's lockfiles",
                &store.commit[..store.commit.len().min(12)]
            ),
            false,
        );
    }
    let last = build_record(state, repo);
    if last["ok"] == false
        && last["recipe"] == key.as_str()
        && last["lockfiles"] == digest(&lockfiles).as_str()
        && last["invalidated"] == invalidated.as_str()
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
    let why = if stores.is_empty() {
        "it has none of its recipe"
    } else if stores.iter().any(|s| s.lockfiles == lockfiles) {
        "files the store's invalidate matches changed on the default branch"
    } else {
        "the default branch's lockfiles changed"
    };
    match spawn_build(state, repo) {
        Ok(()) => (
            format!(
                "started a build of its store at {}, as {why}",
                &head[..head.len().min(12)]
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

/// What eviction keeps for each repo: how many of its stores, and its recipe now.
pub struct Policy {
    pub keep: usize,
    pub recipe: String,
}

/// The stores to delete, by index in stores: a repo's beyond its keep, least recently used first,
/// and those of an old recipe or a repo with no policy; then, while the rest take more than budget
/// bytes, the least recently used across repos. Never one in in_use, one used within RECENT_USE of
/// now, a repo's newest of its recipe, or one of a repo in unknown, whose policy can't be read now,
/// though those count against the budget.
pub fn choose(
    stores: &[Store],
    policies: &BTreeMap<String, Policy>,
    unknown: &BTreeSet<String>,
    budget: u64,
    in_use: &BTreeSet<String>,
    now: i64,
) -> Vec<usize> {
    let recent = recent_use();
    let spared = |s: &Store| {
        in_use.contains(&s.snapshot) || now - s.used() < recent || unknown.contains(&s.repo)
    };
    let mut newest: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, s) in stores.iter().enumerate() {
        if policies.get(&s.repo).is_some_and(|p| p.recipe == s.recipe)
            && newest
                .get(s.repo.as_str())
                .is_none_or(|&j| stores[j].built_at < s.built_at)
        {
            newest.insert(&s.repo, i);
        }
    }
    let mut order: Vec<usize> = (0..stores.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(stores[i].used()));
    let mut doomed = BTreeSet::new();
    let mut kept: BTreeMap<&str, usize> = BTreeMap::new();
    for &i in &order {
        let s = &stores[i];
        let current = policies.get(&s.repo).filter(|p| p.recipe == s.recipe);
        let keep = match current {
            Some(p) => {
                let n = kept.entry(&s.repo).or_default();
                *n += 1;
                *n <= p.keep || newest.get(s.repo.as_str()) == Some(&i)
            }
            None => false,
        };
        if !keep && !spared(s) {
            doomed.insert(i);
        }
    }
    let mut total: u64 = (0..stores.len())
        .filter(|i| !doomed.contains(i))
        .map(|i| stores[i].size_bytes)
        .sum();
    for &i in order.iter().rev() {
        if total <= budget {
            break;
        }
        let s = &stores[i];
        if doomed.contains(&i) || spared(s) || newest.get(s.repo.as_str()) == Some(&i) {
            continue;
        }
        doomed.insert(i);
        total = total.saturating_sub(s.size_bytes);
    }
    doomed.into_iter().collect()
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
                if let Some(recipe) = &place.environment.store {
                    policies.insert(
                        repo,
                        Policy {
                            keep: recipe.keep,
                            recipe: recipe_key(&place.environment, recipe),
                        },
                    );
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
    let doomed = choose(
        &stores,
        &policies,
        &unknown,
        budget.saturating_sub(in_runs),
        &used_now(state),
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
                    &s.commit[..s.commit.len().min(12)],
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
                &s.commit[..s.commit.len().min(12)],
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
        &store.commit[..store.commit.len().min(12)],
        ago(jiff::Timestamp::now().as_second() - store.built_at),
        crate::clean::size(pack as u64)
    )
}

/// The review's log line for a near miss on store, why no store matched, before its setup tops
/// the store up.
pub fn near_line(store: &Store, why: &str) -> String {
    format!(
        "store: near miss, {why}; the setup tops up the store of {} built {}",
        &store.commit[..store.commit.len().min(12)],
        ago(jiff::Timestamp::now().as_second() - store.built_at),
    )
}

/// What a review that starts from store says of its setup, in the prompt and setup.log: that a
/// store stood for it, and what the store's setup printed.
pub fn setup_text(store: &Store) -> String {
    format!(
        "The environment started from a dependency store: the repo's store setup ran on the default branch at {}, and the head and the merge base were then checked out over it, keeping what the setup installed.\n{}",
        &store.commit[..store.commit.len().min(12)],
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

#[cfg(test)]
mod tests {
    use super::*;

    fn store(lockfiles: &[(&str, &str)]) -> Store {
        Store {
            repo: "o/r".into(),
            provider: "p".into(),
            recipe: "k".into(),
            commit: "x".into(),
            lockfiles: lockfiles
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            invalidated: String::new(),
            snapshot: "s".into(),
            path: String::new(),
            image: "i".into(),
            size_bytes: 0,
            built_at: 0,
            last_used_at: 0,
            setup_output: String::new(),
        }
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn files(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn the_nearest_lockfile_of_each_name_above_a_changed_file_counts() {
        let known: BTreeSet<&str> = [
            "go.sum",
            "services/a/go.sum",
            "app/bun.lock",
            "app/web/bun.lock",
        ]
        .into_iter()
        .collect();
        let found = nearest(&files(&["services/a/x/y.go", "app/web/src/a.ts"]), &known);
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            ["app/web/bun.lock", "go.sum", "services/a/go.sum"]
        );
        let found = nearest(&files(&["README.md"]), &known);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), ["go.sum"]);
        let found = nearest(&files(&["app/bun.lock"]), &known);
        assert!(found.contains("app/bun.lock"));
    }

    #[test]
    fn a_review_starts_from_a_store_while_the_lockfiles_nearest_its_changes_match() {
        let s = store(&[("app/bun.lock", "1"), ("svc/go.sum", "2")]);
        let head = map(&[("app/bun.lock", "1"), ("svc/go.sum", "3")]);
        // The PR changes the app only: svc's go.sum differs, but nothing it changes is under it.
        assert_eq!(decide(&s, &[], &files(&["app/a.ts"]), &[], &head), Ok(()));
        assert_eq!(
            decide(&s, &[], &files(&["svc/main.go"]), &[], &head),
            Err("svc/go.sum changed".into())
        );
        assert_eq!(
            decide(
                &s,
                &[],
                &files(&["app/bun.lock"]),
                &[],
                &map(&[("app/bun.lock", "9")])
            ),
            Err("app/bun.lock changed".into())
        );
        let new = map(&[
            ("app/bun.lock", "1"),
            ("svc/go.sum", "2"),
            ("new/go.sum", "4"),
        ]);
        assert_eq!(
            decide(&s, &[], &files(&["new/x.go"]), &[], &new),
            Err("new/go.sum is new since the store".into())
        );
        assert_eq!(
            decide(
                &s,
                &["svc/migrations/**".into()],
                &files(&["svc/migrations/1.sql"]),
                &[],
                &head
            ),
            Err("svc/migrations/1.sql changed, which the store's invalidate rules out".into())
        );
        // A migration the default branch added since the PR branched, which the store applied,
        // rules the store out for a PR in its service, but not for one elsewhere.
        let same = map(&[("app/bun.lock", "1"), ("svc/go.sum", "2")]);
        let invalidate = ["svc/migrations/**".to_string()];
        let drift = files(&["svc/migrations/2.sql", "svc/x.go"]);
        assert_eq!(
            decide(&s, &invalidate, &files(&["svc/x.go"]), &drift, &same),
            Err("svc/migrations/2.sql differs between the store's commit and the head, which the store's invalidate rules out".into())
        );
        assert_eq!(
            decide(&s, &invalidate, &files(&["app/a.ts"]), &drift, &same),
            Ok(())
        );
        // A lockfile at the top, for the repo's tools, is nearest a change outside both projects,
        // but the migration is svc's, whose go.sum is the innermost above it.
        let s = store(&[
            ("bun.lock", "0"),
            ("app/bun.lock", "1"),
            ("svc/go.sum", "2"),
        ]);
        let same = map(&[
            ("bun.lock", "0"),
            ("app/bun.lock", "1"),
            ("svc/go.sum", "2"),
        ]);
        assert_eq!(
            decide(&s, &invalidate, &files(&["docs/a.ts"]), &drift, &same),
            Ok(())
        );
        assert!(decide(&s, &invalidate, &files(&["svc/x.go"]), &drift, &same).is_err());
        // A migration in no project of its own is the top lockfile's.
        let drift = files(&["db/2.sql"]);
        assert!(
            decide(
                &s,
                &["db/**".to_string()],
                &files(&["docs/a.ts"]),
                &drift,
                &same
            )
            .is_err()
        );
    }

    fn sized(repo: &str, recipe: &str, snapshot: &str, built: i64, used: i64, size: u64) -> Store {
        Store {
            repo: repo.into(),
            recipe: recipe.into(),
            snapshot: snapshot.into(),
            built_at: built,
            last_used_at: used,
            size_bytes: size,
            ..store(&[])
        }
    }

    #[test]
    fn eviction_keeps_the_most_recently_used_per_repo_and_spares_those_in_use() {
        let now = 1_000_000;
        let day = 86400;
        let stores = vec![
            sized("a", "k", "a1", now - 9 * day, now - 9 * day, 1),
            sized("a", "k", "a2", now - 5 * day, now - day, 1),
            sized("a", "k", "a3", now - 2 * day, now - 2 * day, 1),
            sized("a", "old", "a4", now - 20 * day, now - 20 * day, 1),
            sized("gone", "k", "g1", now - 3 * day, now - 3 * day, 1),
            sized("a", "k", "a5", now - 30 * day, now - 60, 1),
        ];
        let policies = BTreeMap::from([(
            "a".to_string(),
            Policy {
                keep: 2,
                recipe: "k".into(),
            },
        )]);
        let picked = |in_use: &[&str], budget: u64| -> Vec<&str> {
            let in_use = in_use.iter().map(|s| s.to_string()).collect();
            choose(&stores, &policies, &BTreeSet::new(), budget, &in_use, now)
                .into_iter()
                .map(|i| stores[i].snapshot.as_str())
                .collect()
        };
        // a5 was used a minute ago, so it and a2 are the two most recent; a3 is a's newest.
        assert_eq!(picked(&[], 100), ["a1", "a4", "g1"]);
        assert_eq!(picked(&["a1", "g1"], 100), ["a4"]);
        // Over the budget, the least recently used go too, but never a repo's newest or one just used.
        assert_eq!(picked(&[], 1), ["a1", "a2", "a4", "g1"]);
        // A repo whose environment file can't be read keeps its stores, which still count against
        // the budget, so another repo's go instead.
        let unknown = BTreeSet::from(["gone".to_string()]);
        let kept = |budget: u64| -> Vec<&str> {
            choose(&stores, &policies, &unknown, budget, &BTreeSet::new(), now)
                .into_iter()
                .map(|i| stores[i].snapshot.as_str())
                .collect()
        };
        assert_eq!(kept(100), ["a1", "a4"]);
        assert_eq!(kept(3), ["a1", "a2", "a4"]);
    }
}
