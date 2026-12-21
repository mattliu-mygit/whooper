//! The steps of a review on a provider that run the PR's code (test-gaps, mutation, examples), and the
//! connections step, whose language servers load it, each in the review's sandbox, in copies of the
//! checkouts of its own (STEP_COPY), or, when the sandbox didn't open, in an environment of its own
//! from the review's snapshot (src/review/env_place.rs), as on this Mac they run in the review's
//! checkouts.
//!
//! The review starts `whooper step <name>` on this Mac, as for a review here, with VAR holding the
//! StepPlace and TMPDIR a scratch folder of the step's own. The step reads the run directory and the
//! checkouts' committed files on this Mac, which hold what the environment's checkouts hold, and runs
//! every command it would run in a checkout (go, gremlins, a package's test runner) in the
//! environment instead (Remote::run), which it makes from the snapshot when it runs its first command,
//! then runs the repo's start command in. Paths travel both ways: this Mac's checkouts and scratch
//! folder are /workspace/head, /workspace/base, and SCRATCH_AT in a command's arguments, folder, and
//! variables, and in the scratch folder's files, which go in before each command and come back after
//! it, with the environment's paths in their text and in what the command printed read as this Mac's.
//! Which program runs, and whether a test runner or a package is installed, are asked of the
//! environment too. A server spoken to while it runs, such as gopls, starts there with its stdin open
//! (start), and only its folder, arguments, and variables have their paths mapped.
//! Once the step ends (end), the repo's teardown command runs there, and the environment goes. A
//! failure of the provider's is the step's, which the review goes on without, as for any step.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eevee_sandbox::client::{Provider, Running};
use eevee_sandbox::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Resources, Stream,
};
use serde_json::{Value, json};

use super::env_place::{self, BASE_AT, HEAD_AT};
use crate::fsx::Result;
use crate::proc;

/// The variable that holds a step's StepPlace.
pub const VAR: &str = "WHOOPER_STEP_PLACE";
/// Where the step's scratch folder is in its environment.
const SCRATCH_AT: &str = "/tmp/whooper-scratch";
/// How long a step's environment may live: the longest step's limit (mutation's 15 minutes), the
/// time creating it may take, and the margin.
const LIFETIME: Duration = Duration::from_secs(15 * 60 + 10 * 60 + 5 * 60);
/// How long a question asked of the environment, such as where a program is, may take.
const ASK_LIMIT: Duration = Duration::from_secs(60);
/// The repo's start command, run in /workspace as `sh -c START sh <start>`: what it leaves running,
/// such as a database, keeps running, and its output goes to a file, of which the last lines are
/// printed when it fails.
const START: &str = r#"log=$(mktemp) || exit 125
eval "$1" </dev/null >"$log" 2>&1
status=$?
[ "$status" = 0 ] || tail -c 2000 "$log"
rm -f "$log"
exit $status"#;

/// Where a step in the review's sandbox gets its own copies of the checkouts, in /workspace.
const STEPS_IN: &str = ".whooper-steps";
/// Makes a step's own copies of the checkouts in the review's sandbox, at the folder `$1`, relative
/// to /workspace, where it runs: for the head and the merge base, a git worktree of the commit each
/// has checked out, so what another step or the agent changed in a checkout isn't in the copy, with
/// what git didn't track there when the sandbox opened (NOTE_UNTRACKED), but not what the agent
/// left since (without that list, what git ignores there): a virtualenv, and what is already a
/// link, such as a store's unpacked folder, linked from the checkout by a relative link, and a
/// node_modules folder of the copy's own whose packages are linked from the checkout's, but for
/// links already there, as a workspace package's, kept as they are, so that a relative one leads
/// to the copy's package; so the copies share the installed dependencies; the rest, such as assets the setup built,
/// which Go's //go:embed won't take through a link, copied (sharing blocks where the filesystem
/// can). The linked folders are the checkout's own, so what the agent changes in them a step
/// sees. What the setup changed in
/// tracked files then applies, and each submodule the checkout has filled is linked from it. A
/// copy left by an earlier try goes.
const STEP_COPY: &str = r#"set -e
to=$1
for c in head base; do
  [ -d "$c" ] || continue
  if [ -d "$to/$c" ]; then git -C "$c" worktree remove --force "$PWD/$to/$c" 2>/dev/null || rm -rf "$to/$c"; fi
done
git -C head worktree prune 2>/dev/null || true
mkdir -p "$to"
for c in head base; do
  [ -d "$c" ] || continue
  git -C "$c" worktree add -q -f --detach "$PWD/$to/$c" HEAD
  list="$PWD/.whooper-steps/untracked-$c"
  { if [ -f "$list" ]; then cat "$list"; else git -C "$c" -c core.quotePath=false ls-files -o -i --exclude-standard --directory; fi; } | while IFS= read -r p; do
    p=${p%/}
    case "$p" in ''|.git|.git/*) continue ;; esac
    [ -e "$to/$c/$p" ] || [ -L "$to/$c/$p" ] && continue
    mkdir -p "$to/$c/$(dirname "$p")"
    case "${p##*/}" in
      node_modules) if [ -L "$c/$p" ]; then link=1; else link=modules; fi ;;
      .venv|venv) link=1 ;;
      *) if [ -L "$c/$p" ]; then link=1; else link=; fi ;;
    esac
    if [ "$link" = modules ]; then
      # A folder of its own, each package linked from the checkout's, but a link already there,
      # as a workspace package's, kept as it is, so a relative one leads into the copy.
      mkdir -p "$to/$c/$p"
      for e in "$c/$p"/* "$c/$p"/.[!.]*; do
        [ -e "$e" ] || [ -L "$e" ] || continue
        n=${e##*/}
        case "$n" in
          @*) if [ -d "$e" ] && [ ! -L "$e" ]; then
                mkdir -p "$to/$c/$p/$n"
                for f in "$e"/* "$e"/.[!.]*; do
                  [ -e "$f" ] || [ -L "$f" ] || continue
                  if [ -L "$f" ]; then cp -P "$f" "$to/$c/$p/$n/"; else ln -s "$PWD/$f" "$to/$c/$p/$n/${f##*/}"; fi
                done
                continue
              fi ;;
        esac
        if [ -L "$e" ]; then cp -P "$e" "$to/$c/$p/"; else ln -s "$PWD/$e" "$to/$c/$p/$n"; fi
      done
    elif [ -n "$link" ]; then
      up=$(printf '%s' "$to/$c/$p" | sed 's|[^/]*/|../|g; s|[^/]*$||')
      ln -s "$up$c/$p" "$to/$c/$p" || echo "couldn't link $c/$p into the step's copy" >&2
    else
      cp -a --reflink=auto "$c/$p" "$to/$c/$p" 2>/dev/null ||
        { rm -rf "$to/$c/$p"; cp -a "$c/$p" "$to/$c/$p"; } ||
        echo "couldn't copy $c/$p into the step's copy" >&2
    fi
  done
  changed="$PWD/.whooper-steps/changed-$c"
  if [ -s "$changed" ]; then git -C "$to/$c" apply --binary "$changed"; fi
  git -C "$c" -c core.quotePath=false ls-files -s | awk '$1 == "160000" {print $4}' | while IFS= read -r p; do
    [ -n "$(ls -A "$c/$p" 2>/dev/null)" ] || continue
    rm -rf "$to/$c/$p"
    up=$(printf '%s' "$to/$c/$p" | sed 's|[^/]*/|../|g; s|[^/]*$||')
    ln -s "$up$c/$p" "$to/$c/$p"
  done
done"#;
/// Notes, in /workspace, where it runs, what git doesn't track in each checkout as the review's
/// sandbox opens, before the agent or a step changed anything, which STEP_COPY links, and what the
/// setup changed in tracked files, which STEP_COPY applies.
pub const NOTE_UNTRACKED: &str = r#"mkdir -p .whooper-steps || exit 1
for c in head base; do
  [ -d "$c" ] || continue
  git -C "$c" -c core.quotePath=false ls-files -o --directory > ".whooper-steps/untracked-$c" || exit 1
  git -C "$c" diff --binary HEAD > ".whooper-steps/changed-$c" || exit 1
done"#;

/// Removes a step's copies, at `$1`, relative to /workspace, where it runs, once it ends.
const STEP_UNCOPY: &str = r#"for c in head base; do
  [ -d "$1/$c" ] && { git -C "$c" worktree remove --force "$PWD/$1/$c" 2>/dev/null || rm -rf "$1/$c"; }
done
rm -rf "$1"
git -C head worktree prune 2>/dev/null || true"#;

/// What a step needs of the review's place to make its environment.
#[derive(Clone, Debug)]
pub struct StepPlace {
    /// The provider's name in eevee's config.
    pub provider: String,
    pub image: String,
    /// The environment's CPUs and memory, the environment file's.
    pub resources: Resources,
    pub snapshot: String,
    pub owner: String,
    pub run_id: String,
    /// The review's run directory, whose run.json records the environment.
    pub record: PathBuf,
    /// The hosts the environment reaches, review_network's.
    pub hosts: Vec<String>,
    pub start: Option<String>,
    pub teardown: Option<String>,
    /// This Mac's checkouts of the head and the merge base.
    pub head: PathBuf,
    pub base: PathBuf,
    /// What the environment checks out first when the snapshot is a dependency store's.
    pub checkout: Option<env_place::StoreCheckout>,
    /// The file that says the review's sandbox's id once it opened (env_place::SANDBOX_FILE), or
    /// `none` and why: the step waits for it and then uses the sandbox, ready with the checkouts
    /// and the start command run, instead of an environment of its own, in copies of the
    /// checkouts of its own (STEP_COPY), with the variables in `unset` taken out of its commands'
    /// environment; with none it makes its own, as without a sandbox.
    pub sandbox: Option<PathBuf>,
    /// The variables a step's commands in the sandbox go without: the agent's login secret.
    pub unset: Vec<String>,
}

impl StepPlace {
    /// The place as VAR holds it.
    pub fn to_json(&self) -> String {
        json!({
            "provider": self.provider, "image": self.image, "resources": self.resources,
            "snapshot": self.snapshot,
            "owner": self.owner, "run_id": self.run_id, "record": self.record,
            "hosts": self.hosts, "start": self.start, "teardown": self.teardown,
            "head": self.head, "base": self.base,
            "store_pack": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { pack, .. }) => json!(pack),
                _ => Value::Null,
            },
            "store_head": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { head, .. }) => json!(head),
                _ => Value::Null,
            },
            "store_base": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { base, .. }) => json!(base),
                _ => Value::Null,
            },
            "store_unpack": matches!(self.checkout, Some(env_place::StoreCheckout::Unpack)),
            "sandbox": self.sandbox, "unset": self.unset,
        })
        .to_string()
    }

    /// The place VAR holds, or None for text that isn't one.
    fn from_json(text: &str) -> Option<StepPlace> {
        let v: Value = serde_json::from_str(text).ok()?;
        let text = |k: &str| v[k].as_str().map(str::to_string);
        Some(StepPlace {
            provider: text("provider")?,
            image: text("image")?,
            // A review an older Whooper started writes no resources: its steps take the default.
            resources: match &v["resources"] {
                Value::Null => crate::environment_file::default_resources(),
                r => serde_json::from_value(r.clone()).ok()?,
            },
            snapshot: text("snapshot")?,
            owner: text("owner")?,
            run_id: text("run_id")?,
            record: text("record")?.into(),
            hosts: v["hosts"]
                .as_array()?
                .iter()
                .filter_map(|h| h.as_str().map(str::to_string))
                .collect(),
            start: text("start"),
            teardown: text("teardown"),
            head: text("head")?.into(),
            base: text("base")?.into(),
            checkout: match (text("store_pack"), text("store_head"), text("store_base")) {
                _ if v["store_unpack"] == true => Some(env_place::StoreCheckout::Unpack),
                (Some(pack), Some(head), Some(base)) => Some(env_place::StoreCheckout::Checkout {
                    pack: pack.into(),
                    head,
                    base,
                }),
                _ => None,
            },
            sandbox: text("sandbox").map(PathBuf::from),
            unset: v["unset"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|u| u.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// The step's provider and environment, or why there is none.
type Made = std::result::Result<(Arc<Provider>, EnvironmentId), String>;

/// A step's environment, made at its first command.
pub struct Remote {
    place: StepPlace,
    /// The step's name, the environment's phase label.
    phase: String,
    /// Where this Mac's checkouts of the head and the merge base are in the environment, once it
    /// is made: in the review's sandbox the step's own copies of them, else HEAD_AT and BASE_AT.
    at: OnceLock<(String, String)>,
    /// The step's scratch folder on this Mac, TMPDIR.
    scratch: PathBuf,
    made: Mutex<Option<Made>>,
}

static REMOTE: OnceLock<Remote> = OnceLock::new();

/// Runs step phase in an environment of its own when VAR says so.
pub fn init(phase: &str) -> Result<()> {
    let Ok(text) = std::env::var(VAR) else {
        return Ok(());
    };
    let Some(place) = StepPlace::from_json(&text) else {
        crate::fail!("whooper: {VAR} isn't a step's place: {text}")
    };
    let scratch = std::env::temp_dir();
    fs::create_dir_all(&scratch)?;
    let _ = REMOTE.set(Remote {
        place,
        phase: phase.to_string(),
        at: OnceLock::new(),
        scratch,
        made: Mutex::new(None),
    });
    Ok(())
}

/// The step's environment, when it runs in one.
pub fn remote() -> Option<&'static Remote> {
    REMOTE.get()
}

/// Ends the step's environment, when it made one: the repo's teardown command, but for a stop, then
/// the delete.
pub fn end() {
    if let Some(remote) = remote() {
        remote.end();
    }
}

/// text without the slash a folder's path may end with.
fn trimmed(path: &Path) -> String {
    let text = path.display().to_string();
    match text.len() > 1 {
        true => text.trim_end_matches('/').to_string(),
        false => text,
    }
}

impl Remote {
    /// Where the checkouts are in the environment (`at`), HEAD_AT and BASE_AT until it is made.
    fn at(&self) -> &(String, String) {
        static DEFAULT: OnceLock<(String, String)> = OnceLock::new();
        self.at
            .get()
            .unwrap_or_else(|| DEFAULT.get_or_init(|| (HEAD_AT.to_string(), BASE_AT.to_string())))
    }

    /// The review's sandbox's id, waiting for the review to open it, or None when it didn't.
    fn sandbox(&self) -> Option<String> {
        let file = self.place.sandbox.as_ref()?;
        let deadline = Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT;
        loop {
            if let Ok(text) = fs::read_to_string(file) {
                let text = text.trim();
                return match text.strip_prefix("none") {
                    Some(_) => None,
                    None if text.is_empty() => None,
                    None => Some(text.to_string()),
                };
            }
            if proc::stopping() || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// This Mac's paths and the environment's, longest of this Mac's first.
    fn pairs(&self) -> Vec<(String, String)> {
        let mut pairs = vec![
            (trimmed(&self.place.head), self.at().0.clone()),
            (trimmed(&self.place.base), self.at().1.clone()),
            (trimmed(&self.scratch), SCRATCH_AT.to_string()),
        ];
        pairs.sort_by_key(|(local, _)| std::cmp::Reverse(local.len()));
        pairs
    }

    /// text with this Mac's paths as the environment's.
    pub fn to_remote(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (local, remote) in self.pairs() {
            text = text.replace(&local, &remote);
        }
        text
    }

    /// text with the environment's paths as this Mac's.
    pub fn to_local(&self, text: &str) -> String {
        let mut pairs = self.pairs();
        pairs.sort_by_key(|(_, remote)| std::cmp::Reverse(remote.len()));
        let mut text = text.to_string();
        for (local, remote) in pairs {
            text = text.replace(&remote, &local);
        }
        text
    }

    /// Makes the step's environment, unless it has one or tried. A failure is kept: each command
    /// then exits 127 saying why, and `which` finds nothing.
    pub fn ready(&self) {
        let _ = self.environment();
    }

    /// The step's environment, made from the snapshot, with the repo's start command run, the first
    /// time it is asked for; why there is none.
    fn environment(&self) -> Made {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if made.is_none() {
            *made = Some(self.make());
        }
        made.clone().unwrap_or_else(|| Err("no environment".into()))
    }

    fn make(&self) -> Made {
        let place = &self.place;
        let spec = match crate::config::provider_for("review") {
            Ok(Some(spec)) if spec.name == place.provider => spec,
            Ok(_) => {
                return Err(format!(
                    "eevee's config no longer runs reviews on provider {}",
                    place.provider
                ));
            }
            Err(e) => return Err(e.message),
        };
        let provider = Arc::new(env_place::spawn(&spec).map_err(|e| e.message)?);
        if let Some(sandbox) = self.sandbox() {
            let id = EnvironmentId(sandbox);
            let copy = format!("{STEPS_IN}/{}", self.phase);
            let at = format!("{}/{copy}", eevee::spec::SNAPSHOT_FOLDER);
            let _ = self.at.set((format!("{at}/head"), format!("{at}/base")));
            env_place::note_ran(&place.record, &place.provider, &self.phase, "provider");
            let mut printed = Vec::new();
            let ran = self.exec_in(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    STEP_COPY.into(),
                    "sh".into(),
                    copy,
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
                &mut |_, data| printed.extend_from_slice(data),
            );
            return match ran {
                Ok(0) => Ok((provider, id)),
                Ok(code) => Err(format!(
                    "the step's copy of the checkouts exited {code} in the review's sandbox: {}",
                    String::from_utf8_lossy(&printed).trim()
                )),
                Err(e) => Err(format!(
                    "the step's copy of the checkouts didn't end in the review's sandbox: {e}"
                )),
            };
        }
        let request = CreateRequest {
            definition: EnvironmentDefinition {
                image: place.image.clone(),
                install: None,
                workdir: eevee::spec::SNAPSHOT_FOLDER.to_string(),
                resources: place.resources.clone(),
                lifetime_seconds: LIFETIME.as_secs(),
                network: env_place::network(&place.hosts),
                secrets: vec![],
                services: None,
            },
            labels: env_place::phase_labels(&place.owner, &place.run_id, &self.phase),
            idempotency_key: format!("{}-{}-{}", place.run_id, self.phase, place.owner),
            from_snapshot: Some(eevee_sandbox::types::SnapshotId(place.snapshot.clone())),
        };
        // Retries stop once a create's own deadline (10 minutes) has passed since the first, so a
        // create that hangs costs the review no more than it did before retries.
        let retry_until = Instant::now() + eevee_sandbox::client::Deadlines::default().create;
        let id = env_place::create_retrying(
            &provider,
            &request,
            &format!("the {} step", self.phase),
            &|| proc::stopping() || Instant::now() >= retry_until,
        )
        .map_err(|e| {
            format!(
                "provider {} couldn't create the step's environment: {e}",
                place.provider
            )
        })?;
        let _ = env_place::add_environment(&place.record, &place.provider, &id.0);
        env_place::note_ran(&place.record, &place.provider, &self.phase, "provider");
        if let Err(failure) = ready(
            &provider,
            &place.provider,
            &id,
            place.checkout.as_ref(),
            place.start.as_deref(),
            &[],
            "the step's environment",
        ) {
            self.delete(&provider, &id);
            return Err(failure);
        }
        Ok((provider, id))
    }

    /// Runs argv in folder of environment id until deadline or a stop.
    #[allow(clippy::too_many_arguments)]
    fn exec_in(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        argv: Vec<String>,
        folder: &str,
        env: BTreeMap<String, String>,
        deadline: Instant,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::result::Result<i32, eevee_sandbox::error::Error> {
        let left = deadline.saturating_duration_since(Instant::now());
        let request = ExecRequest {
            argv: self.without_unset(argv),
            cwd: Some(folder.to_string()),
            env,
            timeout_seconds: left.as_secs().max(1),
            stdin: false,
        };
        provider.exec(id, &request, output, &|| {
            proc::stopping() || Instant::now() >= deadline
        })
    }

    /// argv run without the variables the place unsets, the agent's login secret in the review's
    /// sandbox, through env -u.
    fn without_unset(&self, argv: Vec<String>) -> Vec<String> {
        unsetting(&self.place.unset, argv)
    }

    /// Runs program with args in folder with env added, in the step's environment, until deadline,
    /// with the scratch folder's files there before and back after; its exit code, output, and error
    /// output, with this Mac's paths, or None once the deadline or a stop came. A failure of the
    /// provider's reads as a command that couldn't start, code 127.
    pub fn run(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
        deadline: Instant,
    ) -> Option<(i32, String, String)> {
        if proc::stopping() || Instant::now() >= deadline {
            return None;
        }
        let (provider, id) = match self.environment() {
            Ok(made) => made,
            Err(why) => return Some((127, String::new(), why)),
        };
        if let Err(e) = self.push(&provider, &id, deadline) {
            return Some((127, String::new(), e));
        }
        let mut argv = vec![self.to_remote(&program.display().to_string())];
        argv.extend(args.iter().map(|a| self.to_remote(a)));
        let env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), self.to_remote(v)))
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let ran = self.exec_in(
            &provider,
            &id,
            argv,
            &self.to_remote(&folder.display().to_string()),
            env,
            deadline,
            &mut |stream, data| match stream {
                Stream::Stdout => out.extend_from_slice(data),
                _ => err.extend_from_slice(data),
            },
        );
        if proc::stopping() || Instant::now() >= deadline {
            return None;
        }
        let code = match ran {
            Ok(code) => code,
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout => return None,
            Err(e) => {
                return Some((
                    127,
                    String::new(),
                    format!("provider {} couldn't run it: {e}", self.place.provider),
                ));
            }
        };
        if let Err(e) = self.pull(&provider, &id) {
            return Some((127, String::new(), e));
        }
        Some((
            code,
            self.to_local(&String::from_utf8_lossy(&out)),
            self.to_local(&String::from_utf8_lossy(&err)),
        ))
    }

    /// Where program name is on the environment's PATH.
    pub fn which(&self, name: &str) -> Option<PathBuf> {
        let (provider, id) = self.environment().ok()?;
        let mut out = Vec::new();
        let code = self
            .exec_in(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    "command -v \"$1\"".into(),
                    "sh".into(),
                    name.into(),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + ASK_LIMIT,
                &mut |stream, data| {
                    if stream == Stream::Stdout {
                        out.extend_from_slice(data)
                    }
                },
            )
            .ok()?;
        let found = String::from_utf8_lossy(&out).trim().to_string();
        (code == 0 && found.starts_with('/')).then(|| PathBuf::from(found))
    }

    /// Whether path, this Mac's or the environment's, is an executable file in the environment.
    pub fn is_executable(&self, path: &Path) -> bool {
        self.test("-x", path)
    }

    /// Whether path, this Mac's or the environment's, is a file in the environment, such as a package
    /// the repo's setup command installed.
    pub fn is_file(&self, path: &Path) -> bool {
        self.test("-f", path)
    }

    /// Whether test flag holds of path in the environment. It is asked from path's folder, so a
    /// relative name serves where the folder's path is all that maps.
    fn test(&self, flag: &str, path: &Path) -> bool {
        let Ok((provider, id)) = self.environment() else {
            return false;
        };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        self.exec_in(
            &provider,
            &id,
            vec![
                "test".into(),
                flag.into(),
                name.to_string_lossy().into_owned(),
            ],
            &self.to_remote(&folder.display().to_string()),
            BTreeMap::new(),
            Instant::now() + ASK_LIMIT,
            &mut |_, _| {},
        )
        .is_ok_and(|code| code == 0)
    }

    /// Starts program with args in folder with env added, in the step's environment, with its stdin
    /// open, for a server spoken to while it runs, such as gopls; it ends at deadline at the latest.
    /// Input writes its stdin and Output reads its output; neither maps paths.
    pub fn start(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
        deadline: Instant,
    ) -> std::result::Result<Arc<Running>, String> {
        let (provider, id) = self.environment()?;
        if !provider.capabilities().stdin {
            return Err(format!(
                "provider {} can't keep a command's stdin open",
                self.place.provider
            ));
        }
        let mut argv = vec![self.to_remote(&program.display().to_string())];
        argv.extend(args.iter().map(|a| self.to_remote(a)));
        let request = ExecRequest {
            argv: self.without_unset(argv),
            cwd: Some(self.to_remote(&folder.display().to_string())),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), self.to_remote(v)))
                .collect(),
            timeout_seconds: deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1),
            stdin: true,
        };
        provider
            .start_within(&id, &request, ASK_LIMIT, &|| {
                proc::stopping() || Instant::now() >= deadline
            })
            .map(Arc::new)
            .map_err(|e| format!("provider {} couldn't start it: {e}", self.place.provider))
    }

    /// Puts the scratch folder's files and folders at SCRATCH_AT, with the environment's paths in their
    /// text. An empty folder goes too: a step makes one for a command to write in, such as the folder
    /// of go test's -coverprofile.
    fn push(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        deadline: Instant,
    ) -> std::result::Result<(), String> {
        let mut tar = tar::Builder::new(Vec::new());
        tar.follow_symlinks(false);
        // A folder at at when from is None, else from's file.
        let mut add = |at: &Path, from: Option<&Path>| -> std::io::Result<()> {
            let mut header = tar::Header::new_gnu();
            let bytes = match from {
                None => {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_mode(0o755);
                    Vec::new()
                }
                Some(from) => {
                    header.set_mode(0o644);
                    match String::from_utf8(fs::read(from)?) {
                        Ok(text) => self.to_remote(&text).into_bytes(),
                        Err(e) => e.into_bytes(),
                    }
                }
            };
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, at, bytes.as_slice())
        };
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            for entry in crate::fsx::entries(&self.scratch.join(&folder)) {
                let at = folder.join(entry.file_name().unwrap_or_default());
                match fs::symlink_metadata(&entry) {
                    Ok(m) if m.is_dir() => {
                        add(&at, None).map_err(|e| e.to_string())?;
                        folders.push(at);
                    }
                    Ok(m) if m.is_file() => add(&at, Some(&entry)).map_err(|e| e.to_string())?,
                    _ => {}
                }
            }
        }
        let tar = tar.into_inner().map_err(|e| e.to_string())?;
        provider
            .put_within(
                id,
                SCRATCH_AT,
                &tar,
                deadline.saturating_duration_since(Instant::now()),
                &|| proc::stopping() || Instant::now() >= deadline,
            )
            .map_err(|e| {
                format!(
                    "provider {} couldn't put the step's files: {e}",
                    self.place.provider
                )
            })
    }

    /// Brings SCRATCH_AT's files back into the scratch folder, with this Mac's paths in their text.
    fn pull(&self, provider: &Provider, id: &EnvironmentId) -> std::result::Result<(), String> {
        let tar = provider.get(id, SCRATCH_AT).map_err(|e| {
            format!(
                "provider {} couldn't get the step's files: {e}",
                self.place.provider
            )
        })?;
        let mut archive = tar::Archive::new(tar.as_slice());
        let entries = archive.entries().map_err(|e| e.to_string())?;
        for entry in entries {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let Ok(path) = entry.path().map(|p| p.into_owned()) else {
                continue;
            };
            if path
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            {
                continue;
            }
            let to = self.scratch.join(&path);
            if entry.header().entry_type().is_dir() {
                let _ = fs::create_dir_all(&to);
            } else if entry.header().entry_type().is_file() {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                let bytes = match String::from_utf8(bytes) {
                    Ok(text) => self.to_local(&text).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                if let Some(parent) = to.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&to, bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Deletes environment id, and its record once the delete succeeded.
    fn delete(&self, provider: &Provider, id: &EnvironmentId) {
        match provider.delete(id) {
            Ok(()) => {
                let _ =
                    env_place::remove_environment(&self.place.record, &self.place.provider, &id.0);
            }
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::NotFound => {
                let _ =
                    env_place::remove_environment(&self.place.record, &self.place.provider, &id.0);
            }
            Err(e) => eprintln!(
                "whooper-step: provider {} couldn't delete environment {}, which run.json keeps for whooper clean: {e}",
                self.place.provider, id.0
            ),
        }
    }

    fn end(&self) {
        let made = self.made.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(Ok((provider, id))) = made else {
            return;
        };
        // The review's sandbox stays for the review: only the step's copies go.
        if self
            .at
            .get()
            .is_some_and(|(head, _)| head.contains(STEPS_IN))
        {
            let _ = self.exec_in(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    STEP_UNCOPY.into(),
                    "sh".into(),
                    format!("{STEPS_IN}/{}", self.phase),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + env_place::TEARDOWN_LIMIT,
                &mut |_, _| {},
            );
            return;
        }
        if let Some(teardown) = self.place.teardown.as_ref().filter(|_| !proc::stopping()) {
            match self.exec_in(
                &provider,
                &id,
                vec!["sh".into(), "-c".into(), teardown.clone()],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + env_place::TEARDOWN_LIMIT,
                &mut |_, _| {},
            ) {
                Ok(0) => {}
                Ok(code) => eprintln!(
                    "whooper-step: the repo's teardown command exited {code} in environment {}",
                    id.0
                ),
                Err(e) => eprintln!(
                    "whooper-step: the repo's teardown command didn't end in environment {}: {e}",
                    id.0
                ),
            }
        }
        self.delete(&provider, &id);
    }
}

/// Readies environment id of provider (named provider_name), made from the snapshot, for
/// commands: checks out from the dependency store first, when its snapshot is one, then runs the
/// repo's start command, which may leave a database running. what names the environment in a
/// failure, such as "the step's environment" or "the review's sandbox".
pub fn ready(
    provider: &Provider,
    provider_name: &str,
    id: &EnvironmentId,
    checkout: Option<&env_place::StoreCheckout>,
    start: Option<&str>,
    unset: &[String],
    what: &str,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT;
    if let Some(checkout) = checkout {
        let pack = match checkout.pack() {
            Some(pack) => fs::read(pack)
                .map_err(|e| format!("couldn't read the store checkout's pack: {e}"))?,
            None => Vec::new(),
        };
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        for (n, part) in pack.chunks(env_place::put_part()).enumerate() {
            let tar = env_place::part_tar(n, part).map_err(|e| e.message)?;
            provider
                .put_within(
                    id,
                    env_place::STORE_PARTS_AT,
                    &tar,
                    deadline.saturating_duration_since(Instant::now()),
                    &stopped,
                )
                .map_err(|e| {
                    format!("provider {provider_name} couldn't put the store checkout's pack: {e}")
                })?;
        }
        let mut printed = Vec::new();
        let rel = env_place::STORE_PARTS_AT.trim_start_matches("/workspace/");
        let ran = exec_at(
            provider,
            id,
            vec![
                "sh".into(),
                "-c".into(),
                env_place::store_checkout(rel, checkout),
            ],
            HEAD_AT,
            deadline,
            &mut |_, data| printed.extend_from_slice(data),
        );
        match ran {
            Ok(0) => {}
            Ok(code) => {
                return Err(format!(
                    "the checkout from the dependency store exited {code} in {what}: {}",
                    String::from_utf8_lossy(&printed).trim()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "the checkout from the dependency store didn't end in {what}: {e}"
                ));
            }
        }
    }
    if let Some(start) = start {
        let mut printed = Vec::new();
        let ran = exec_at(
            provider,
            id,
            unsetting(
                unset,
                vec![
                    "sh".into(),
                    "-c".into(),
                    START.into(),
                    "sh".into(),
                    start.to_string(),
                ],
            ),
            eevee::spec::SNAPSHOT_FOLDER,
            deadline,
            &mut |_, data| printed.extend_from_slice(data),
        );
        match ran {
            Ok(0) => {}
            Ok(code) => {
                return Err(format!(
                    "the repo's start command exited {code} in {what}: {}",
                    String::from_utf8_lossy(&printed).trim()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "the repo's start command didn't end in {what}: {e}"
                ));
            }
        }
    }
    Ok(())
}

/// argv run without the variables in unset, through env -u. No `--`, which BSD env takes for
/// the program: a program's path holds no `=`.
fn unsetting(unset: &[String], argv: Vec<String>) -> Vec<String> {
    if unset.is_empty() {
        return argv;
    }
    let mut wrapped = vec!["env".to_string()];
    for name in unset {
        wrapped.extend(["-u".to_string(), name.clone()]);
    }
    wrapped.extend(argv);
    wrapped
}

/// Runs NOTE_UNTRACKED in environment id.
pub fn note_untracked(
    provider: &Provider,
    id: &EnvironmentId,
    what: &str,
) -> std::result::Result<(), String> {
    let mut printed = Vec::new();
    match exec_at(
        provider,
        id,
        vec!["sh".into(), "-c".into(), NOTE_UNTRACKED.into()],
        eevee::spec::SNAPSHOT_FOLDER,
        Instant::now() + ASK_LIMIT,
        &mut |_, data| printed.extend_from_slice(data),
    ) {
        Ok(0) => Ok(()),
        Ok(code) => Err(format!(
            "listing what git doesn't track exited {code} in {what}: {}",
            String::from_utf8_lossy(&printed).trim()
        )),
        Err(e) => Err(format!(
            "listing what git doesn't track didn't end in {what}: {e}"
        )),
    }
}

/// Starts the repo's start command in environment id of provider (named provider_name), without
/// the variables in unset, and returns it still running once the command has: it then waits on
/// its stdin, so what the command left running stays in its process group until the returned
/// command is cancelled, which ends it all, as an environment's delete would, or lifetime ends.
/// The start command itself has the setup's limit. what names the environment in a failure.
pub fn start_held(
    provider: &Provider,
    provider_name: &str,
    id: &EnvironmentId,
    start: &str,
    unset: &[String],
    lifetime: Duration,
    what: &str,
) -> std::result::Result<eevee_sandbox::client::Running, String> {
    let deadline = Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT;
    let request = ExecRequest {
        argv: unsetting(
            unset,
            vec![
                "sh".into(),
                "-c".into(),
                // The start command alone within the setup's limit, in the held command's process
                // group (--foreground), so cancelling it ends what start left; START holds no `'`.
                format!(
                    "timeout --foreground {} sh -c '{START}' sh \"$1\" || exit $?\necho {STARTED}\nexec cat >/dev/null",
                    eevee::spec::DEFAULT_SETUP_TIMEOUT.as_secs()
                ),
                "sh".into(),
                start.to_string(),
            ],
        ),
        cwd: Some(eevee::spec::SNAPSHOT_FOLDER.to_string()),
        env: BTreeMap::new(),
        timeout_seconds: lifetime.as_secs(),
        stdin: true,
    };
    let running = provider
        .start_within(id, &request, ASK_LIMIT, &|| {
            proc::stopping() || Instant::now() >= deadline
        })
        .map_err(|e| {
            format!("provider {provider_name} couldn't start the repo's start command: {e}")
        })?;
    let mut printed = Vec::new();
    loop {
        if proc::stopping() {
            let _ = running.cancel();
            return Err(format!("the repo's start command didn't end in {what}"));
        }
        match running.next() {
            Some((Stream::Stdout, data)) => {
                printed.extend_from_slice(&data);
                if String::from_utf8_lossy(&printed).contains(STARTED) {
                    return Ok(running);
                }
            }
            Some((_, data)) => printed.extend_from_slice(&data),
            None => {
                let code = running.ended().unwrap_or(-1);
                return Err(format!(
                    "the repo's start command exited {code} in {what}: {}",
                    String::from_utf8_lossy(&printed).trim()
                ));
            }
        }
    }
}

/// What start_held's command prints once the start command has run.
const STARTED: &str = "whooper-start-command-ran";

/// Runs argv in folder of environment id until deadline or a stop.
fn exec_at(
    provider: &Provider,
    id: &EnvironmentId,
    argv: Vec<String>,
    folder: &str,
    deadline: Instant,
    output: &mut dyn FnMut(Stream, &[u8]),
) -> std::result::Result<i32, eevee_sandbox::error::Error> {
    let left = deadline.saturating_duration_since(Instant::now());
    let request = ExecRequest {
        argv,
        cwd: Some(folder.to_string()),
        env: BTreeMap::new(),
        timeout_seconds: left.as_secs().max(1),
        stdin: false,
    };
    provider.exec(id, &request, output, &|| {
        proc::stopping() || Instant::now() >= deadline
    })
}

/// The stdin of a command start started.
pub struct Input(pub Arc<Running>);

impl Write for Input {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .write(data)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The output of a command start started, its error output dropped; it ends when the command does.
pub struct Output {
    running: Arc<Running>,
    chunk: Vec<u8>,
    at: usize,
}

impl Output {
    pub fn of(running: Arc<Running>) -> Output {
        Output {
            running,
            chunk: Vec::new(),
            at: 0,
        }
    }
}

impl Read for Output {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.running.next() {
                Some((Stream::Stdout, data)) => (self.chunk, self.at) = (data, 0),
                Some(_) => {}
                None => return Ok(0),
            }
        }
        let n = into.len().min(self.chunk.len() - self.at);
        into[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steps_copy_links_packages_but_keeps_workspace_links_leading_into_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let sh = |script: &str, args: &[&str]| {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        sh(
            "git init -q head && cd head && mkdir -p packages/lib packages/app && \
             echo lib > packages/lib/index.ts && echo app > packages/app/cart.ts && \
             git add . && git -c user.name=t -c user.email=t@t commit -qm c && \
             mkdir -p node_modules/@app node_modules/left-pad && \
             ln -s ../../packages/lib node_modules/@app/lib && echo pad > node_modules/left-pad/i.js",
            &[],
        );
        sh(NOTE_UNTRACKED, &[]);
        sh(STEP_COPY, &[".whooper-steps/x"]);
        let copy = dir.path().join(".whooper-steps/x/head");
        let modules = copy.join("node_modules");
        assert!(!fs::symlink_metadata(&modules).unwrap().is_symlink());
        // The workspace package leads to the copy's own package.
        assert_eq!(
            fs::canonicalize(modules.join("@app/lib")).unwrap(),
            fs::canonicalize(copy.join("packages/lib")).unwrap()
        );
        // An installed package is the checkout's.
        assert_eq!(
            fs::canonicalize(modules.join("left-pad")).unwrap(),
            fs::canonicalize(dir.path().join("head/node_modules/left-pad")).unwrap()
        );
    }

    #[test]
    fn a_place_without_resources_from_an_older_whooper_takes_the_default() {
        let place = StepPlace {
            provider: "p".into(),
            image: "i".into(),
            resources: Resources {
                cpu: "2".into(),
                memory: "3Gi".into(),
            },
            snapshot: "s".into(),
            owner: "o".into(),
            run_id: "r".into(),
            record: "/run".into(),
            hosts: vec![],
            start: None,
            teardown: None,
            head: "/head".into(),
            base: "/base".into(),
            checkout: Some(env_place::StoreCheckout::Checkout {
                pack: "/pack".into(),
                head: "h".into(),
                base: "b".into(),
            }),
            sandbox: Some("/work/provider/sandbox".into()),
            unset: vec!["SECRET".into()],
        };
        let back = StepPlace::from_json(&place.to_json()).unwrap();
        assert_eq!(back.checkout, place.checkout);
        assert_eq!(back.sandbox, place.sandbox);
        assert_eq!(back.unset, place.unset);
        let unpack = StepPlace {
            checkout: Some(env_place::StoreCheckout::Unpack),
            ..place.clone()
        };
        assert_eq!(
            StepPlace::from_json(&unpack.to_json()).unwrap().checkout,
            Some(env_place::StoreCheckout::Unpack)
        );
        let mut json: Value = serde_json::from_str(&place.to_json()).unwrap();
        assert_eq!(
            StepPlace::from_json(&json.to_string()).unwrap().resources,
            place.resources
        );
        json.as_object_mut().unwrap().remove("resources");
        assert_eq!(
            StepPlace::from_json(&json.to_string()).unwrap().resources,
            crate::environment_file::default_resources()
        );
        json["resources"] = json!({"cpu": 2});
        assert!(StepPlace::from_json(&json.to_string()).is_none());
    }
}
