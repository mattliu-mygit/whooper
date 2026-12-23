//! What reviews leave on disk: the scratch folders of reviews that no longer run, and the reviews' Go
//! build cache.
//!
//! A review removes its tmp/, the other folders its agent made in the run folder (review_folders), and
//! its refs/whooper/<run-id>/ refs in the repo's clone when it ends (src/review.rs), and puts its
//! worktrees back as committed in its checkout folder, which later reviews reuse (src/checkouts.rs). A
//! review killed before then, as by the SIGKILL of a stop, leaves them all; the next review to take its
//! checkout folder cleans that. A review from before checkout folders kept its worktrees head/ and base/
//! in its run folder, each as big as the repo's files (about 840 MB for example-org/widgets), with the clone's
//! entries for them under .git/worktrees. sweep removes such folders for each run whose review no
//! longer runs, and runs git worktree prune on each clone in the cache. whooper run sweeps when it
//! starts, a restart in place included, and each round sweeps before its sync. A run's review runs
//! while one of the PR locks under <state>/locks names the run in run_id and its pid is a live whooper
//! review, so a sweep never touches the files of a review that runs, whoever started it.
//!
//! A killed review also leaves the scratch folders of each of its sessions, sessions/<n>/tmp and the
//! like, which sweep removes with its own while their transcripts stay; its PR's lock under
//! <state>/locks, with the lock's work/ folder, which only that PR's next review would take over, so
//! never a merged PR's; and the marker under <state>/fixing of a fix agent it started, once that ask's
//! process is gone (src/fixing.rs). sweep removes each PR lock whose process no longer runs whooper
//! review, under the exclusive flock on <state>/locks that a command holds while it makes or takes
//! over a lock, so it keeps a lock that has no pid yet, which a killed command left and the PR's next
//! review takes over, and the lock of a run whose teardown script is still pending (src/cleanups.rs),
//! which runs with the variables file in the lock's work/; and each marker whose ask no longer asks,
//! also while reviews run on a provider, where a round does not count the fix agents' markers.
//!
//! Reviews build Go with GOCACHE set to [review] go_cache (Whooper::go_cache), apart from the user's
//! own cache. go keys what it caches partly by the source files' folders; while each review built in a
//! run folder of its own, each added entries no later review used (about 5 GB an hour with two
//! example-org/widgets reviews at once on 2026-11-30), which checkout folders cut, and go deletes an entry only
//! once it went unused for 5 days. After each review a round sees end, and at the round's end,
//! trim_go_cache deletes the cache's least recently used files once it holds more than [review]
//! go_cache_gb, until it holds 3/4 of that, so the next reviews do not trim again at once. go marks an
//! entry used by setting its file's modification time, at most once an hour, and treats a missing file
//! as an entry it never cached, so deleting the oldest files keeps what recent reviews use, which
//! `go clean -cache` would delete with the rest.
//!
//! Checkout folders keep the node_modules folders reviews' setup scripts install (src/checkouts.rs); at
//! a round's end, trim_node_modules deletes the least recently used folders' installs once they hold
//! more than [review] node_modules_gb, until they hold 3/4 of that. Before that, trim_idle removes the
//! worktrees of checkout folders unused for 3 days beyond the first [review] local_parallel, the
//! installs and Rust builds of the others unused for a day, and killed go builds' work folders in
//! TMPDIR.
//!
//! whooper clean prints what a sweep would remove, with sizes, and the sizes of the caches and the run
//! folders; whooper clean --yes removes it, trims the Go build cache and the checkouts' node_modules
//! when they hold more than their caps,
//! drops the file contents a repo's clone fetched when it takes more than [cache] clone_gb
//! (src/backfill.rs), and deletes the asks' checkouts not used in the last hour (src/ask_trees.rs). It deletes no run folder: those are the review history.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use crate::{checkouts, lock, proc};
use eevee_sandbox::spawn::Spawn;

/// The folders of a run folder that stay once its review ended: whooper ask's saved asks, the PR's
/// description with its images (src/description.rs), the captures of what the change does
/// (src/capture.rs), the fix agent's generations with their patches, which submit --with-fixes pushes
/// (src/fixes.rs), and the links to the review's skills, which the asks about it read
/// (src/skill_source.rs), the folders of a review's several sessions, whose own scratch folders go
/// (src/sessions.rs), and the saved explanations of its code (src/code_explain.rs), which the page
/// can ask for once the review wrote its findings, while its cleanup still runs. Every other folder
/// there is the review's own (review_folders).
const KEPT_FOLDERS: [&str; 7] = [
    "asks",
    crate::description::DIR,
    crate::capture::DIR,
    crate::fixes::DIR,
    crate::skill_source::FOLDER,
    crate::sessions::DIR,
    crate::code_explain::FOLDER,
];

/// How long a Go build cache file goes unchanged, at least, before trim_go_cache deletes it while a
/// review runs: go sets the modification time of each file it uses when that time is an hour old or
/// more, so a file a build of the last hour read is newer than this, and no running build reads a
/// file deleted under it.
const IN_USE: Duration = Duration::from_secs(2 * 3600);

/// The folders in run that only its review uses, which go when the review ends: its tmp/, the worktrees
/// head/ and base/ of a review from before checkout folders, and whatever folders its agent made there
/// for scratch, such as the Terraform provider caches (tfcache/, tfdata/) that three reviews of
/// Terraform changes left, 5.2 GB, or a probe's clone; and the same folders of each of its sessions,
/// sessions/<n>/ (src/sessions.rs), such as sessions/1/tmp. Its files stay: they are the review's
/// record, and small, a session's transcript included.
pub fn review_folders(run: &Path) -> Vec<PathBuf> {
    let own = |folder: &Path| -> Vec<PathBuf> {
        fsx::entries(folder)
            .into_iter()
            .filter(|f| {
                fs::symlink_metadata(f).is_ok_and(|m| m.is_dir())
                    && !KEPT_FOLDERS.contains(&fsx::name_of(f).as_str())
            })
            .collect()
    };
    let mut folders = own(run);
    for session in fsx::entries(&run.join(crate::sessions::DIR)) {
        if fs::symlink_metadata(&session).is_ok_and(|m| m.is_dir()) {
            folders.extend(own(&session));
        }
    }
    folders
}

/// How many days old a run folder is, at least, to count as old in whooper clean's report.
const OLD_DAYS: u64 = 30;

/// The run IDs whose reviews run now, by the PR locks under <state>/locks, and whether that is all of
/// them: false while a review that runs has not yet written its run_id, as for the moments between
/// making its run folder and writing it.
pub(crate) struct Live {
    pub(crate) runs: HashSet<String>,
    pub(crate) complete: bool,
}

pub(crate) fn live_runs(state: &Path) -> Live {
    // Under the shared flock, so no lock read here is one a command is still making.
    let _reading = lock::reading(state);
    let locks: Vec<(i64, Option<String>)> = fsx::entries(&state.join("locks"))
        .into_iter()
        .filter(|l| l.is_dir())
        .filter_map(|l| {
            let run = fsx::read_text(&l.join("run_id")).map(|t| t.trim().to_string());
            Some((lock::pid_in(&l)?, run.filter(|r| !r.is_empty())))
        })
        .collect();
    let processes = lock::Processes::of(locks.iter().map(|(pid, _)| *pid));
    let mut live = Live {
        runs: HashSet::new(),
        complete: true,
    };
    for (pid, run) in locks {
        if processes.runs(pid, "whooper-review") {
            match run {
                Some(run) => {
                    live.runs.insert(run);
                }
                None => live.complete = false,
            }
        }
    }
    live
}

/// The bytes path takes on disk, with everything under it, as du counts them; links are not followed.
pub fn disk_usage(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    let mut total = meta.blocks() * 512;
    if meta.is_dir() {
        for entry in fsx::entries(path) {
            total += disk_usage(&entry);
        }
    }
    total
}

/// bytes as du -h prints them, in powers of 1024: 840 MB, 1.2 GB.
pub fn size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB {
        format!("{:.1} GB", b / (1024.0 * MB))
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

/// What a sweep removed, or for a dry run would remove.
#[derive(Default, Debug)]
pub struct Swept {
    /// Each folder of a run whose review no longer runs that only the review used (review_folders),
    /// with its size.
    pub folders: Vec<(PathBuf, u64)>,
    /// The refs/whooper/<run-id>/ refs of such runs in the clones.
    pub refs: usize,
    /// The clones' worktree entries whose folders are gone, which git worktree prune removes; for a dry
    /// run, not counting the entries of the folders it lists.
    pub entries: usize,
    /// Whether the sweep left the run folders alone, as a review that runs had not yet written its
    /// run_id.
    pub runs_skipped: bool,
    /// The PR lock folders under <state>/locks whose process no longer runs whooper review
    /// (stale_locks), each with its work/, and its size.
    pub locks: Vec<(PathBuf, u64)>,
    /// The fix agents' markers under <state>/fixing whose ask no longer asks (fixing::stale).
    pub markers: usize,
    /// The folders and locks it found but failed to remove, which the next sweep tries again.
    pub unremoved: Vec<PathBuf>,
}

impl Swept {
    /// What a sweep removed, as a line for whooper run's and whooper round's output, or None when it
    /// removed nothing.
    pub fn removed_line(&self) -> Option<String> {
        if self.folders.is_empty()
            && self.refs == 0
            && self.entries == 0
            && self.locks.is_empty()
            && self.markers == 0
        {
            return None;
        }
        let bytes: u64 = self.folders.iter().map(|(_, b)| b).sum();
        let mut line = format!(
            "removed what reviews that no longer run left: {}, {}; {} and {} in the repos' clones",
            fsx::plural(
                self.folders.len(),
                "checkout or scratch folder",
                "checkout and scratch folders"
            ),
            size(bytes),
            fsx::plural(self.refs, "ref", "refs"),
            fsx::plural(self.entries, "worktree entry", "worktree entries"),
        );
        if !self.locks.is_empty() {
            let bytes: u64 = self.locks.iter().map(|(_, b)| b).sum();
            line += &format!(
                "; {}, {}",
                fsx::plural(self.locks.len(), "stale PR lock", "stale PR locks"),
                size(bytes)
            );
        }
        if self.markers > 0 {
            line += &format!(
                "; {}",
                fsx::plural(self.markers, "fix-agent marker", "fix-agent markers")
            );
        }
        Some(line)
    }
}

/// The clones reviews check out from: each folder under <cache>/repos with a .git folder.
pub fn clones() -> Vec<PathBuf> {
    fsx::entries(&config::repos_dir())
        .into_iter()
        .filter(|c| c.join(".git").is_dir())
        .collect()
}

fn git(clone: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(clone).stdin(Stdio::null());
    command
}

/// How long a sweep waits for the exclusive flock on <state>/locks, which a command holds for
/// milliseconds while it makes or takes over a lock; one stopped meanwhile holds it until it goes on,
/// and the next sweep tries again.
const LOCKS_WAIT: Duration = Duration::from_secs(10);

/// Whether a PR lock whose pid file names pid is stale, given what ps listed: its process doesn't run
/// whooper review, and ps listed it as another program or it is gone. A live process ps didn't list
/// means ps failed, as it can on a loaded Mac, and its lock stays until a look that can tell.
fn stale_lock(seen: &lock::Processes, pid: i64) -> bool {
    !seen.runs(pid, "whooper-review") && (seen.listed(pid) || !crate::fixing::alive(pid))
}

/// Removes, or with remove false only lists, the PR locks under <state>/locks whose review no longer
/// runs (stale_lock), each with its size, the work/ folder in it included. Only PR locks are folders
/// with a pid file there (src/review.rs): run.lock and round.lock sit in <state>, and the slots
/// (lock::wait_slot) are files. It removes them under the exclusive flock lock::take holds while it
/// makes or takes over a lock, and keeps a lock with no pid yet, so it never removes one a command
/// is still making; a dry run reads under the shared flock, as live_runs does. It also keeps the lock
/// of a run whose teardown script is still pending (cleanups::pending_runs), which runs, after the
/// killed review, with the variables file in the lock's work/ (WHOOPER_SETUP_ENV).
fn stale_locks(state: &Path, remove: bool, unremoved: &mut Vec<PathBuf>) -> Vec<(PathBuf, u64)> {
    let locks = state.join("locks");
    if !locks.is_dir() {
        return vec![];
    }
    let _flock = match remove {
        true => match lock::wait_exclusive_for(&locks, LOCKS_WAIT) {
            Some(held) => Some(held),
            None => return vec![],
        },
        false => lock::reading(state),
    };
    let held: Vec<(PathBuf, i64)> = fsx::entries(&locks)
        .into_iter()
        .filter(|l| fs::symlink_metadata(l).is_ok_and(|m| m.is_dir()))
        .filter_map(|l| {
            let pid = lock::pid_in(&l)?;
            Some((l, pid))
        })
        .collect();
    let seen = lock::Processes::of(held.iter().map(|(_, pid)| *pid));
    let pending = crate::cleanups::pending_runs(state);
    let mut stale = vec![];
    for (folder, pid) in held {
        let run = fsx::read_text(&folder.join("run_id")).map(|t| t.trim().to_string());
        if !stale_lock(&seen, pid) || run.is_some_and(|r| pending.contains(&r)) {
            continue;
        }
        let bytes = disk_usage(&folder);
        // A lock it cannot remove stays, and the next sweep tries again.
        if remove && fsx::remove_all(&folder).is_err() {
            unremoved.push(folder);
            continue;
        }
        stale.push((folder, bytes));
    }
    stale
}

/// The part of sweep in Whooper's state, which takes no clone's flock and runs no git, so whooper
/// processes lists it while reviews hold their clones: the folders of runs that only their review used
/// (review_folders), their PRs' stale locks (stale_locks), and the fix agents' markers whose asks
/// ended (fixing::stale), removing them only with remove. Its refs and entries stay 0.
pub fn left_in_state(state: &Path, remove: bool) -> Swept {
    let mut swept = Swept::default();
    // The run folders listed before the locks are read: a review takes its lock before it makes its run
    // folder, so each folder listed here whose review runs has a lock already.
    let runs: Vec<PathBuf> = fsx::entries(&state.join("runs"))
        .into_iter()
        .filter(|r| r.is_dir())
        .collect();
    let live = live_runs(state);
    if live.complete {
        for run in runs {
            if live.runs.contains(&fsx::name_of(&run)) {
                continue;
            }
            for folder in review_folders(&run) {
                let bytes = disk_usage(&folder);
                // A folder it cannot remove stays, and the next sweep tries again.
                if remove && fsx::remove_all(&folder).is_err() {
                    swept.unremoved.push(folder);
                    continue;
                }
                swept.folders.push((folder, bytes));
            }
        }
    } else {
        swept.runs_skipped = true;
    }
    swept.locks = stale_locks(state, remove, &mut swept.unremoved);
    swept.markers = crate::fixing::stale(state, remove);
    swept
}

/// Removes, or with remove false only lists, what reviews that no longer run left: the folders of their
/// runs that only the review used (review_folders), their PRs' locks (stale_locks), the markers of the
/// fix agents they started whose asks ended (fixing::stale), and in each clone in the cache their refs
/// under refs/whooper/ and the worktree entries whose folders are gone (git worktree prune). A stop
/// ends a wait for a clone's flock and fails the sweep.
pub fn sweep(state: &Path, remove: bool) -> Result<Swept> {
    let mut swept = left_in_state(state, remove);
    for clone in clones() {
        // Under the clone's flock, which a review holds from its fetch through its checkouts and while
        // it removes them, so each ref and worktree entry seen here belongs to a review that wrote its
        // run_id before making it.
        let _flock = lock::clone_write(&clone.join(".git"))?;
        let live = live_runs(state);
        let refs = git(&clone)
            .args(["for-each-ref", "--format=%(refname)", "refs/whooper/"])
            .stderr(Stdio::null())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn_locked()
            .and_then(std::process::Child::wait_with_output)?;
        let stale: Vec<String> = String::from_utf8_lossy(&refs.stdout)
            .lines()
            .filter(|r| {
                r.split('/')
                    .nth(2)
                    .is_some_and(|run| !live.runs.contains(run))
            })
            .map(str::to_string)
            .collect();
        if remove && !stale.is_empty() {
            let mut child = git(&clone)
                .args(["update-ref", "--stdin"])
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn_locked()?;
            if let Some(mut input) = child.stdin.take() {
                use std::io::Write;
                for r in &stale {
                    writeln!(input, "delete {r}")?;
                }
            }
            child.wait()?;
        }
        swept.refs += stale.len();
        // git worktree prune removes the entry of each worktree whose folder is gone; one whose folder
        // exists, as a running review's, stays.
        let mut prune = git(&clone);
        prune.args(["worktree", "prune", "--verbose"]);
        if !remove {
            prune.arg("--dry-run");
        }
        let pruned = prune
            .stdout(Stdio::null())
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn_locked()
            .and_then(std::process::Child::wait_with_output)?;
        swept.entries += String::from_utf8_lossy(&pruned.stderr)
            .lines()
            .filter(|l| l.starts_with("Removing "))
            .count();
    }
    Ok(swept)
}

/// What trim_go_cache found: the cache's size before and after, and why it stopped above 3/4 of the
/// cap when it held more than the cap.
pub struct Trim {
    pub before: u64,
    pub after: u64,
    pub held_back: Option<&'static str>,
}

/// Deletes the least recently used files under the Go build cache's subfolders, oldest modification
/// time first, until it holds at most 3/4 of cap bytes, when it holds more than cap; or with remove
/// false only says how much it would delete. The files at its top, such as go's trim.txt, stay. While
/// a review runs it deletes only files unchanged for IN_USE, since a go build could fail on a file
/// deleted as it reads it; when those are not enough, held_back says so and the next trim goes on. A
/// stop ends the trim where it is.
pub fn trim_go_cache(state: &Path, cache: &Path, cap: u64, remove: bool) -> Trim {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = vec![];
    for folder in fsx::entries(cache).into_iter().filter(|f| f.is_dir()) {
        collect_files(&folder, &mut files);
    }
    let before: u64 = files.iter().map(|(_, b, _)| b).sum();
    let mut trim = Trim {
        before,
        after: before,
        held_back: None,
    };
    if before <= cap {
        return trim;
    }
    let live = live_runs(state);
    let newest = if live.runs.is_empty() && live.complete {
        SystemTime::now()
    } else {
        SystemTime::now() - IN_USE
    };
    files.sort();
    let target = cap / 4 * 3;
    for (modified, bytes, path) in files {
        if trim.after <= target || proc::stopping() {
            break;
        }
        if modified > newest {
            trim.held_back = Some("a review runs and uses the rest");
            break;
        }
        if !remove || fs::remove_file(&path).is_ok() {
            trim.after -= bytes;
        }
    }
    trim
}

fn collect_files(folder: &Path, files: &mut Vec<(SystemTime, u64, PathBuf)>) {
    for entry in fsx::entries(folder) {
        let Ok(meta) = fs::symlink_metadata(&entry) else {
            continue;
        };
        if meta.is_dir() {
            collect_files(&entry, files);
        } else {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((modified, meta.blocks() * 512, entry));
        }
    }
}

/// [review] go_cache_gb in bytes.
pub fn go_cache_cap(whooper: &Whooper) -> u64 {
    (whooper.limits.go_cache_gb * 1024.0 * 1024.0 * 1024.0) as u64
}

/// Deletes the node_modules folders the checkout folders keep (checkouts::NODE_MODULES), the least
/// recently used folder's first by its checkouts::LAST_USED, until they hold at most 3/4 of cap bytes,
/// when they hold more than cap; or with remove false only says how much it would delete. A folder a
/// review holds keeps its packages, and the trim holds each folder's flock while it deletes, so no
/// review takes the folder meanwhile; when the folders reviews hold are what is left above 3/4 of cap,
/// held_back says so. It measures every install each time, seconds for a dozen folders of large
/// installs, so it runs at a round's end and in whooper clean, not after each review; keep each
/// install's size beside it should that grow slow. A stop ends the trim where it is.
pub fn trim_node_modules(cap: u64, remove: bool) -> Trim {
    /// A checkout folder with installed packages: when a review last took it, and their size.
    struct Installed {
        used: SystemTime,
        folder: PathBuf,
        installs: Vec<PathBuf>,
        bytes: u64,
    }
    let mut folders: Vec<Installed> = vec![];
    for repo in fsx::entries(&checkouts::checkouts_dir()) {
        for folder in fsx::entries(&repo).into_iter().filter(|f| f.is_dir()) {
            // An Ask conversation's folder, which its ask.json holds until the conversation goes
            // idle (src/ask_workspace.rs): its next ask needs the packages, and it has no last-used.
            if folder.join(crate::ask_workspace::RECORD).exists() {
                continue;
            }
            let mut installs = vec![];
            for tree in ["head", "base"] {
                find_node_modules(&folder.join(tree), &mut installs);
            }
            if installs.is_empty() {
                continue;
            }
            let bytes = installs.iter().map(|i| disk_usage(i)).sum();
            let used = fs::metadata(folder.join(checkouts::LAST_USED))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            folders.push(Installed {
                used,
                folder,
                installs,
                bytes,
            });
        }
    }
    let before = folders.iter().map(|f| f.bytes).sum();
    let mut trim = Trim {
        before,
        after: before,
        held_back: None,
    };
    if before <= cap {
        return trim;
    }
    folders.sort_by_key(|f| f.used);
    let target = cap / 4 * 3;
    for Installed {
        folder,
        installs,
        bytes,
        ..
    } in folders
    {
        if trim.after <= target || proc::stopping() {
            break;
        }
        let Ok(Some(_held)) = lock::try_exclusive(&folder) else {
            trim.held_back = Some("reviews running now hold the rest");
            continue;
        };
        if remove {
            for install in &installs {
                let _ = fs::remove_dir_all(install);
            }
        }
        trim.after -= bytes;
    }
    if trim.after <= target {
        trim.held_back = None;
    }
    trim
}

/// How long a checkout folder goes unused before trim_idle deletes its installs and Rust builds: a
/// review that takes it deletes installs a day old anyway (checkouts::PACKAGES_KEPT), and a swarm or
/// ask folder, whose conversation let it go, keeps its builds until the next conversation takes it.
const BUILDS_KEPT: Duration = Duration::from_secs(24 * 3600);

/// How long a checkout folder goes unused before trim_idle removes its worktrees, but for the
/// folders 0 to [review] local_parallel - 1, which the next reviews take first. A repo has as many
/// folders as it ever had reviews at once, and each kept its two checkouts: example-org/widgets had
/// 16 folders, 32 GB, of which 11 went unused for 4 days or more (2026-12-22).
const TREES_KEPT: Duration = Duration::from_secs(3 * 24 * 3600);

/// How long a go-build folder in TMPDIR goes unchanged before trim_idle deletes it. go deletes its
/// work folder when it ends, so one that stays is a killed build's; go changes it as a build goes on.
const GO_WORK_KEPT: Duration = Duration::from_secs(24 * 3600);

/// What trim_idle deleted, in bytes.
#[derive(Default)]
pub struct Freed {
    pub trees: u64,
    pub builds: u64,
    pub go_work: u64,
}

/// How long ago a review or a conversation last used folder, a checkout folder: when a review last
/// took it (checkouts::LAST_USED), or a conversation's ask.json came or went, which changes the
/// folder's own entries.
fn unused_for(folder: &Path) -> Duration {
    [folder.to_path_buf(), folder.join(checkouts::LAST_USED)]
        .iter()
        .filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
        .max()
        .and_then(|t| t.elapsed().ok())
        .unwrap_or_default()
}

/// Deletes what idle checkout folders and killed go builds hold, at a round's end: the worktrees of
/// each folder unused for TREES_KEPT but the first local_parallel numbered ones (checkouts::remove_tree),
/// the next review or conversation checking its commits out anew; the node_modules folders and Rust
/// target folders in the worktrees of each other folder unused for BUILDS_KEPT; and the go-build
/// folders of this user in temp unchanged for GO_WORK_KEPT. It holds each checkout folder's flock
/// while it deletes and skips one a review or ask holds, and an Ask conversation's (ask.json), which
/// ask_workspace::free_idle lets go first. The folders themselves stay, as a review's take could
/// otherwise find one it just made gone. It walks the worktrees of each idle folder each round, well
/// under a second for a dozen; keep a mark of what it trimmed should that grow slow. A stop ends it
/// where it is.
pub fn trim_idle(local_parallel: usize, temp: &Path) -> Freed {
    let mut freed = Freed::default();
    for repo in fsx::entries(&checkouts::checkouts_dir()) {
        for folder in fsx::entries(&repo).into_iter().filter(|f| f.is_dir()) {
            if proc::stopping() {
                return freed;
            }
            let idle = || {
                !folder.join(crate::ask_workspace::RECORD).exists()
                    && unused_for(&folder) >= BUILDS_KEPT
            };
            // Looked at again once held, as a review may have taken the folder and ended meanwhile.
            if !idle() {
                continue;
            }
            let Ok(Some(_held)) = lock::try_exclusive(&folder) else {
                continue;
            };
            if !idle() {
                continue;
            }
            let reused = fsx::name_of(&folder)
                .parse::<usize>()
                .is_ok_and(|n| n < local_parallel);
            let old = unused_for(&folder) >= TREES_KEPT && !reused;
            for tree in ["head", "base"].map(|t| folder.join(t)) {
                if old {
                    let bytes = disk_usage(&tree);
                    if bytes > 0 && checkouts::remove_tree(&tree) {
                        freed.trees += bytes;
                    }
                    continue;
                }
                let mut builds = vec![];
                find_node_modules(&tree, &mut builds);
                // Cargo marks its target folder so, which a repo's own folder named target lacks.
                if tree.join("target/CACHEDIR.TAG").is_file() {
                    builds.push(tree.join("target"));
                }
                for build in builds {
                    freed.builds += disk_usage(&build);
                    let _ = fs::remove_dir_all(&build);
                }
            }
        }
    }
    let me = unsafe { libc::geteuid() };
    for folder in fsx::entries(temp) {
        let go_work = fsx::name_of(&folder)
            .strip_prefix("go-build")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let mine = fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir() && m.uid() == me);
        if !go_work || !mine || proc::stopping() {
            continue;
        }
        // The folder, and its b001 and so on, each of which a build changes as it goes on.
        let changed = std::iter::once(folder.clone())
            .chain(fsx::entries(&folder))
            .filter_map(|p| fs::symlink_metadata(p).and_then(|m| m.modified()).ok())
            .max()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        if changed >= GO_WORK_KEPT {
            freed.go_work += disk_usage(&folder);
            let _ = fs::remove_dir_all(&folder);
        }
    }
    freed
}

/// Adds each node_modules folder under folder to found, without looking inside one, or inside .git.
pub(crate) fn find_node_modules(folder: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        // The type read_dir already has, so the walk makes no call a file.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        match entry.file_name().to_str() {
            Some(checkouts::NODE_MODULES) => found.push(entry.path()),
            Some(".git") => {}
            _ => find_node_modules(&entry.path(), found),
        }
    }
}

/// What whooper clean says it trimmed, or with yes false would trim, of what holds more than cap.
fn trimmed(trim: &Trim, cap: u64, yes: bool) -> String {
    if trim.before <= cap {
        return String::new();
    }
    format!(
        "; {} {} to {}{}",
        if yes { "trimmed" } else { "would trim" },
        size(trim.before),
        size(trim.after),
        trim.held_back
            .map(|why| format!(", as {why}"))
            .unwrap_or_default()
    )
}

/// [review] node_modules_gb in bytes.
pub fn node_modules_cap(whooper: &Whooper) -> u64 {
    (whooper.limits.node_modules_gb * 1024.0 * 1024.0 * 1024.0) as u64
}

/// path with the home folder shown as ~, for whooper clean's report.
pub(crate) fn shown(path: &Path) -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The environments that reviews, swarms, and asks which no longer run left on the providers eevee's
/// config names for Whooper's reviews and swarms, and those a run.json's place names
/// (src/review/env_place.rs, src/swarm_place.rs, src/ask_place.rs), and the setup snapshots older
/// than days, which reviews keep for their asks, each provider once. Fails once each provider was looked at, when one failed.
fn provider_leftovers(state: &Path, days: i64, yes: bool) -> Result<()> {
    let mut specs: Vec<eevee_sandbox::config::ProviderSpec> = Vec::new();
    for job in ["review", "swarm"] {
        if let Some(spec) = config::provider_for(job)?
            && !specs.iter().any(|s| s.name == spec.name)
        {
            specs.push(spec);
        }
    }
    // A provider reviews no longer run on still holds the snapshots its reviews kept.
    for run in fsx::entries(&state.join("runs")) {
        let named = fsx::read_json(&run.join("run.json"))
            .and_then(|r| r["place"]["provider"].as_str().map(str::to_string));
        if let Some(name) = named.filter(|n| !specs.iter().any(|s| s.name == *n))
            && let Some(spec) = config::provider_named(&name)?
        {
            specs.push(spec);
        }
    }
    let mut failed = Ok(());
    for spec in &specs {
        if let Err(e) = leftovers_on(spec, state, days, yes) {
            failed = Err(e);
        }
    }
    failed
}

/// What leftovers_on provider spec found: the environments run.json's place records, and those the
/// provider lists with Whooper's owner and product labels, of runs no review runs and whose snapshot
/// no swarm agent or ask uses, and the snapshots of such runs made more than days ago, or at a time
/// run.json doesn't record, as a review that was killed before Whooper kept snapshots left. With yes,
/// deletes them and drops from the records each whose delete succeeded. Says what it found, or why it
/// found nothing, and how many snapshots it keeps.
fn leftovers_on(
    spec: &eevee_sandbox::config::ProviderSpec,
    state: &Path,
    days: i64,
    yes: bool,
) -> Result<()> {
    let mut live = live_runs(state);
    if !live.complete {
        println!(
            "Left provider {}'s environments alone: a review was starting; run whooper clean again in a moment.",
            spec.name
        );
        return Ok(());
    }
    let provider = crate::review::env_place::spawn(spec)?;
    // Each environment and snapshot, with the run folder that records it, if any.
    let mut environments: Vec<(String, Option<PathBuf>)> = Vec::new();
    let mut snapshots: Vec<(String, PathBuf)> = Vec::new();
    let mut kept = 0;
    // Saturating, so a huge setting keeps every snapshot rather than wrap to a cutoff in the future.
    let old = jiff::Timestamp::now()
        .as_second()
        .saturating_sub(days.saturating_mul(24 * 3600));
    for run in fsx::entries(&state.join("runs")) {
        if live.runs.contains(&fsx::name_of(&run)) {
            continue;
        }
        let Some(ran) = fsx::read_object(&run.join("run.json")) else {
            continue;
        };
        // A swarm whose agents still use the run's snapshot still runs.
        if ran.get("place").is_some_and(crate::swarm_place::in_use) {
            live.runs.insert(fsx::name_of(&run));
            continue;
        }
        let Some(place) = ran
            .get("place")
            .filter(|p| p["provider"] == spec.name.as_str())
        else {
            continue;
        };
        for id in place["environments"].as_array().into_iter().flatten() {
            if let Some(id) = id.as_str() {
                environments.push((id.to_string(), Some(run.clone())));
            }
        }
        if let Some(id) = place["snapshot"].as_str() {
            match place[crate::review::env_place::SNAPSHOT_AT].as_i64() {
                Some(at) if at > old => kept += 1,
                _ => snapshots.push((id.to_string(), run.clone())),
            }
        }
    }
    let labels = std::collections::BTreeMap::from([
        ("owner".to_string(), crate::review::env_place::owner(state)),
        ("product".to_string(), "whooper".to_string()),
    ]);
    let listed = provider.list(&labels).map_err(|e| {
        fsx::Exit::new(
            1,
            format!(
                "whooper-clean: provider {} couldn't list Whooper's environments: {e}",
                spec.name
            ),
        )
    })?;
    // A sandbox kept for follow-ups is its keeper's until it is due (src/kept.rs).
    let kept_ids = crate::kept::kept_ids(state);
    environments.retain(|(id, _)| !kept_ids.contains(id));
    for env in listed {
        // A dependency store's build is eevee's, whose environments carry its own labels.
        if kept_ids.contains(&env.id.0) {
            continue;
        }
        if !env.labels.get("run").is_some_and(|r| live.runs.contains(r))
            && !environments.iter().any(|(id, _)| *id == env.id.0)
        {
            let run = env.labels.get("run").map(|r| state.join("runs").join(r));
            environments.push((env.id.0, run));
        }
    }
    if kept > 0 {
        println!(
            "Kept {} on provider {} for asks about the reviews that made them, younger than [ask] provider_snapshot_days = {days} days.",
            fsx::plural(kept, "setup snapshot", "setup snapshots"),
            spec.name
        );
    }
    if environments.is_empty() && snapshots.is_empty() {
        println!(
            "No environments on provider {} of reviews and swarms that no longer run.",
            spec.name
        );
        return Ok(());
    }
    if !yes {
        println!(
            "Would delete {} and {} on provider {} of reviews and swarms that no longer run, the snapshots older than {days} days: whooper clean --yes deletes them.",
            fsx::plural(environments.len(), "environment", "environments"),
            fsx::plural(snapshots.len(), "snapshot", "snapshots"),
            spec.name,
        );
        return Ok(());
    }
    use crate::review::env_place::{drop_snapshot, remove_environment};
    use eevee_sandbox::types::{EnvironmentId, SnapshotId};
    let (mut deleted, mut gone, mut failed) = (0, 0, 0);
    for (id, run) in environments {
        // An environment its provider already ended is gone, as wanted.
        match provider.delete(&EnvironmentId(id.clone())) {
            Err(e) if e.kind != eevee_sandbox::error::ErrorKind::NotFound => {
                eprintln!("whooper-clean: couldn't delete environment {id}: {e}");
                failed += 1;
            }
            _ => {
                deleted += 1;
                if let Some(run) = run.filter(|r| r.join("run.json").is_file()) {
                    let _ = remove_environment(&run, &spec.name, &id);
                }
            }
        }
    }
    for (id, run) in snapshots {
        match provider.delete_snapshot(&SnapshotId(id.clone())) {
            Err(e) if e.kind != eevee_sandbox::error::ErrorKind::NotFound => {
                eprintln!("whooper-clean: couldn't delete snapshot {id}: {e}");
                failed += 1;
            }
            _ => {
                gone += 1;
                let _ = drop_snapshot(&run, &spec.name);
            }
        }
    }
    println!(
        "Deleted {} and {} on provider {} of reviews and swarms that no longer run{}.",
        fsx::plural(deleted, "environment", "environments"),
        fsx::plural(gone, "snapshot", "snapshots"),
        spec.name,
        match failed {
            0 => String::new(),
            n => format!(
                "; {n} deletes failed, which run.json keeps for the next whooper clean --yes"
            ),
        }
    );
    if failed > 0 {
        crate::fail!(
            "whooper-clean: provider {} couldn't delete {failed} of the reviews' environments and snapshots",
            spec.name
        )
    }
    Ok(())
}

/// whooper clean --run <id> [--after <pid>], which a stop of the review run_id starts in a session of
/// its own (env_place::spawn_reaper), as does Remove: deletes the environments of the run's its
/// provider lists and the snapshot its run.json records, and the records of those it deleted, all
/// within REAP_LIMIT; then, once the review, after, ended, or 10 seconds passed, does so again, for
/// what the review made as it stopped. It ignores the signals that stop a review, so the stop that
/// started it doesn't end it. With --ask <n>, which a stop of a swarm agent's or another ask's on a
/// provider starts, it deletes only the environments of that ask's, and in its last pass takes the
/// ask, after, out of the users of the run's snapshot, which stays (src/swarm_place.rs). The provider
/// is the one run.json's place names, else the one eevee's config names for reviews, or swarms for
/// --ask. With --snapshot, as Remove starts it, it deletes only the snapshot, in one pass.
pub fn reap(run_id: &str, after: Option<i32>, ask: Option<u64>, snapshot_only: bool) -> Result<()> {
    use crate::review::env_place::{self, REAP_LIMIT};
    use eevee_sandbox::types::SnapshotId;
    use std::sync::Arc;
    proc::ignore_signals();
    let deadline = std::time::Instant::now() + REAP_LIMIT;
    let state = config::state_dir();
    let run = state.join("runs").join(run_id);
    let named = fsx::read_json(&run.join("run.json"))
        .and_then(|r| r["place"]["provider"].as_str().map(str::to_string));
    let spec = match named {
        Some(name) => config::provider_named(&name)?,
        None => config::provider_for(if ask.is_some() { "swarm" } else { "review" })?,
    };
    let Some(spec) = spec else {
        return Ok(());
    };
    let provider = Arc::new(env_place::spawn(&spec)?);
    let owner = env_place::owner(&state);
    let mut labels = env_place::run_labels(&owner, run_id);
    if let Some(n) = ask {
        labels.insert("ask".into(), n.to_string());
    }
    let pass = || {
        let mut deleting = Vec::new();
        // Remove's clean leaves the environments of asks that run from the snapshot.
        let listed = match snapshot_only {
            true => Ok(Vec::new()),
            false => provider.list(&labels),
        };
        match listed {
            Ok(listed) => {
                for env in listed {
                    let (provider, run, name) = (provider.clone(), run.clone(), spec.name.clone());
                    deleting.push(std::thread::spawn(move || match provider.delete(&env.id) {
                        Err(e) if e.kind != eevee_sandbox::error::ErrorKind::NotFound => {
                            eprintln!(
                                "whooper-clean: couldn't delete environment {}: {e}",
                                env.id.0
                            )
                        }
                        _ => {
                            let _ = env_place::remove_environment(&run, &name, &env.id.0);
                            eprintln!("whooper-clean: deleted environment {}", env.id.0);
                        }
                    }));
                }
            }
            Err(e) => eprintln!(
                "whooper-clean: provider {} couldn't list run {run_id}'s environments: {e}",
                spec.name
            ),
        }
        // An ask's stop leaves the snapshot to the run's other asks.
        let snapshot = fsx::read_object(&run.join("run.json"))
            .and_then(|r| r.get("place")?["snapshot"].as_str().map(str::to_string))
            .filter(|_| ask.is_none());
        if let Some(id) = snapshot {
            let (provider, run, name) = (provider.clone(), run.clone(), spec.name.clone());
            deleting.push(std::thread::spawn(move || {
                match provider.delete_snapshot(&SnapshotId(id.clone())) {
                    Err(e) if e.kind != eevee_sandbox::error::ErrorKind::NotFound => {
                        eprintln!("whooper-clean: couldn't delete snapshot {id}: {e}")
                    }
                    _ => {
                        let _ = env_place::drop_snapshot(&run, &name);
                        eprintln!("whooper-clean: deleted snapshot {id}");
                    }
                }
            }));
        }
        // Each delete ends by the deadline, or this command does, its provider with it.
        while !deleting.iter().all(|d| d.is_finished()) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    pass();
    if snapshot_only {
        return Ok(());
    }
    let waited = std::time::Instant::now() + Duration::from_secs(10);
    if let Some(pid) = after {
        // SAFETY: kill with signal 0 only asks whether the process exists.
        while unsafe { libc::kill(pid, 0) } == 0 && std::time::Instant::now() < waited.min(deadline)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if std::time::Instant::now() < deadline {
        pass();
    }
    if let (Some(_), Some(pid)) = (ask, after) {
        crate::swarm_place::release(&run, pid as i64);
    }
    Ok(())
}

pub fn clean(yes: bool) -> Result<()> {
    let whooper = Whooper::load()?;
    let state = &whooper.state;
    let swept = sweep(state, yes)?;
    // A provider's failure is reported once the rest of the summary is printed.
    let provider_failed =
        provider_leftovers(state, whooper.limits.provider_snapshot_days, yes).err();
    if let Some(e) = &provider_failed {
        eprintln!("{}", e.message);
    }
    let total: u64 = swept.folders.iter().map(|(_, b)| b).sum();
    let runs = state.join("runs");
    if swept.folders.is_empty() {
        println!("No checkouts or scratch folders of reviews that no longer run.");
    } else {
        println!(
            "{} {} of reviews that no longer run, {}:",
            if yes { "Removed" } else { "Would remove" },
            fsx::plural(swept.folders.len(), "folder", "folders"),
            size(total)
        );
        for (folder, bytes) in &swept.folders {
            let name = folder.strip_prefix(&runs).unwrap_or(folder);
            println!("  {:>8}  {}", size(*bytes), name.display());
        }
    }
    if swept.runs_skipped {
        println!(
            "Left the run folders alone: a review was starting; run whooper clean again in a moment."
        );
    }
    if swept.locks.is_empty() {
        println!("No PR locks of reviews that no longer run.");
    } else {
        println!(
            "{} {} of reviews that no longer run, {}:",
            if yes { "Removed" } else { "Would remove" },
            fsx::plural(swept.locks.len(), "PR lock", "PR locks"),
            size(swept.locks.iter().map(|(_, b)| b).sum())
        );
        for (lock, bytes) in &swept.locks {
            let name = lock.strip_prefix(state).unwrap_or(lock);
            println!("  {:>8}  {}", size(*bytes), name.display());
        }
    }
    if swept.markers > 0 {
        println!(
            "{} {} under {} whose ask no longer runs.",
            if yes { "Removed" } else { "Would remove" },
            fsx::plural(swept.markers, "fix-agent marker", "fix-agent markers"),
            shown(&state.join("fixing"))
        );
    }
    println!(
        "{} {} under refs/whooper/ and {} whose folders are gone in the repos' clones{}.",
        if yes { "Deleted" } else { "Would delete" },
        fsx::plural(swept.refs, "ref", "refs"),
        fsx::plural(swept.entries, "worktree entry", "worktree entries"),
        if yes { "" } else { " (git worktree prune)" }
    );

    let cache = config::xdg_dir("XDG_CACHE_HOME", ".cache");
    println!("\nCaches in {}:", shown(&cache));
    let derived = crate::cache::folder();
    println!(
        "  {:>8}  {}, saved values; whooper cache clear deletes them",
        size(disk_usage(&derived)),
        shown(&derived)
    );
    let clone_cap = crate::backfill::clone_cap(&whooper);
    let history = match whooper.limits.history_days {
        0 => "no history, as [cache] history_days is 0".to_string(),
        days => format!("the last [cache] history_days = {days} days of its default branch"),
    };
    for clone in clones() {
        let before = disk_usage(&clone);
        let overshot = crate::backfill::overshot(&clone, before, whooper.limits.history_days);
        let what = match (before > clone_cap, yes) {
            (false, _) => String::new(),
            (true, false) if overshot => {
                "; its own backfill took it over, so raise [cache] clone_gb or lower [cache] history_days".into()
            }
            (true, false) => "; whooper clean --yes drops the file contents it fetched".into(),
            (true, true) if crate::backfill::drop_contents(&clone)? => format!(
                "; dropped the file contents it fetched, down to {}",
                size(disk_usage(&clone))
            ),
            (true, true) => format!(
                "; another command held it for {} minutes, so it drops nothing now",
                crate::backfill::GIT_LIMIT.as_secs() / 60
            ),
        };
        println!(
            "  {:>8}  {}, the repo's clone, whose file contents whooper run fills in for {history}, and drops once it takes more than [cache] clone_gb = {}{what}",
            size(before),
            shown(&clone),
            fsx::number(whooper.limits.clone_gb)
        );
    }
    for repo in fsx::entries(&crate::checkouts::checkouts_dir()) {
        let folders = fsx::entries(&repo)
            .into_iter()
            .filter(|f| f.is_dir())
            .count();
        println!(
            "  {:>8}  {}, {} of the repo's head and merge base, which later reviews and asks reuse",
            size(disk_usage(&repo)),
            shown(&repo),
            fsx::plural(folders, "checkout folder", "checkout folders")
        );
    }
    let cap = node_modules_cap(&whooper);
    let trim = trim_node_modules(cap, yes);
    if trim.before > 0 {
        println!(
            "  {:>8}  the checkout folders' node_modules, which a round trims to 3/4 of [review] node_modules_gb = {} once above it{}",
            size(trim.before),
            fsx::number(whooper.limits.node_modules_gb),
            trimmed(&trim, cap, yes)
        );
    }
    let trees = crate::ask_trees::dir();
    let what = if yes {
        let trimmed = crate::ask_trees::trim(0);
        format!(
            "; deleted those not used in the last hour, {} of {}",
            size(trimmed.before - trimmed.after),
            size(trimmed.before)
        )
    } else {
        "; whooper clean --yes deletes those not used in the last hour".into()
    };
    println!(
        "  {:>8}  {}, read-only checkouts of the commits asks read, which a new one trims to {}{what}",
        size(disk_usage(&trees)),
        shown(&trees),
        size(crate::ask_trees::CAP)
    );
    let go_cache = whooper.go_cache();
    let cap = go_cache_cap(&whooper);
    let trim = trim_go_cache(state, &go_cache, cap, yes);
    println!(
        "  {:>8}  {}, the reviews' Go build cache, which a round trims to 3/4 of [review] go_cache_gb = {} once above it{}",
        size(trim.before),
        shown(&go_cache),
        fsx::number(whooper.limits.go_cache_gb),
        trimmed(&trim, cap, yes)
    );

    let now = SystemTime::now();
    let mut folders: Vec<(u64, PathBuf, bool)> = fsx::entries(&runs)
        .into_iter()
        .filter(|r| r.is_dir())
        .map(|r| {
            let old = fs::metadata(&r)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age.as_secs() > OLD_DAYS * 86_400);
            (disk_usage(&r), r, old)
        })
        .collect();
    let all: u64 = folders.iter().map(|(b, _, _)| b).sum();
    let old: Vec<u64> = folders
        .iter()
        .filter(|(_, _, o)| *o)
        .map(|(b, _, _)| *b)
        .collect();
    println!(
        "\nRun folders in {}: {}, {}; {} last changed more than {OLD_DAYS} days ago, {}. They are the review history; whooper clean deletes none.",
        shown(&runs),
        folders.len(),
        size(all),
        old.len(),
        size(old.iter().sum())
    );
    folders.sort_by_key(|f| std::cmp::Reverse(f.0));
    if !folders.is_empty() {
        println!("Largest:");
        for (bytes, run, _) in folders.iter().take(5) {
            println!("  {:>8}  {}", size(*bytes), fsx::name_of(run));
        }
    }
    if provider_failed.is_some() {
        return Err(fsx::Exit::new(1, ""));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_du_prints_them() {
        assert_eq!(size(512 * 1024), "512 KB");
        assert_eq!(size(840 * 1024 * 1024), "840 MB");
        assert_eq!(size(5 * 1024 * 1024 * 1024 + 400 * 1024 * 1024), "5.4 GB");
    }

    #[test]
    fn a_sweep_removes_a_dead_runs_scratch_with_folders_it_may_not_write_and_says_what_stayed() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs/20310727T010246Z-12");
        // A Go module or checkout copied in keeps its folders read-only, so nothing in them can go.
        let locked = run.join("tmp/pr/cmd");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("main.go"), "package main").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        fs::set_permissions(run.join("tmp/pr"), fs::Permissions::from_mode(0o555)).unwrap();
        fs::write(run.join("findings.json"), "{}").unwrap();
        assert_eq!(left_in_state(state.path(), false).folders.len(), 1);
        let swept = left_in_state(state.path(), true);
        assert_eq!(swept.folders.len(), 1, "{swept:?}");
        assert!(swept.unremoved.is_empty(), "{swept:?}");
        assert!(!run.join("tmp").exists());
        assert!(run.join("findings.json").is_file());
    }

    #[test]
    fn a_runs_review_folders_include_its_sessions_scratch_and_keep_their_files() {
        let run = tempfile::tempdir().unwrap();
        let run = run.path();
        for folder in [
            "tmp",
            "asks",
            "sessions/1/tmp",
            "sessions/2/tfcache",
            "sessions/2/asks",
        ] {
            fs::create_dir_all(run.join(folder)).unwrap();
        }
        fs::write(run.join("sessions/1/transcript.jsonl"), "{}").unwrap();
        fs::write(run.join("sessions/same-findings.prompt.md"), "").unwrap();
        let folders: Vec<String> = review_folders(run)
            .iter()
            .map(|f| f.strip_prefix(run).unwrap().display().to_string())
            .collect();
        assert_eq!(folders, ["tmp", "sessions/1/tmp", "sessions/2/tfcache"]);
    }

    #[test]
    fn a_ps_that_lists_nothing_leaves_a_live_processs_lock_alone() {
        let me = i64::from(std::process::id());
        let failed = lock::Processes::listing(&[]);
        assert!(!stale_lock(&failed, me));
        assert!(stale_lock(&failed, 999_999_999));
        let other = lock::Processes::listing(&[(me, "/bin/zsh")]);
        assert!(stale_lock(&other, me));
        let review = lock::Processes::listing(&[(me, "/x/bin/whooper review item.json")]);
        assert!(!stale_lock(&review, me));
    }

    #[test]
    fn stale_locks_lists_the_locks_no_review_holds_and_removes_them_only_with_remove() {
        let state = tempfile::tempdir().unwrap();
        let locks = state.path().join("locks");
        // A process whose command line names whooper-review, as a review's does.
        let mut reviewer = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "whooper-review"])
            .spawn_locked()
            .unwrap();
        let pr_lock = |name: &str, pid: Option<u32>| {
            let folder = locks.join(name);
            fs::create_dir_all(folder.join("work")).unwrap();
            fs::write(folder.join("work/provider"), vec![1u8; 16 * 1024]).unwrap();
            if let Some(pid) = pid {
                fs::write(folder.join("pid"), format!("{pid}\n")).unwrap();
            }
            folder
        };
        let dead = pr_lock("org-repo-1", Some(999_999_999));
        let live = pr_lock("org-repo-2", Some(reviewer.id()));
        // One a command is still making, and a slot's flock file.
        let making = pr_lock("org-repo-3", None);
        fs::write(locks.join("connections.0"), "").unwrap();
        // A killed review's lock, whose teardown script, still pending, reads the lock's work/.
        let tearing_down = pr_lock("org-repo-4", Some(999_999_999));
        fs::write(tearing_down.join("run_id"), "r4\n").unwrap();
        let pending = state.path().join("cleanups/pending");
        fs::create_dir_all(&pending).unwrap();
        fs::write(pending.join("org-repo-0.json"), r#"{"run_id": "r4"}"#).unwrap();

        let listed = stale_locks(state.path(), false, &mut vec![]);
        let names: Vec<&PathBuf> = listed.iter().map(|(l, _)| l).collect();
        assert_eq!(names, [&dead]);
        assert!(listed[0].1 >= 16 * 1024, "{}", listed[0].1);
        assert!(dead.is_dir());

        assert_eq!(stale_locks(state.path(), true, &mut vec![]).len(), 1);
        assert!(!dead.exists());
        assert!(live.join("pid").is_file() && making.is_dir());
        assert!(tearing_down.join("work/provider").is_file());
        assert!(locks.join("connections.0").is_file());
        let _ = reviewer.kill();
        let _ = reviewer.wait();
        assert!(stale_locks(&state.path().join("none"), true, &mut vec![]).is_empty());
    }

    #[test]
    fn the_removed_line_names_locks_and_markers_only_when_there_are_some() {
        let swept = Swept::default();
        assert_eq!(swept.removed_line(), None);
        let swept = Swept {
            locks: vec![
                (PathBuf::from("a"), 8 * 1024),
                (PathBuf::from("b"), 16 * 1024),
            ],
            markers: 1,
            ..Swept::default()
        };
        assert_eq!(
            swept.removed_line().unwrap(),
            "removed what reviews that no longer run left: 0 checkout and scratch folders, 0 KB; 0 refs and 0 worktree entries in the repos' clones; 2 stale PR locks, 24 KB; 1 fix-agent marker"
        );
        let swept = Swept {
            folders: vec![(PathBuf::from("tmp"), 1024)],
            ..Swept::default()
        };
        assert!(!swept.removed_line().unwrap().contains("lock"));
    }
}
