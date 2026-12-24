//! `whooper sandbox run [--fresh] [--pr <n>] [--repo <owner/name>] -- <command>`: runs a build or
//! test command of a checkout in a sandbox on the provider eevee's config names for reviews, from the
//! repo's dependency store, rather than on this Mac, and `whooper sandbox delete` deletes the check
//! sandbox the checkout used.
//!
//! From a checkout of a repo that has a store (src/stores.rs), it makes a commit of the checkout's
//! files as they are, committed and not (what git ignores left out), and sends a pack of the
//! objects that commit holds that the sandbox's head checkout lacks (the store's commit, and a
//! review's head and merge base), as eevee-env's checkout pack is made. There, as a user of its own
//! (env_step::CHECK_USER), in a copy of the head checkout of its own (a git worktree whose installed
//! dependencies are linked from the checkout, as a review step's copy is), it checks that commit
//! out, runs the command in the folder of the copy that matches the one it was started from,
//! streams what the command prints, and exits with the command's exit code. The copy stays between
//! checks, so what git ignores there, such as `target/` or a build cache, and the user's home with
//! its caches (Go's build cache, npm's), stay too; what the command left running stops after it.
//!
//! Where it runs: the sandbox the PR's review kept for its follow-ups (src/kept.rs), while one is
//! alive for the PR (`--pr`, else the review whose head the checkout's HEAD contains), so an
//! automatic fix agent's checks run where the review ran; else a check sandbox of the checkout's own,
//! opened from the repo's newest store, with [check] resources (8 CPUs and 16 GiB by default), which
//! stays [review] sandbox_keep_minutes after its last check and goes at once with `delete`.
//! `--fresh` opens a new check sandbox in place of the checkout's. Check sandboxes count against
//! [review] provider_parallel with the reviews running: a check that would pass it waits.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eevee_env::runner::{self, Command as EnvCommand, Runner};
use eevee_sandbox::types::{EnvironmentId, ExecRequest, SnapshotId, Stream};
use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Object, Result};
use crate::kept::{self, Leased, Want};
use crate::proc;
use crate::review::env_place;
use crate::review::env_step::{self, CHECK_COPY, CHECK_USER, STEPS_IN};
use eevee_os::signals;
use eevee_os::spawn::Spawn;

pub const USAGE: &str = "usage: whooper sandbox run [--fresh] [--pr <n>] [--repo <owner/name>] -- <command> [args...]\n       whooper sandbox delete [--repo <owner/name>]";

/// How long a check's command may run.
pub const CHECK_LIMIT: Duration = Duration::from_secs(60 * 60);
/// Where the pack goes in the sandbox, relative to /workspace.
const PACK_AT: &str = ".whooper-check-pack";
/// The most a check's pack may hold.
const PACK_MOST: usize = 512 << 20;

/// Readies the check's copy, as root in /workspace: joins the pack's parts into the head
/// checkout's objects, then makes the copy (env_step's STEP_COPY, given as $6) when there is none
/// yet, or its user's home is gone.
const PREPARE: &str = r#"set -e
pack=$1 copy=$2 user=$3 home=$4 scratch=$5
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*'
if [ -d "$pack" ]; then cat "$pack"/part-* | git -C head index-pack --stdin >/dev/null; rm -rf "$pack"; fi
if [ ! -f "$copy/.admin" ] || [ ! -e "$copy/head/.git" ] || [ ! -d "$home" ]; then
  sh -c "$6" sh "$copy" "$user" "$home" "$scratch"
fi"#;

/// Checks the check's commit `$1` out in the copy, as its user, in it: what git doesn't track
/// there goes, but what it ignores, such as build output, and the dependencies linked from the
/// head checkout, listed in `$2`.
/// git says it couldn't lock the head checkout's packed-refs, root's, as it drops a ref the copy
/// doesn't have, which changes nothing; only other errors show.
const CHECKOUT: &str = r#"set -e
e="$HOME/.checkout-error"
git checkout -q -f --detach "$1" 2>"$e" || { cat "$e" >&2; exit 1; }
grep -v 'packed-refs.lock' "$e" >&2 || true
set -- "$2"
list=$1; shift
if [ -f "$list" ]; then
  while IFS= read -r p; do p=${p%/}; [ -n "$p" ] && set -- "$@" -e "/$p"; done < "$list"
fi
git clean -fdq "$@""#;

/// Runs the check's command, `$@`, as its user: a Cargo home the user can't write, as a store's,
/// root's, which Cargo writes its locks and unpacked sources in, is replaced by one in the user's
/// home that links the store's downloads and git checkouts, made once.
const RUN: &str = r#"if [ -n "${CARGO_HOME:-}" ] && [ -d "$CARGO_HOME" ] && [ ! -w "$CARGO_HOME" ]; then
  own="$HOME/.cargo"
  if [ ! -d "$own/registry" ]; then
    mkdir -p "$own/registry"
    for e in "$CARGO_HOME"/*; do
      [ -e "$e" ] || continue
      n=${e##*/}
      [ "$n" = registry ] || ln -s "$e" "$own/$n"
    done
    for e in "$CARGO_HOME"/registry/index "$CARGO_HOME"/registry/cache; do
      [ -e "$e" ] && ln -s "$e" "$own/registry/${e##*/}"
    done
  fi
  export CARGO_HOME="$own"
fi
exec "$@""#;

struct Args {
    fresh: bool,
    delete: bool,
    pr: Option<i64>,
    repo: Option<String>,
    command: Vec<String>,
}

fn parse(args: &[String]) -> Result<Args> {
    let usage = || Exit::new(2, USAGE);
    let (delete, args) = match args.split_first() {
        Some((action, rest)) if action == "run" => (false, rest),
        Some((action, rest)) if action == "delete" => (true, rest),
        _ => return Err(usage()),
    };
    let mut parsed = Args {
        fresh: false,
        delete,
        pr: None,
        repo: None,
        command: Vec::new(),
    };
    let mut at = 0;
    while at < args.len() {
        match args[at].as_str() {
            "--fresh" if !delete => parsed.fresh = true,
            "--pr" if !delete => {
                at += 1;
                parsed.pr = Some(
                    args.get(at)
                        .and_then(|n| n.trim_start_matches('#').parse().ok())
                        .ok_or_else(usage)?,
                );
            }
            "--repo" => {
                at += 1;
                parsed.repo = Some(
                    args.get(at)
                        .filter(|r| r.contains('/'))
                        .ok_or_else(usage)?
                        .clone(),
                );
            }
            "--" => {
                at += 1;
                break;
            }
            a if a.starts_with("--") => return Err(usage()),
            _ => break,
        }
        at += 1;
    }
    parsed.command = args[at..].to_vec();
    if parsed.command.is_empty() != parsed.delete {
        return Err(usage());
    }
    Ok(parsed)
}

/// Why `whooper check` refuses arguments: it only runs a round now, and the command or --done it was
/// given belongs to whooper sandbox.
pub fn not_check(args: &[String]) -> Exit {
    match args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--done")
    {
        true => Exit::new(
            2,
            "whooper check runs a review round now and takes no --done; delete this checkout's check sandbox with whooper sandbox delete",
        ),
        false => Exit::new(
            2,
            "whooper check runs a review round now and takes no command; run the command in a sandbox with whooper sandbox run -- <command>",
        ),
    }
}

fn say(line: &str) {
    eprintln!("whooper sandbox: {line}");
}

/// git in folder, with what it printed, or why it failed: without the logins and the Forge key
/// agents never get, since the checkout's config, which an agent may write, can run commands, and
/// whooper run runs this for agents (src/sandbox_host.rs).
fn git(
    folder: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    input: Option<&[u8]>,
) -> std::result::Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args(args)
        .envs(env.iter().copied())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in crate::agent::github::REMOVED {
        command.env_remove(name);
    }
    let mut child = command
        .spawn_locked()
        .map_err(|e| format!("git didn't start: {e}"))?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("piped");
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    match out.status.success() {
        true => Ok(out.stdout),
        false => Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// The repository on GitHub a remote URL names, as owner/name: `git@github.com:o/n.git`,
/// `https://github.com/o/n`, or a local clone whose own origin names one.
fn repo_of_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("git@github.com:")
        .or_else(|| url.split_once("github.com/").map(|(_, r)| r))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

/// The repo of the checkout at top, from its origin, following a local clone's origin once.
fn repo_of(top: &Path) -> Option<String> {
    let url = text(git(top, &["remote", "get-url", "origin"], &[], None).ok()?);
    repo_of_url(&url).or_else(|| {
        let local = Path::new(url.trim_start_matches("file://"));
        let url = text(git(local, &["remote", "get-url", "origin"], &[], None).ok()?);
        repo_of_url(&url)
    })
}

/// A commit of the checkout at top's files as they are, tracked or not, but what git ignores, with
/// no parent, so its pack needs no history: made through an index of its own, with fixed names
/// and dates, so the same files give the same commit.
fn files_commit(top: &Path) -> Result<String> {
    let index = text(
        git(
            top,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            &[],
            None,
        )
        .map_err(|e| Exit::new(1, format!("whooper sandbox: {e}")))?,
    );
    let scratch = tempfile::tempdir()?;
    let ours = scratch.path().join("index");
    let _ = std::fs::copy(&index, &ours);
    let ours = ours.display().to_string();
    let env = [
        ("GIT_INDEX_FILE", ours.as_str()),
        ("GIT_AUTHOR_NAME", "whooper check"),
        ("GIT_AUTHOR_EMAIL", "check@whooper.invalid"),
        ("GIT_AUTHOR_DATE", "1700000000 +0000"),
        ("GIT_COMMITTER_NAME", "whooper check"),
        ("GIT_COMMITTER_EMAIL", "check@whooper.invalid"),
        ("GIT_COMMITTER_DATE", "1700000000 +0000"),
    ];
    let failed = |e: String| {
        Exit::new(
            1,
            format!("whooper sandbox: couldn't record the checkout's files: {e}"),
        )
    };
    git(top, &crate::local::ADD_FILES, &env, None).map_err(failed)?;
    let tree = text(git(top, &["write-tree"], &env, None).map_err(failed)?);
    Ok(text(
        git(
            top,
            &["commit-tree", &tree, "-m", "whooper check"],
            &env,
            None,
        )
        .map_err(failed)?,
    ))
}

/// The objects commit holds in the repository at folder, a missing one's ID too.
fn objects(folder: &Path, commit: &str) -> Option<std::collections::HashSet<String>> {
    git(
        folder,
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
        &[("GIT_NO_LAZY_FETCH", "1")],
        None,
    )
    .ok()?;
    let listed = git(
        folder,
        &[
            "rev-list",
            "--objects",
            "--no-walk",
            "--missing=print",
            commit,
        ],
        &[("GIT_NO_LAZY_FETCH", "1")],
        None,
    )
    .ok()?;
    Some(
        String::from_utf8_lossy(&listed)
            .lines()
            .filter_map(|l| l.split(' ').next())
            .map(|o| o.trim_start_matches('?').to_string())
            .filter(|o| !o.is_empty())
            .collect(),
    )
}

/// The pack of the objects commit, in the checkout at top, holds that none of have does: each of
/// have read from the checkout, else from Whooper's clone of repo. Fails when neither holds any.
fn pack(top: &Path, commit: &str, have: &[String], repo: &str) -> Result<Vec<u8>> {
    let clone = crate::config::repo_clone(repo);
    let mut held = std::collections::HashSet::new();
    let mut found = false;
    for c in have {
        if let Some(objects) = objects(top, c).or_else(|| objects(&clone, c)) {
            held.extend(objects);
            found = true;
        }
    }
    if !found {
        crate::fail!(
            "whooper sandbox: neither this checkout nor Whooper's clone of {repo} has the sandbox's commit {}; fetch it (git fetch origin) and try again",
            have.first().map_or("", |c| &c[..c.len().min(12)])
        )
    }
    let wanted: Vec<String> = objects(top, commit)
        .unwrap_or_default()
        .into_iter()
        .filter(|o| !held.contains(o))
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let list = wanted.join("\n") + "\n";
    let pack = git(
        top,
        &["pack-objects", "--stdout", "-q"],
        &[],
        Some(list.as_bytes()),
    )
    .map_err(|e| {
        Exit::new(
            1,
            format!("whooper sandbox: couldn't pack the checkout's files: {e}"),
        )
    })?;
    if pack.len() > PACK_MOST {
        crate::fail!(
            "whooper sandbox: the checkout's changes come to {}, over the {} a check sends; commit less, or add what is large to .gitignore",
            eevee_env::stores::size(pack.len() as u64),
            eevee_env::stores::size(PACK_MOST as u64)
        )
    }
    Ok(pack)
}

/// whooper sandbox's arguments, run.
pub fn command(args: &[String]) -> Result<()> {
    let given = args;
    let args = parse(args)?;
    signals::catch();
    if crate::sandbox_host::relayed() {
        return crate::sandbox_host::relay(&crate::config::state_dir()?, given);
    }
    let whooper = Whooper::load()?;
    let state = whooper.state.clone();
    let cwd = std::env::current_dir()?;
    let top = PathBuf::from(text(
        git(&cwd, &["rev-parse", "--show-toplevel"], &[], None)
            .map_err(|_| Exit::new(1, "whooper sandbox: run it from a git checkout"))?,
    ));
    let top = std::fs::canonicalize(&top).unwrap_or(top);
    let Some(repo) = args.repo.clone().or_else(|| repo_of(&top)) else {
        crate::fail!(
            "whooper sandbox: this checkout's origin names no GitHub repository; say which with --repo <owner/name>"
        )
    };
    if args.delete {
        return delete(&state, &repo, &top);
    }
    let Some(spec) = crate::config::provider_for("review")? else {
        crate::fail!(
            "whooper sandbox: eevee's config names no provider for [whooper] review, where checks run"
        )
    };
    let path = crate::environment_file::path_of(&repo)?;
    if !path.is_file() {
        crate::fail!(
            "whooper sandbox: {repo} has no environment file at {}, so Whooper has no dependency store for it; run the command here",
            path.display()
        )
    }
    let environment = crate::environment_file::read(&path)?;
    kept::sweep_later(&state, false);
    let head = text(git(&top, &["rev-parse", "HEAD"], &[], None).unwrap_or_default());
    let commit = files_commit(&top)?;
    let follow_up = format!("check:{}", top.display());
    let want = Want {
        what: "check",
        follow_up: &follow_up,
        alone: true,
        need: CHECK_LIMIT,
    };
    let mut lease = None;
    if !args.fresh {
        if let Some(pr) = args.pr {
            kept::wait_pending(&state, &repo, pr, &say)?;
        }
        let name = spec.name.clone();
        let review = |r: &Object| {
            kept::str(r, "kind") == kept::REVIEW
                && kept::str(r, "repo") == repo
                && kept::str(r, "provider") == name
                && match args.pr {
                    Some(pr) => r.get("pr").and_then(Value::as_i64) == Some(pr),
                    None => {
                        let at = kept::str(r, "head");
                        !at.is_empty()
                            && git(
                                &top,
                                &["merge-base", "--is-ancestor", at, &head],
                                &[("GIT_NO_LAZY_FETCH", "1")],
                                None,
                            )
                            .is_ok()
                    }
                }
        };
        let own = |r: &Object| {
            kept::str(r, "kind") == kept::CHECK
                && kept::str(r, "repo") == repo
                && kept::str(r, "provider") == name
                && kept::str(r, "checkout") == top.display().to_string()
        };
        for pick in [&review as &dyn Fn(&Object) -> bool, &own] {
            lease = wait_lease(&state, pick, &want)?;
            if lease.is_some() {
                break;
            }
        }
    } else if let Some(old) = kept::all(&state).into_iter().find(|r| {
        kept::str(r, "kind") == kept::CHECK
            && kept::str(r, "repo") == repo
            && kept::str(r, "checkout") == top.display().to_string()
    }) {
        kept::delete_now(&state, kept::str(&old, "id"), "--fresh opened another");
    }
    let provider = Arc::new(env_place::spawn(&spec)?);
    let opened = Instant::now();
    let lease = match lease {
        Some(lease) => {
            say(&match kept::str(&lease.record, "kind") {
                kept::REVIEW => format!(
                    "runs in the sandbox the review of {repo}#{} kept",
                    lease
                        .record
                        .get("pr")
                        .and_then(Value::as_i64)
                        .unwrap_or_default()
                ),
                _ => "runs in this checkout's check sandbox".to_string(),
            });
            lease
        }
        None => open(
            &whooper,
            &spec.name,
            Arc::clone(&provider),
            &environment,
            &repo,
            &top,
            &want,
        )?,
    };
    let record = lease.record.clone();
    let mut file = environment.file.clone();
    if kept::str(&record, "kind") == kept::CHECK {
        file.work_resources = whooper.limits.check_resources.clone();
    }
    let runner = Runner::new(
        Arc::clone(&provider),
        spec.name.clone(),
        file,
        eevee::spec::SNAPSHOT_FOLDER,
        Arc::new(kept::KeptHooks {
            labels: BTreeMap::new(),
            created: None,
            command: "whooper sandbox",
        }),
    )
    .part_size(env_place::put_part())
    .start_limit(eevee::spec::DEFAULT_SETUP_TIMEOUT);
    let code = run(
        &runner,
        &record,
        &lease,
        &follow_up,
        &top,
        &cwd,
        &commit,
        &repo,
        opened,
        &args.command,
    )?;
    drop(lease);
    match code {
        0 => Ok(()),
        code => Err(Exit::new(code.clamp(1, 255), "")),
    }
}

/// A lease on the first kept sandbox pick takes, waiting while another check uses it.
fn wait_lease(
    state: &Path,
    pick: &dyn Fn(&Object) -> bool,
    want: &Want,
) -> Result<Option<kept::Lease>> {
    let mut said = false;
    loop {
        match kept::try_lease(state, pick, want)? {
            Leased::Got(lease) => return Ok(Some(lease)),
            Leased::None => return Ok(None),
            Leased::Busy => {
                if !said {
                    say("waiting for another check in the sandbox to end");
                    said = true;
                }
                proc::check()?;
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

/// Opens a check sandbox for the checkout at top from repo's newest store, with [check] resources,
/// once a slot under [review] provider_parallel is free, and leases it.
fn open(
    whooper: &Whooper,
    name: &str,
    provider: Arc<eevee_sandbox::client::Provider>,
    environment: &crate::environment_file::EnvironmentFile,
    repo: &str,
    top: &Path,
    want: &Want,
) -> Result<kept::Lease> {
    let state = &whooper.state;
    let Some(store) = crate::stores::newest(name, repo, environment) else {
        crate::fail!(
            "whooper sandbox: {repo} has no dependency store on provider {name} yet; `whooper store rebuild {repo}` builds one"
        )
    };
    let key = crate::review::hex(
        &{
            use sha2::{Digest, Sha256};
            Sha256::digest(top.display().to_string().as_bytes())
        }[..6],
    );
    let mut record = Object::new();
    for (k, v) in [
        ("kind", json!(kept::CHECK)),
        ("provider", json!(name)),
        ("repo", json!(repo)),
        ("checkout", json!(top.display().to_string())),
        ("snapshot", json!(store.snapshot)),
        ("path", json!(store.path)),
        ("have", json!([store.commit])),
        ("head", json!(store.commit)),
        (
            "keep_ms",
            json!((whooper.limits.sandbox_keep.max(1.0) * 60_000.0) as i64),
        ),
        ("follow_up", json!("")),
        (
            "expires_at",
            json!(kept::now_ms() + kept::KEEP_LIFETIME.as_millis() as i64),
        ),
    ] {
        record.insert(k.into(), v);
    }
    let placeholder = kept::claim_slot(
        state,
        record,
        whooper.limits.provider_parallel,
        &|| crate::clean::live_runs(state).runs.len(),
        &say,
    )?;
    say(&format!(
        "opening a check sandbox from {repo}'s store at {} ({} CPUs, {})",
        store.short_commit(),
        whooper.limits.check_resources.cpu,
        whooper.limits.check_resources.memory
    ));
    let owner = env_place::owner(state);
    let mut file = environment.file.clone();
    file.work_resources = whooper.limits.check_resources.clone();
    let (state_c, from) = (state.to_path_buf(), placeholder.clone());
    let lifetime = kept::KEEP_LIFETIME;
    let runner = Arc::new(
        Runner::new(
            Arc::clone(&provider),
            name.to_string(),
            file,
            eevee::spec::SNAPSHOT_FOLDER,
            Arc::new(kept::KeptHooks {
                labels: kept::check_labels(&owner, &key),
                created: Some(Box::new(move |id: &EnvironmentId| {
                    let _ = kept::opened(
                        &state_c,
                        &from,
                        &id.0,
                        kept::now_ms() + lifetime.as_millis() as i64,
                    );
                })),
                command: "whooper sandbox",
            }),
        )
        .part_size(env_place::put_part())
        .start_limit(eevee::spec::DEFAULT_SETUP_TIMEOUT),
    );
    let request = runner.work_request(runner::Work {
        from: Some(SnapshotId(store.snapshot.clone())),
        hosts: vec![],
        secrets: vec![],
        lifetime,
        key: format!("check-{key}-{}-{owner}", kept::now_ms()),
    });
    // The store's archives unpacked and what git doesn't track noted, as a review's sandbox has
    // them; the head checkout stays at the store's commit.
    let checkout = env_place::StoreCheckout::Checkout {
        pack: PathBuf::new(),
        head: store.commit.clone(),
        base: String::new(),
    };
    let (puts, command) = env_place::store_ready(
        &checkout,
        Vec::new(),
        Some(&whooper.limits.check_resources.memory),
    );
    let opening = runner.open(
        runner::Open {
            request,
            puts,
            checkout: Some(runner::Checkout {
                command,
                doing: "the checkout from the dependency store".into(),
                limit: eevee::spec::DEFAULT_SETUP_TIMEOUT,
            }),
            start: runner::Start::Run,
            unset: vec![],
            deadline: Instant::now() + eevee_sandbox::client::Deadlines::default().create,
            what: "the check sandbox".into(),
        },
        None,
    );
    let sandbox = match opening.wait() {
        Ok(sandbox) => sandbox,
        Err(why) => {
            kept::drop_opening(state, &placeholder);
            // A created sandbox that didn't ready was deleted; its record goes with it.
            for r in kept::all(state) {
                if kept::str(&r, "checkout") == top.display().to_string()
                    && kept::users(&r)
                        .iter()
                        .any(|u| u["pid"] == json!(std::process::id()))
                {
                    let _ = std::fs::remove_file(
                        kept::folder(state).join(format!("{}.json", kept::str(&r, "id"))),
                    );
                }
            }
            crate::fail!("whooper sandbox: {why}")
        }
    };
    // The placeholder took the sandbox's id as it was created; this process uses it now.
    kept::drop_opening(state, &placeholder);
    let record = match kept::read(state, &sandbox.id.0) {
        Some(record) => record,
        None => kept::opened(
            state,
            &placeholder,
            &sandbox.id.0,
            kept::now_ms() + lifetime.as_millis() as i64,
        )?,
    };
    let mut record = record;
    record.insert("users".into(), json!([]));
    kept::keep(state, record)?;
    let id = sandbox.id.0.clone();
    match kept::try_lease(state, &|r| kept::str(r, "id") == id, want)? {
        Leased::Got(mut lease) => {
            // Its start command ran as it opened: no follow-up came before.
            lease.last_follow_up = want.follow_up.to_string();
            Ok(lease)
        }
        _ => crate::fail!("whooper sandbox: the check sandbox {id} went as it opened"),
    }
}

/// whooper sandbox delete: deletes the check sandbox the checkout at top used for repo.
fn delete(state: &Path, repo: &str, top: &Path) -> Result<()> {
    let mine: Vec<Object> = kept::all(state)
        .into_iter()
        .filter(|r| {
            kept::str(r, "kind") == kept::CHECK
                && kept::str(r, "repo") == repo
                && kept::str(r, "checkout") == top.display().to_string()
        })
        .collect();
    if mine.is_empty() {
        say(
            "this checkout has no check sandbox; a review's sandbox stays for its follow-ups until [review] sandbox_keep_minutes pass without one",
        );
        return Ok(());
    }
    for record in mine {
        let id = kept::str(&record, "id");
        match kept::delete_now(state, id, "its checkout ran whooper sandbox delete") {
            true => say(&format!("deleted this checkout's check sandbox {id}")),
            false => say(&format!(
                "the check sandbox {id} is in use; it goes once its check ends and [review] sandbox_keep_minutes pass"
            )),
        }
    }
    Ok(())
}

/// Runs command in the sandbox record names, leased by lease: readies it for the check, sends the
/// checkout's files at commit, runs the command as the check's user in its copy, in the folder
/// matching cwd, and streams what it prints with the copy's path as the checkout's. Gives its exit
/// code.
#[allow(clippy::too_many_arguments)]
fn run(
    runner: &Runner,
    record: &Object,
    lease: &kept::Lease,
    follow_up: &str,
    top: &Path,
    cwd: &Path,
    commit: &str,
    repo: &str,
    opened: Instant,
    command: &[String],
) -> Result<i32> {
    let id = EnvironmentId(kept::str(record, "id").to_string());
    let unset = kept::unset(record);
    let env = runner.env(&id, "the check's sandbox");
    kept::reset(
        runner,
        record,
        lease,
        follow_up,
        &[CHECK_USER],
        false,
        "whooper sandbox",
    );
    // Where a login is, the check's user must not read it, nor the steps' or the agent's files.
    if !unset.is_empty() && record.get("apart") != Some(&Value::Bool(true)) {
        let others: Vec<u32> = env_step::all_step_users()
            .into_iter()
            .filter(|&u| u != CHECK_USER)
            .collect();
        let checked = env.run(
            &EnvCommand::new(eevee::user::apart_check_among(CHECK_USER, &others)).cwd("/"),
            Instant::now() + env_step::ASK_LIMIT,
            "check that the check's user is kept from the agent's login",
            &mut |_, _| {},
        );
        match checked {
            Ok(code) => {
                if let Some(why) = eevee::user::apart_refusal(CHECK_USER, code) {
                    crate::fail!(
                        "whooper sandbox: the review's sandbox holds the agent's login, and the check's user isn't kept from it: {why}"
                    )
                }
                kept::change(lease.state(), &id.0, |r| {
                    r.insert("apart".into(), json!(true));
                });
            }
            Err(e) => crate::fail!("whooper sandbox: {e}"),
        }
    }
    let have: Vec<String> = record
        .get("have")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().map(str::to_string))
        .collect();
    let pack = pack(top, commit, &have, repo)?;
    let failed = |e: runner::Failure| Exit::new(1, format!("whooper sandbox: {e}"));
    env.put_parts(
        &format!("{}/{PACK_AT}", eevee::spec::SNAPSHOT_FOLDER),
        &pack,
        Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
        "put the checkout's files",
    )
    .map_err(failed)?;
    let copy = format!("{STEPS_IN}/{CHECK_COPY}");
    let home = env_step::step_home(CHECK_USER, &id.0);
    let (code, printed) = env
        .printed(
            &EnvCommand::sh(
                PREPARE,
                [
                    PACK_AT.to_string(),
                    copy.clone(),
                    format!("{CHECK_USER}:{CHECK_USER}"),
                    home.clone(),
                    format!("{copy}.scratch"),
                    env_step::STEP_COPY.to_string(),
                ],
            )
            .without(&unset),
            Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
            "ready the check's copy",
        )
        .map_err(failed)?;
    if code != 0 {
        crate::fail!(
            "whooper sandbox: readying the check's copy exited {code}: {}",
            printed.trim()
        )
    }
    let at = format!("{}/{copy}/head", eevee::spec::SNAPSHOT_FOLDER);
    let mut vars: BTreeMap<String, String> = env_step::step_env(&home).into_iter().collect();
    let file = runner.file();
    for setup in [file.setup.as_ref(), file.store_setup()]
        .into_iter()
        .flatten()
    {
        for (k, v) in setup.settings(eevee::spec::SNAPSHOT_FOLDER) {
            vars.entry(k).or_insert(v);
        }
    }
    if let Some(path) = record
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        vars.insert("PATH".into(), path.to_string());
    }
    let unset_names: Vec<&str> = unset.iter().map(String::as_str).collect();
    let as_user = |argv: Vec<String>| eevee::user::as_user(CHECK_USER, &unset_names, &argv);
    let checked_out = runner.provider().exec(
        &id,
        &ExecRequest {
            argv: as_user(
                ["sh", "-c", CHECKOUT, "sh", commit]
                    .into_iter()
                    .map(String::from)
                    // Relative to the copy's head, in STEPS_IN, as the test provider's / is a
                    // folder of its own.
                    .chain(["../../untracked-head".to_string()])
                    .collect(),
            ),
            cwd: Some(at.clone()),
            env: vars.clone(),
            timeout_seconds: eevee::spec::DEFAULT_SETUP_TIMEOUT.as_secs(),
            stdin: false,
        },
        &mut |_, data| {
            let _ = std::io::stderr().write_all(data);
        },
        &signals::stopping,
    );
    match checked_out {
        Ok(0) => {}
        Ok(code) => {
            crate::fail!("whooper sandbox: checking the checkout's files out exited {code}")
        }
        Err(e) => crate::fail!("whooper sandbox: {e}"),
    }
    let rel = cwd.strip_prefix(top).unwrap_or(Path::new(""));
    let folder = match rel.as_os_str().is_empty() {
        true => at.clone(),
        false => format!("{at}/{}", rel.display()),
    };
    say(&format!(
        "sent {} of changes; ready in {}",
        eevee_env::stores::size(pack.len() as u64),
        kept::span(opened.elapsed().as_secs_f64())
    ));
    let started = Instant::now();
    let local = top.display().to_string();
    let mut lines = [Vec::new(), Vec::new()];
    let mut out = |stream: Stream, data: &[u8]| {
        let k = usize::from(stream != Stream::Stdout);
        lines[k].extend_from_slice(data);
        while let Some(end) = lines[k].iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = lines[k].drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).replace(&at, &local);
            let _ = match k {
                0 => std::io::stdout().write_all(line.as_bytes()),
                _ => std::io::stderr().write_all(line.as_bytes()),
            };
        }
    };
    let deadline = started + CHECK_LIMIT;
    // The command sees git's config as a checkout of the user's own would: its copy and git's
    // folder of it are the user's, so it needs no safe.directory of the steps'.
    for k in ["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"] {
        vars.remove(k);
    }
    let ran = runner.provider().exec(
        &id,
        &ExecRequest {
            argv: as_user(
                ["sh", "-c", RUN, "sh"]
                    .into_iter()
                    .map(String::from)
                    .chain(command.iter().cloned())
                    .collect(),
            ),
            cwd: Some(folder),
            env: vars,
            timeout_seconds: CHECK_LIMIT.as_secs(),
            stdin: false,
        },
        &mut out,
        &|| signals::stopping() || Instant::now() >= deadline,
    );
    for (k, rest) in lines.iter().enumerate() {
        let rest = String::from_utf8_lossy(rest).replace(&at, &local);
        let _ = match k {
            0 => std::io::stdout().write_all(rest.as_bytes()),
            _ => std::io::stderr().write_all(rest.as_bytes()),
        };
    }
    let _ = std::io::stdout().flush();
    // What the command left running goes, as a step's does.
    kept::stop_users(&env, &unset, &[CHECK_USER]);
    let code = match ran {
        Ok(code) => code,
        Err(e)
            if e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout
                || Instant::now() >= deadline =>
        {
            say(&format!(
                "the command ran past {}",
                fsx::limit_text(CHECK_LIMIT.as_secs_f64())
            ));
            124
        }
        Err(_) if signals::stopping() => return Err(proc::stopped()),
        Err(e) => crate::fail!("whooper sandbox: provider couldn't run the command: {e}"),
    };
    say(&format!(
        "exited {code} after {}",
        kept::span(started.elapsed().as_secs_f64())
    ));
    Ok(code)
}

/// What a fix agent's brief says of `whooper sandbox run`, for the review whose run directory is run:
/// when the review ran on a provider and its repo has an environment file, to run builds and tests
/// there rather than on this Mac, but those that need this Mac.
pub fn fix_note(run: &Path) -> Option<String> {
    let ran = fsx::read_json(&run.join("run.json"))?;
    let provider = ran["place"]["provider"].as_str()?;
    let repo = ran["repo"].as_str()?;
    let pr = ran["pr"].as_i64()?;
    crate::environment_file::path_of(repo)
        .ok()?
        .is_file()
        .then_some(())?;
    let me = fsx::me().ok()?;
    Some(format!(
        "Builds and tests: run them with `{} sandbox run --pr {pr} --repo {repo} -- <command>` from your working directory, such as `... -- cargo test --test blackbox gaps` or `... -- go test ./services/api/...`. It runs the command in the review's sandbox on provider {provider}, where the PR's dependencies are installed, with your checkout's files as they are, committed or not, prints what it prints, and exits with its exit code. Use it instead of running builds and tests on this Mac; run here only a check that needs this Mac, such as one in a browser.",
        me.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_names_its_github_repository() {
        assert_eq!(
            repo_of_url("git@github.com:owner/name.git").as_deref(),
            Some("owner/name")
        );
        assert_eq!(
            repo_of_url("https://github.com/owner/name").as_deref(),
            Some("owner/name")
        );
        assert_eq!(
            repo_of_url("https://github.com/owner/name.git/").as_deref(),
            Some("owner/name")
        );
        assert_eq!(repo_of_url("/Users/x/clone"), None);
    }

    #[test]
    fn options_come_before_the_command_with_or_without_a_double_dash() {
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let a = parse(&words("run --fresh --pr 12 -- cargo test --test blackbox")).unwrap();
        assert!(a.fresh && a.pr == Some(12) && !a.delete);
        assert_eq!(a.command, words("cargo test --test blackbox"));
        let b = parse(&words("run --repo o/n go test ./...")).unwrap();
        assert_eq!(b.repo.as_deref(), Some("o/n"));
        assert_eq!(b.command, words("go test ./..."));
        assert!(parse(&words("run")).is_err());
        assert!(parse(&words("run --pr")).is_err());
        assert!(parse(&words("--fresh -- make")).is_err());
    }

    #[test]
    fn delete_takes_only_the_repo() {
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(parse(&words("delete")).unwrap().delete);
        let a = parse(&words("delete --repo o/n")).unwrap();
        assert!(a.delete && a.command.is_empty());
        assert_eq!(a.repo.as_deref(), Some("o/n"));
        assert!(parse(&words("delete -- make")).is_err());
        assert!(parse(&words("delete --fresh")).is_err());
        assert!(parse(&words("delete --pr 12")).is_err());
    }

    #[test]
    fn check_with_arguments_names_the_sandbox_command_they_belong_to() {
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        for args in ["cargo test", "--fresh -- make", "-- grep --done"] {
            let refused = not_check(&words(args));
            assert_eq!(refused.code, 2);
            assert!(
                refused.message.contains("whooper sandbox run -- <command>"),
                "{args}: {}",
                refused.message
            );
        }
        let refused = not_check(&words("--repo o/n --done"));
        assert!(
            refused.message.ends_with("with whooper sandbox delete"),
            "{}",
            refused.message
        );
    }
}
