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
//!
//! In the review's sandbox, which holds the agent's login, a step's commands run as a user of the
//! step's own (step_user: each step its own uid, from STEP_USER up), with a home, caches, and
//! scratch folder of its own and its own copies of the checkouts, once eevee's check finds that
//! user can't read root's, the agent user's, or the other steps' users' variables or files there;
//! when it can, the step runs nothing and says why. Once the step ends, every process of its user,
//! such as what the PR's tests left running, is stopped, and its copies and home go.

use eevee_os::signals;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eevee_sandbox::client::{Provider, Running};
use eevee_sandbox::types::{EnvironmentId, ExecRequest, Resources, Stream};
use serde_json::{Value, json};

use eevee_env::runner::{self, Command as EnvCommand, Hooks, Runner};
use eevee_sandbox::error::Error as SandboxError;

use super::env_place::{self, BASE_AT, HEAD_AT};
use crate::fsx::Result;

/// The variable that holds a step's StepPlace.
pub const VAR: &str = "WHOOPER_STEP_PLACE";
/// Where the step's scratch folder is in its environment.
const SCRATCH_AT: &str = "/tmp/whooper-scratch";
/// How long a step's environment may live: the longest step's limit (the most [review]
/// test_gaps_minutes may be, past mutation's 15 minutes), the time creating it may take, and the
/// margin.
const LIFETIME: Duration =
    Duration::from_secs((LONGEST_STEP_MINUTES * 60.0) as u64 + 10 * 60 + 5 * 60);
const LONGEST_STEP_MINUTES: f64 = crate::config::MAX_TEST_GAPS_MINUTES;
const _: () = assert!(crate::gaps::MUTATION_SECONDS <= LONGEST_STEP_MINUTES * 60.0);
/// How long a question asked of the environment, such as where a program is, may take.
pub(crate) const ASK_LIMIT: Duration = Duration::from_secs(60);
/// Where a step in the review's sandbox gets its own copies of the checkouts, in /workspace.
pub(crate) const STEPS_IN: &str = ".whooper-steps";
/// The first uid and gid a step's commands run as in the review's sandbox, which holds the agent's
/// login: each step's a user of its own (step_user), neither root, as whom the agent and eevee's
/// steps run there and whose processes' variables hold the login, nor eevee's agent user (10001),
/// nor another step's, so the PR's code a step runs can read none of their variables or files
/// (eevee::user::apart_check_among, which each step runs first, refusing the step when it can),
/// and what it leaves running is that step's alone to stop.
pub const STEP_USER: u32 = 10002;
/// The steps that run in the review's sandbox, whose users are STEP_USER up, in this order; any
/// other takes the uid after them.
const STEPS: [&str; 4] = ["connections", "test-gaps", "mutation", "examples"];
/// The user `whooper sandbox run`'s commands run as in a sandbox kept for follow-ups
/// (src/sandbox_check.rs), after the steps' users and the uid any other step takes; its copies are
/// at CHECK_COPY in STEPS_IN.
pub const CHECK_USER: u32 = STEP_USER + STEPS.len() as u32 + 1;
pub const CHECK_COPY: &str = "check";

/// The uid and gid step phase's commands run as in the review's sandbox.
pub fn step_user(phase: &str) -> u32 {
    STEP_USER
        + STEPS
            .iter()
            .position(|s| *s == phase)
            .unwrap_or(STEPS.len()) as u32
}

/// Each step's name, its copies' folder in STEPS_IN, and its user (`uid:gid`), in pairs, which
/// env_place's GIVE_BACK takes to give each step's copies back to its own user.
pub fn step_owners() -> Vec<String> {
    STEPS
        .iter()
        .map(|s| (s.to_string(), step_user(s)))
        .chain([(CHECK_COPY.to_string(), CHECK_USER)])
        .flat_map(|(s, user)| [s, format!("{user}:{user}")])
        .collect()
}

/// Every step's user, which a follow-up in a kept sandbox stops what they left running of
/// (src/kept.rs).
pub fn all_step_users() -> Vec<u32> {
    (STEP_USER..=CHECK_USER).collect()
}

/// Every step's user but phase's, which phase's user is checked apart from.
fn other_step_users(phase: &str) -> Vec<u32> {
    let own = step_user(phase);
    (STEP_USER..=STEP_USER + STEPS.len() as u32)
        .filter(|&u| u != own)
        .collect()
}

/// The step user's home in the review's sandbox, with its caches and temporary folder, the step's
/// own, named by its uid and the sandbox (so two tests' sandboxes, folders on one Mac, don't share
/// one): the image's caches, under /workspace, are root's, and the dependencies there are the
/// step user's to read, never to write.
pub(crate) fn step_home(user: u32, sandbox: &str) -> String {
    let sandbox: String = sandbox
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(40)
        .collect();
    format!("/tmp/whooper-step-{user}-{sandbox}")
}

/// The variables a step's commands in the review's sandbox get unless the step sets them: the
/// step user's home, caches (Go's build cache, npm's, Bun's), and temporary folder, all in its
/// home, and git's safe.directory for any folder, since the checkouts the copies are worktrees of
/// are root's.
pub(crate) fn step_env(home: &str) -> Vec<(String, String)> {
    [
        ("HOME", home.to_string()),
        ("XDG_CACHE_HOME", format!("{home}/.cache")),
        ("GOCACHE", format!("{home}/.cache/go-build")),
        ("npm_config_cache", format!("{home}/.npm")),
        (
            "BUN_INSTALL_CACHE_DIR",
            format!("{home}/.bun/install/cache"),
        ),
        ("TMPDIR", format!("{home}/tmp")),
        ("GIT_CONFIG_COUNT", "1".to_string()),
        ("GIT_CONFIG_KEY_0", "safe.directory".to_string()),
        ("GIT_CONFIG_VALUE_0", "*".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// Puts the tar on its stdin into the step's scratch folder `$1`, run as the step user, so what
/// goes in is that user's own without root changing any file's owner: root's `chown -R` of a
/// folder the step user writes would give it any file of root's it hard-linked there.
const SCRATCH_IN: &str = r#"tar -xf - -C "$1""#;
/// Writes the step's scratch folder `$1` as a tar on its stdout, run as the step user, which reads
/// only what that user may: a plain ustar archive, with no extended headers, nor the AppleDouble
/// entries (COPYFILE_DISABLE) the test provider's bsdtar would add for a file's attributes.
const SCRATCH_OUT: &str = r#"cd "$1" 2>/dev/null || exit 0
COPYFILE_DISABLE=1 tar --format=ustar -cf - ."#;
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
/// copy left by an earlier try goes. A node_modules folder's caches (.vite, .vitest, .cache) aren't
/// linked, so a test runner writes its own in the copy. Then the step user `$2` (`uid:gid`) gets
/// the checkouts' copies, and git's own folder of each worktree, all of which root just made, each
/// folder after what is in it, its home `$3`, mode 0700, and its scratch folder `$4`, empty, each
/// made afresh as root makes it: root never gives the step user what that user, or another step's,
/// could already write, where it could have linked a file of root's or left files for this step. The folder `$1` itself stays root's, as does what the copy
/// links to, for the step user to read. First, so the step user can't replace what
/// the agent, which runs as root, uses there, such as a cache's folder, nothing in /workspace, which
/// a provider may make writable by every user, down to three folders deep, is writable by others
/// but the steps' copies, and it fails when something there still is, or is the step user's.
pub(crate) const STEP_COPY: &str = r#"set -e
to=$1 user=$2 home=$3 scratch=$4
chmod go-w .
find . -maxdepth 3 -xdev -type d -perm -0002 ! -path ./.whooper-steps ! -path './.whooper-steps/*' -exec chmod o-w {} + 2>/dev/null || true
left=$(find . -maxdepth 3 -xdev \( -perm -0002 -type d -o -user "${user%%:*}" \) ! -path ./.whooper-steps ! -path './.whooper-steps/*' -print 2>/dev/null | head -n 3)
if [ -n "$left" ]; then
  echo "these stay the step user's to change in /workspace, where root's processes run: $left" >&2
  exit 1
fi
# An earlier try's copy goes, as STEP_UNCOPY removes it.
if [ -f "$to/.admin" ]; then while IFS= read -r a; do rm -rf "$a"; done < "$to/.admin"; fi
rm -rf "$to"
git -C head worktree prune 2>/dev/null || true
# Root's, so the step user writes only in the checkouts' copies in it, never beside them.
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
          .vite|.vitest|.cache) continue ;;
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
  # Each folder after what is in it (-depth), so the step user, who can write in a folder only
  # once it is theirs, can't put there a link to a file of root's for this to give them.
  # git's own folder of the copy, noted, while root's alone, for STEP_UNCOPY.
  admin=$(git -C "$to/$c" rev-parse --absolute-git-dir)
  printf '%s\n' "$admin" >> "$to/.admin"
  find "$to/$c" "$admin" -depth -exec chown -h "$user" {} +
done
rm -rf "$scratch"
mkdir -m 700 "$scratch"
chown -h "$user" "$scratch"
# The step user's home, with its tmp, made afresh: what is there goes, an earlier try's, or what
# another step's user made first to leave files for this one, and a mkdir that finds something
# there again fails the copy. Root gives the step user only the two folders it has just made,
# while they are its own: anything there may be a link to a file of root's.
rm -rf "$home"
mkdir -m 700 "$home"
mkdir -m 700 "$home/tmp"
chown -h "$user" "$home/tmp" "$home""#;
/// Notes, in /workspace, where it runs, what git doesn't track in each checkout as the review's
/// sandbox opens, before the agent or a step changed anything, which STEP_COPY links, and what the
/// setup changed in tracked files, which STEP_COPY applies.
pub const NOTE_UNTRACKED: &str = r#"mkdir -p .whooper-steps || exit 1
notes=
for c in head base; do
  [ -d "$c" ] || continue
  { git -C "$c" -c core.quotePath=false ls-files -o --directory > ".whooper-steps/untracked-$c" &&
    git -C "$c" diff --binary HEAD > ".whooper-steps/changed-$c"; } &
  notes="$notes $!"
done
for n in $notes; do wait "$n" || exit 1; done"#;

/// Removes a step's copies, at `$1`, relative to /workspace, where it runs, and its home `$2`,
/// once it ends and its user's processes are stopped: with rm, whose walk never follows a link,
/// rather than git worktree remove, whose walk could, and git's own folders of the copies those
/// STEP_COPY noted while they were root's alone, not where the copies' .git files, the step
/// user's, point.
const STEP_UNCOPY: &str = r#"if [ -f "$1/.admin" ]; then while IFS= read -r a; do rm -rf "$a"; done < "$1/.admin"; fi
rm -rf "$1"
if [ -n "$2" ]; then rm -rf "$2"; fi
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
    /// The hosts the environment reaches, work_network's.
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
    /// The step user's home in the review's sandbox (step_home), once the step runs there.
    home: OnceLock<String>,
    made: Mutex<Option<Made>>,
    /// How long the step may hold the sandbox's Go lock, once it asked to (hold_go).
    go_hold: OnceLock<u64>,
    /// The command holding the sandbox's Go lock for the step, while it does.
    go_held: Mutex<Option<Arc<Running>>>,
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
        home: OnceLock::new(),
        made: Mutex::new(None),
        go_hold: OnceLock::new(),
        go_held: Mutex::new(None),
    });
    Ok(())
}

/// The variable naming the file the test-gaps step beside the agent writes once it holds the
/// review's sandbox's Go lock, or won't, which the review waits for before it starts the agent.
pub const GO_LOCK_SAID: &str = "WHOOPER_GO_LOCK_SAID";

/// Writes the file GO_LOCK_SAID names, if any: the step holds the Go lock, or won't.
pub fn said_go_lock() {
    if let Some(file) = std::env::var_os(GO_LOCK_SAID) {
        let _ = fs::write(file, "");
    }
}

/// In the review's sandbox, holds its Go lock (go_lock::hold) for the step's Go part, which may
/// take seconds, from before its environment's copies are made, so the agent's heavy go commands,
/// started beside it, wait for the step's, whose go commands then don't (WHOOPER_GO_HELD); the
/// lock goes at release_go, or as the step ends. Then says so (said_go_lock).
pub fn hold_go(seconds: f64) {
    if let Some(remote) = remote() {
        let copies = eevee::spec::DEFAULT_SETUP_TIMEOUT.as_secs_f64();
        let _ = remote.go_hold.set((seconds + copies).ceil() as u64);
        remote.ready();
    }
    said_go_lock();
}

/// Lets go of the review's sandbox's Go lock, if the step holds it.
pub fn release_go() {
    if let Some(remote) = remote() {
        remote.release_go();
    }
}

/// The step's environment, when it runs in one.
pub fn remote() -> Option<&'static Remote> {
    REMOTE.get()
}

/// Ends the step's environment, when it made one: the repo's teardown command, but for a stop, then
/// the delete.
pub fn end() {
    if let Some(remote) = remote() {
        remote.release_go();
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
            if signals::stopping() || Instant::now() >= deadline {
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
            (trimmed(&self.scratch), self.scratch_at()),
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
    /// then exits 127 saying why, and `which` says it.
    pub fn ready(&self) {
        let _ = self.environment();
    }

    /// The step's environment, made from the snapshot, with the repo's start command run, the first
    /// time it is asked for; why there is none.
    fn environment(&self) -> Made {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if made.is_none() {
            let making = self.make();
            // Said once, as a command that asks which program is there reads none as missing.
            if let Err(why) = &making {
                eprintln!(
                    "whooper-step: the {} step has no environment: {why}",
                    self.phase
                );
            }
            *made = Some(making);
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
            let user = step_user(&self.phase);
            let home = self.home.get_or_init(|| step_home(user, &id.0)).clone();
            let copy = format!("{STEPS_IN}/{}", self.phase);
            let at = format!("{}/{copy}", eevee::spec::SNAPSHOT_FOLDER);
            let _ = self.at.set((format!("{at}/head"), format!("{at}/base")));
            env_place::note_ran(&place.record, &place.provider, &self.phase, "provider");
            if let Some(&seconds) = self.go_hold.get() {
                self.take_go(&provider, &id, seconds);
                said_go_lock();
            }
            // Run as root, with the variables every command there gets, the login among them,
            // which the step user must not read, nor the other steps' users' processes or files.
            let checked = exec_at(
                &provider,
                &id,
                eevee::user::apart_check_among(user, &other_step_users(&self.phase)),
                "/",
                Instant::now() + ASK_LIMIT,
                &mut |_, _| {},
            );
            match checked {
                Ok(code) => {
                    if let Some(why) = eevee::user::apart_refusal(user, code) {
                        return Err(format!(
                            "the step's commands run in the review's sandbox, which holds the agent's login, as a user of their own, and {why}"
                        ));
                    }
                }
                Err(e) => {
                    return Err(self.said(&id, &e, format!(
                        "the check that the step's user is kept from the agent's login didn't end in the review's sandbox: {e}"
                    )));
                }
            }
            let mut printed = Vec::new();
            let ran = self.exec_root(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    STEP_COPY.into(),
                    "sh".into(),
                    copy,
                    format!("{user}:{user}"),
                    home,
                    self.scratch_in_steps(),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
                &mut |_, data| printed.extend_from_slice(data),
            );
            return match ran {
                Ok(0) => {
                    eprintln!(
                        "whooper-step: the {} step runs as uid {user} in the review's sandbox",
                        self.phase
                    );
                    Ok((provider, id))
                }
                Ok(code) => Err(format!(
                    "the step's copy of the checkouts exited {code} in the review's sandbox: {}",
                    String::from_utf8_lossy(&printed).trim()
                )),
                Err(e) => Err(self.said(
                    &id,
                    &e,
                    format!(
                        "the step's copy of the checkouts didn't end in the review's sandbox: {e}"
                    ),
                )),
            };
        }
        // An environment of the step's own, as eevee-env's runner opens one: from the snapshot,
        // reaching work_network's hosts alone, with the checkout from the store and the repo's
        // start command run to its end, side by side.
        let file = eevee_env::EnvironmentFile {
            image: place.image.clone(),
            setup: None,
            setup_secrets: vec![],
            setup_network: eevee_sandbox::types::Network::Off,
            start: place.start.clone(),
            teardown: place.teardown.clone(),
            work_hosts: place.hosts.clone(),
            resources: place.resources.clone(),
            work_resources: place.resources.clone(),
            store: None,
        };
        let hooks = Arc::new(StepRecords {
            place: place.clone(),
            phase: self.phase.clone(),
        });
        let runner = Arc::new(
            Runner::new(
                Arc::clone(&provider),
                place.provider.clone(),
                file,
                eevee::spec::SNAPSHOT_FOLDER,
                hooks,
            )
            .part_size(env_place::put_part())
            .start_limit(eevee::spec::DEFAULT_SETUP_TIMEOUT),
        );
        let request = runner.work_request(runner::Work {
            from: Some(eevee_sandbox::types::SnapshotId(place.snapshot.clone())),
            hosts: vec![],
            secrets: vec![],
            lifetime: LIFETIME,
            key: format!("{}-{}-{}", place.run_id, self.phase, place.owner),
        });
        let (puts, checkout) = match &place.checkout {
            Some(checkout) => {
                let pack = match checkout.pack() {
                    Some(pack) => fs::read(pack)
                        .map_err(|e| format!("couldn't read the store checkout's pack: {e}"))?,
                    None => Vec::new(),
                };
                let (puts, command) = env_place::store_ready(checkout, pack, None);
                (
                    puts,
                    Some(runner::Checkout {
                        command,
                        doing: "the checkout from the dependency store".into(),
                        limit: eevee::spec::DEFAULT_SETUP_TIMEOUT,
                    }),
                )
            }
            None => (Vec::new(), None),
        };
        // Retries stop once a create's own deadline (10 minutes) has passed since the first, so a
        // create that hangs costs the review no more than it did before retries.
        let retry_until = Instant::now() + eevee_sandbox::client::Deadlines::default().create;
        let open = runner::Open {
            request,
            puts,
            checkout,
            start: runner::Start::Run,
            unset: vec![],
            deadline: retry_until,
            what: format!("the {} step", self.phase),
        };
        let sandbox = runner.open(open, None).wait()?;
        Ok((provider, sandbox.id))
    }

    /// Takes the Go lock of sandbox id for up to seconds, as root, waiting up to ASK_LIMIT, as for
    /// an agent's go command that holds it; keeps the command holding it in go_held.
    fn take_go(&self, provider: &Provider, id: &EnvironmentId, seconds: u64) {
        let request = ExecRequest {
            argv: self.without_unset(super::go_lock::hold(seconds)),
            cwd: Some("/".into()),
            env: BTreeMap::new(),
            timeout_seconds: seconds.max(1),
            stdin: false,
        };
        let running = match provider.start_within(id, &request, ASK_LIMIT, &signals::stopping) {
            Ok(running) => Arc::new(running),
            Err(e) => {
                eprintln!("whooper-step: couldn't take the sandbox's go lock: {e}");
                return;
            }
        };
        // A thread reads what it says, to its end, so the wait for it can stop.
        let (said, heard) = std::sync::mpsc::channel();
        let reading = Arc::clone(&running);
        std::thread::spawn(move || {
            let mut out = Vec::new();
            while let Some((stream, data)) = reading.next() {
                if stream == Stream::Stdout {
                    out.extend_from_slice(&data);
                    if out.contains(&b'\n') {
                        let _ = said.send(String::from_utf8_lossy(&out).trim().to_string());
                    }
                }
            }
        });
        match heard.recv_timeout(ASK_LIMIT).as_deref() {
            Ok("held") => {
                eprintln!(
                    "whooper-step: the {} step holds the sandbox's go lock, so its go test runs before the agent's go builds",
                    self.phase
                );
                *self.go_held.lock().unwrap_or_else(|e| e.into_inner()) = Some(running);
            }
            Ok(_) => {}
            Err(_) => {
                eprintln!(
                    "whooper-step: the sandbox's go lock stayed busy, so the {} step's go commands wait for it in turn",
                    self.phase
                );
                let _ = running.cancel();
            }
        }
    }

    /// Lets go of the Go lock, if the step holds it (take_go).
    fn release_go(&self) {
        let held = self
            .go_held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(running) = held {
            let _ = running.cancel();
            let _ = running.ended();
        }
    }

    /// Whether the step holds the Go lock.
    fn holds_go(&self) -> bool {
        self.go_held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Runs a step's command, argv, in folder of environment id until deadline or a stop: in the
    /// review's sandbox as the step user (as_step).
    #[allow(clippy::too_many_arguments)]
    fn exec_in(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        argv: Vec<String>,
        folder: &str,
        mut env: BTreeMap<String, String>,
        deadline: Instant,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::result::Result<i32, eevee_sandbox::error::Error> {
        let argv = self.as_step(argv, &mut env);
        self.exec_root(provider, id, argv, folder, env, deadline, output)
    }

    /// Whether the step runs in the review's sandbox, in copies of its own.
    fn in_sandbox(&self) -> bool {
        self.at
            .get()
            .is_some_and(|(head, _)| head.contains(STEPS_IN))
    }

    /// Where the step's scratch folder is in its environment: in the review's sandbox one of the
    /// step's own, as steps run there at once.
    fn scratch_at(&self) -> String {
        match self.in_sandbox() {
            true => format!(
                "{}/{}",
                eevee::spec::SNAPSHOT_FOLDER,
                self.scratch_in_steps()
            ),
            false => SCRATCH_AT.to_string(),
        }
    }

    /// The step's scratch folder in the review's sandbox, beside its copy, relative to /workspace,
    /// where the commands that put and get its files run, as the test provider has them run on this
    /// Mac: root makes it for the step user, empty, as the step starts (STEP_COPY).
    fn scratch_in_steps(&self) -> String {
        format!("{STEPS_IN}/{}.scratch", self.phase)
    }

    /// argv as a step's command: in the review's sandbox, run as the step's user (step_user), with
    /// step_env's variables added to env where it hasn't them; elsewhere, argv as it is.
    fn as_step(&self, argv: Vec<String>, env: &mut BTreeMap<String, String>) -> Vec<String> {
        if !self.in_sandbox() {
            return argv;
        }
        // Never as root: a step in the sandbox without its home runs nothing.
        let Some(home) = self.home.get() else {
            return [
                "sh",
                "-c",
                "echo 'the step has no home of its own' >&2; exit 126",
            ]
            .map(String::from)
            .to_vec();
        };
        for (k, v) in step_env(home) {
            env.entry(k).or_insert(v);
        }
        let unset: Vec<&str> = self.place.unset.iter().map(String::as_str).collect();
        eevee::user::as_user(step_user(&self.phase), &unset, &argv)
    }

    /// Runs the step's command argv in environment id from /workspace with input on its stdin,
    /// until deadline or a stop; its exit code, and its standard output.
    fn exec_with_input(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        argv: Vec<String>,
        input: &[u8],
        deadline: Instant,
    ) -> std::result::Result<(i32, Vec<u8>, Vec<u8>), eevee_sandbox::error::Error> {
        let mut env = BTreeMap::new();
        let argv = self.without_unset(self.as_step(argv, &mut env));
        let left = deadline.saturating_duration_since(Instant::now());
        let request = ExecRequest {
            argv,
            cwd: Some(eevee::spec::SNAPSHOT_FOLDER.to_string()),
            env,
            timeout_seconds: left.as_secs().max(1),
            stdin: true,
        };
        let stopped = || signals::stopping() || Instant::now() >= deadline;
        let running = provider.start_within(id, &request, left.min(ASK_LIMIT), &stopped)?;
        let written = running.write_stdin(input, true, &stopped);
        if written.is_err() {
            let _ = running.cancel();
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        while let Some((stream, data)) = running.next() {
            match stream {
                Stream::Stdout => out.extend_from_slice(&data),
                _ => err.extend_from_slice(&data),
            }
        }
        let code = running.ended();
        written?;
        Ok((code?, out, err))
    }

    /// Runs argv in folder of environment id until deadline or a stop, as the environment's user,
    /// root, without the variables the place unsets.
    #[allow(clippy::too_many_arguments)]
    fn exec_root(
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
            signals::stopping() || Instant::now() >= deadline
        })
    }

    /// What the step says of the provider's error e, in words, in environment id: when it says the
    /// review's sandbox is gone (env_place::gone), the step tells the review (LOST_FILE), which
    /// opens a new one for the steps after it, prints words, and says the sandbox stopped.
    fn said(&self, id: &EnvironmentId, e: &SandboxError, words: String) -> String {
        let file = self.place.sandbox.as_ref().filter(|_| self.in_sandbox());
        let Some(file) = file.filter(|_| env_place::gone(e.kind, &e.message)) else {
            return words;
        };
        let _ = fs::write(
            file.with_file_name(env_place::LOST_FILE),
            format!("{}\n{}\n{e}\n", id.0, self.phase),
        );
        eprintln!("whooper-step: {words}");
        env_place::STOPPED.to_string()
    }

    /// argv run without the variables the place unsets, the agent's login secret in the review's
    /// sandbox, through env -u.
    fn without_unset(&self, argv: Vec<String>) -> Vec<String> {
        EnvCommand::new(argv).without(&self.place.unset).argv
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
        if signals::stopping() || Instant::now() >= deadline {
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
        let mut env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), self.to_remote(v)))
            .collect();
        // Its go commands run under the lock the step holds, without waiting for it.
        if self.holds_go() {
            env.insert("WHOOPER_GO_HELD".into(), "1".into());
        }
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
        if signals::stopping() || Instant::now() >= deadline {
            return None;
        }
        let code = match ran {
            Ok(code) => code,
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout => return None,
            Err(e) => {
                let words = format!("provider {} couldn't run it: {e}", self.place.provider);
                return Some((127, String::new(), self.said(&id, &e, words)));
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

    /// Where program name is on the environment's PATH: None when it isn't there, or why the
    /// environment couldn't be asked, such as a step environment that failed to start, which a
    /// step reports rather than reading it as a missing program.
    pub fn which(&self, name: &str) -> std::result::Result<Option<PathBuf>, String> {
        let (provider, id) = self
            .environment()
            .map_err(|why| format!("the {} step has no environment: {why}", self.phase))?;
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
            .map_err(|e| {
                let words = format!(
                    "the {} step's environment couldn't say where {name} is: {e}",
                    self.phase
                );
                self.said(&id, &e, words)
            })?;
        let found = String::from_utf8_lossy(&out).trim().to_string();
        Ok((code == 0 && found.starts_with('/')).then(|| PathBuf::from(found)))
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
        .map_err(|e| self.said(&id, &e, format!("couldn't test {}: {e}", path.display())))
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
        let mut env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), self.to_remote(v)))
            .collect();
        let argv = self.as_step(argv, &mut env);
        let request = ExecRequest {
            argv: self.without_unset(argv),
            cwd: Some(self.to_remote(&folder.display().to_string())),
            env,
            timeout_seconds: deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1),
            stdin: true,
        };
        provider
            .start_within(&id, &request, ASK_LIMIT, &|| {
                signals::stopping() || Instant::now() >= deadline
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
        // In the review's sandbox the step user unpacks it, owning what it puts.
        if self.in_sandbox() {
            let argv = vec![
                "sh".into(),
                "-c".into(),
                SCRATCH_IN.into(),
                "sh".into(),
                self.scratch_in_steps(),
            ];
            return match self.exec_with_input(provider, id, argv, &tar, deadline) {
                Ok((0, _, _)) => Ok(()),
                Ok((code, _, err)) => Err(format!(
                    "putting the step's files exited {code}: {}",
                    String::from_utf8_lossy(&err).trim()
                )),
                Err(e) => Err(self.said(
                    id,
                    &e,
                    format!(
                        "provider {} couldn't put the step's files: {e}",
                        self.place.provider
                    ),
                )),
            };
        }
        provider
            .put_within(
                id,
                &self.scratch_at(),
                &tar,
                deadline.saturating_duration_since(Instant::now()),
                &|| signals::stopping() || Instant::now() >= deadline,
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
        // In the review's sandbox the step user packs it, reading only what it may.
        let tar = match self.in_sandbox() {
            true => {
                let argv = vec![
                    "sh".into(),
                    "-c".into(),
                    SCRATCH_OUT.into(),
                    "sh".into(),
                    self.scratch_in_steps(),
                ];
                match self.exec_with_input(provider, id, argv, &[], Instant::now() + ASK_LIMIT) {
                    Ok((0, out, _)) => out,
                    Ok((code, _, err)) => {
                        return Err(format!(
                            "getting the step's files exited {code}: {}",
                            String::from_utf8_lossy(&err).trim()
                        ));
                    }
                    Err(e) => {
                        return Err(self.said(
                            id,
                            &e,
                            format!(
                                "provider {} couldn't get the step's files: {e}",
                                self.place.provider
                            ),
                        ));
                    }
                }
            }
            false => provider.get(id, &self.scratch_at()).map_err(|e| {
                format!(
                    "provider {} couldn't get the step's files: {e}",
                    self.place.provider
                )
            })?,
        };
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
        // The review's sandbox stays for the review: what the step's user left running is stopped,
        // such as a server the PR's tests started, and the step's copies and home go.
        if self.in_sandbox() {
            let user = step_user(&self.phase);
            match self.exec_root(
                &provider,
                &id,
                eevee::user::stop_user(user),
                "/",
                BTreeMap::new(),
                Instant::now() + env_place::TEARDOWN_LIMIT,
                &mut |_, _| {},
            ) {
                Ok(0) => eprintln!(
                    "whooper-step: stopped every process the {} step's user (uid {user}) left running",
                    self.phase
                ),
                Ok(code) => eprintln!(
                    "whooper-step: stopping what the {} step's user (uid {user}) left running exited {code} in the review's sandbox",
                    self.phase
                ),
                Err(e) => eprintln!(
                    "whooper-step: stopping what the {} step's user (uid {user}) left running didn't end in the review's sandbox: {e}",
                    self.phase
                ),
            }
            let _ = self.exec_root(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    STEP_UNCOPY.into(),
                    "sh".into(),
                    format!("{STEPS_IN}/{}", self.phase),
                    self.home.get().cloned().unwrap_or_default(),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + env_place::TEARDOWN_LIMIT,
                &mut |_, _| {},
            );
            return;
        }
        if let Some(teardown) = self
            .place
            .teardown
            .as_ref()
            .filter(|_| !signals::stopping())
        {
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

/// What a step's runner (eevee-env's Runner) tells Whooper: run.json's record of the step's
/// environment, its labels, and the stop.
struct StepRecords {
    place: StepPlace,
    phase: String,
}

impl Hooks for StepRecords {
    fn labels(&self, _role: runner::Role) -> runner::Labels {
        env_place::phase_labels(&self.place.owner, &self.place.run_id, &self.phase)
    }

    fn stopped(&self) -> bool {
        signals::stopping()
    }

    fn created(&self, id: &EnvironmentId, _role: runner::Role) {
        let place = &self.place;
        let _ = env_place::add_environment(&place.record, &place.provider, &id.0);
        env_place::note_ran(&place.record, &place.provider, &self.phase, "provider");
    }

    fn deleted(&self, id: &EnvironmentId, result: std::result::Result<(), &SandboxError>) {
        let place = &self.place;
        match result {
            Ok(()) => {
                let _ = env_place::remove_environment(&place.record, &place.provider, &id.0);
            }
            Err(e) => eprintln!(
                "whooper-step: provider {} couldn't delete environment {}, which run.json keeps for whooper clean: {e}",
                place.provider, id.0
            ),
        }
    }

    fn say(&self, line: &str) {
        eprintln!("whooper-step: {line}");
    }
}

/// Runs argv in folder of environment id until deadline or a stop.
pub(crate) fn exec_at(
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
        signals::stopping() || Instant::now() >= deadline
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
    use eevee_os::spawn::Spawn;

    #[test]
    fn a_steps_copy_links_packages_but_keeps_workspace_links_leading_into_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        // chown stands in for root's, which this test's user hasn't: it gives nothing away.
        let bin = dir.path().join(".bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("chown"), "#!/bin/sh\nexit 0\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(bin.join("chown"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let sh = |script: &str, args: &[&str]| {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .args(args)
                .env("PATH", &path)
                .current_dir(dir.path())
                .output_locked()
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
             ln -s ../../packages/lib node_modules/@app/lib && echo pad > node_modules/left-pad/i.js && \
             mkdir -p node_modules/.vite/vitest",
            &[],
        );
        sh(NOTE_UNTRACKED, &[]);
        // A folder of the checkout's that every user may write isn't, once the copy is made.
        fs::create_dir_all(dir.path().join("head/open")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            dir.path().join("head/open"),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        sh(
            STEP_COPY,
            &[
                ".whooper-steps/x",
                "10002:10002",
                "step-home",
                ".whooper-steps/x.scratch",
            ],
        );
        // The step's scratch folder, empty, the step user's alone.
        let scratch = fs::metadata(dir.path().join(".whooper-steps/x.scratch")).unwrap();
        assert_eq!(scratch.permissions().mode() & 0o777, 0o700);
        // A later try's copy makes the home afresh, so what was left there goes, and gives the step
        // user only the home's folders it just made, and each folder of its copy after what is in
        // it.
        fs::write(dir.path().join("step-home/left"), "x").unwrap();
        let log = dir.path().join("chowned");
        fs::write(
            bin.join("chown"),
            format!(
                "#!/bin/sh\nfor a; do echo \"$a\"; done >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        sh(
            STEP_COPY,
            &[
                ".whooper-steps/y",
                "10002:10002",
                "step-home",
                ".whooper-steps/y.scratch",
            ],
        );
        let chowned = fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = chowned.lines().collect();
        assert!(!dir.path().join("step-home/left").exists());
        let homes: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|l| l.contains("step-home"))
            .collect();
        assert_eq!(homes, ["step-home/tmp", "step-home"], "{chowned}");
        let at = |path: &str| lines.iter().position(|l| *l == path).unwrap();
        assert!(at(".whooper-steps/y/head/packages/lib") < at(".whooper-steps/y/head/packages"));
        assert!(at(".whooper-steps/y/head/packages") < at(".whooper-steps/y/head"));
        assert!(!lines.contains(&".whooper-steps/y"), "{chowned}");
        let open = fs::metadata(dir.path().join("head/open")).unwrap();
        assert_eq!(open.permissions().mode() & 0o777, 0o775);
        // The step user's home, its temporary folder in it, is its own alone.
        let home = fs::metadata(dir.path().join("step-home")).unwrap();
        assert_eq!(home.permissions().mode() & 0o777, 0o700);
        assert!(dir.path().join("step-home/tmp").is_dir());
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
        // A test runner's cache, the checkout's, which the step user couldn't write, isn't.
        assert!(fs::symlink_metadata(modules.join(".vite")).is_err());
        // Removing the copies takes git's own folders of them, which git then forgets.
        sh(STEP_UNCOPY, &[".whooper-steps/x", ""]);
        sh(STEP_UNCOPY, &[".whooper-steps/y", "step-home"]);
        assert!(!dir.path().join(".whooper-steps/x").exists());
        assert!(!dir.path().join("step-home").exists());
        let worktrees = dir.path().join("head/.git/worktrees");
        assert_eq!(fs::read_dir(&worktrees).map(|d| d.count()).unwrap_or(0), 0);
    }

    #[test]
    fn two_steps_copying_at_once_each_make_a_home_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        // chown stands in for root's, which this test's user hasn't.
        let bin = dir.path().join(".bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("chown"), "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin.join("chown"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let run = |script: &str, args: &[&str]| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .args(args)
                .env("PATH", &path)
                .current_dir(dir.path())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn_locked()
                .unwrap()
        };
        let ok = |child: std::process::Child| {
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        ok(run("mkdir -p .whooper-steps", &[]));
        for i in 0..20 {
            let copy = |step: &str| {
                let user = step_user(step);
                run(
                    STEP_COPY,
                    &[
                        &format!(".whooper-steps/{step}-{i}"),
                        &format!("{user}:{user}"),
                        &format!("home-{user}-{i}"),
                        &format!(".whooper-steps/{step}-{i}.scratch"),
                    ],
                )
            };
            let (a, b) = (copy("connections"), copy("test-gaps"));
            ok(a);
            ok(b);
            for step in ["connections", "test-gaps"] {
                let home = dir.path().join(format!("home-{}-{i}", step_user(step)));
                assert!(home.join("tmp").is_dir());
            }
        }
    }

    #[test]
    fn each_step_runs_as_a_user_of_its_own_checked_apart_from_the_others() {
        let users: Vec<u32> = STEPS.iter().map(|s| step_user(s)).collect();
        assert_eq!(users, [10002, 10003, 10004, 10005]);
        assert_eq!(step_user("something-new"), 10006);
        // Every step `whooper step` runs has a user of its own here, so none falls back to the
        // shared uid after them, and GIVE_BACK hands each its copies back.
        let mut steps: Vec<&str> = crate::review::steps().into_keys().collect();
        let mut ours = STEPS.to_vec();
        steps.sort();
        ours.sort();
        assert_eq!(steps, ours);
        assert_ne!(step_user("test-gaps"), eevee::user::AGENT_ID);
        assert_eq!(other_step_users("mutation"), [10002, 10003, 10005, 10006]);
        assert_eq!(
            step_owners()[..4],
            ["connections", "10002:10002", "test-gaps", "10003:10003"]
        );
        // Each sandbox's home is its own, a name with nothing but the sandbox's plain characters.
        assert_eq!(
            step_home(10003, "ab/../c d-1"),
            "/tmp/whooper-step-10003-abcd-1"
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
