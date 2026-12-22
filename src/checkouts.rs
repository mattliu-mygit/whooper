//! The folders reviews check out the PR's head and merge base in, as git worktrees of the repo's clone:
//! <cache>/checkouts/<owner>-<repo>/<n>/head and base. Each review holds one folder alone while it runs,
//! and later reviews reuse it, so the checkouts sit at the same paths review after review. go keys its
//! build cache partly by the source files' folders, so a review at a folder an earlier review built in
//! reuses that review's entries for the packages that did not change: a Go service in
//! example-org/widgets, built at a commit and then at one 20 commits later, added 204 MB to the cache
//! and took 7 s the second time at the same folder, against 604 MB and 10 s at another (2026-12-01).
//!
//! A review holds its folder by an exclusive flock on it, taking the lowest-numbered one no other review
//! holds, so reviews running at once each have their own, and a repo has as many folders as it ever had
//! reviews at once. The flock goes with the process, so a review killed before its cleanup leaves its
//! folder free for the next one. The review that takes a folder checks out its commits over what is
//! there, discarding changes, and removes every untracked and ignored file but its node_modules folders
//! (NODE_MODULES); a tree git cannot reuse, as one the clone no longer knows, or one left sparse or with
//! files git skips, is checked out anew. A review that ends cleans its trees the same way, so the folder
//! holds no file the review made but the packages its setup script installed.
//! A round removes the worktrees of a folder unused for 3 days but the first [review] local_parallel,
//! and the packages of one unused for a day (clean::trim_idle).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::config;
use crate::fsx::{self, Exit, Result};
use crate::lock::{self, Flock};
use eevee_sandbox::spawn::Spawn;

/// The folders a JavaScript package manager installs packages in, which a worktree keeps from one
/// review to the next (reset): deleting and reinstalling some 2,800 packages each review took about
/// 10 s a session, and macOS's file tracking, indexing, and security tools spent cores on each file.
/// The next review's install, such as bun install --frozen-lockfile, changes only what its lockfile
/// changes. A package a PR's lockfile no longer lists can stay installed until the folder's
/// node_modules are trimmed (clean::trim_node_modules), so a test importing it could pass.
pub const NODE_MODULES: &str = "node_modules";

/// The file in a checkout folder whose modification time says when a review last took the folder,
/// which orders clean::trim_node_modules.
pub const LAST_USED: &str = "last-used";

/// The folder of every repo's checkout folders, whooper/checkouts under $XDG_CACHE_HOME (default
/// ~/.cache).
pub fn checkouts_dir() -> PathBuf {
    config::xdg_dir("XDG_CACHE_HOME", ".cache").join("checkouts")
}

/// A checkout folder a review holds, with its worktrees head/ and base/.
pub struct Slot {
    /// The folder, with no symbolic link in its path, so the paths go prints match it.
    pub folder: PathBuf,
    _flock: Flock,
}

impl Slot {
    pub fn head(&self) -> PathBuf {
        self.folder.join("head")
    }

    pub fn base(&self) -> PathBuf {
        self.folder.join("base")
    }

    /// The worktrees as run.json records them, which the steps read (worktrees).
    pub fn record(&self) -> Value {
        json!({"head": self.head(), "base": self.base()})
    }
}

/// Takes the lowest-numbered checkout folder of repo that no other review holds, making it when none
/// is free.
pub fn take(repo: &str) -> Result<Slot> {
    let top = checkouts_dir().join(repo.replace('/', "-"));
    for n in 0.. {
        let folder = top.join(n.to_string());
        fs::create_dir_all(&folder)?;
        if let Some(flock) = lock::try_exclusive(&folder)? {
            fs::write(folder.join(LAST_USED), "")?;
            return Ok(Slot {
                folder: fs::canonicalize(&folder)?,
                _flock: flock,
            });
        }
    }
    unreachable!()
}

/// A git command in folder, with no GIT_DIR or GIT_WORK_TREE from the environment, which would point it
/// at another repository.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null());
    command
}

/// Whether tree is the top of a worktree of clone. A folder without its own .git file is not, which
/// keeps git from finding a repository in a folder above it, such as a home folder kept in git, and
/// cleaning that.
fn of_clone(clone: &Path, tree: &Path) -> bool {
    if !tree.join(".git").is_file() {
        return false;
    }
    let Ok(out) = git(tree)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines().map(|l| fs::canonicalize(l).ok());
    out.status.success()
        && lines.next().flatten() == fs::canonicalize(tree).ok()
        && lines.next().flatten() == fs::canonicalize(clone.join(".git")).ok()
}

/// How long a checkout keeps a node_modules folder from when it was installed: a setup script that
/// installs packages each review changes only what the lockfile changes, so an install can drift from
/// it, as packages a lockfile no longer lists stay.
const PACKAGES_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Checks out commit in tree, a worktree of clone, discarding its changes, and removes every untracked
/// and ignored file there, but, when keep_packages, its node_modules folders installed less than
/// PACKAGES_KEPT ago, as a setup script that installs them each time brings them up to date; false
/// when git fails.
fn reset(tree: &Path, commit: &str, keep_packages: bool) -> bool {
    let ok = |command: &mut Command| {
        command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status_locked()
            .is_ok_and(|s| s.success())
    };
    if !ok(git(tree).args(["checkout", "--quiet", "--force", "--detach", commit])) {
        return false;
    }
    // The node_modules folders installed less than PACKAGES_KEPT ago, by when each was made, which a
    // new install after a drop sets anew, as patterns git clean leaves alone; it removes the older
    // installs itself, which keeps the files of a node_modules folder the repo commits.
    let mut keep = vec![];
    if keep_packages {
        let mut installs = vec![];
        crate::clean::find_node_modules(tree, &mut installs);
        for install in installs {
            // A file system without birth times, such as Linux's virtiofs, gives the last change to
            // the folder's own entries instead, which an install that adds or drops a package sets.
            let made = fs::metadata(&install).and_then(|m| m.created().or_else(|_| m.modified()));
            let young = made.is_ok_and(|t| t.elapsed().is_ok_and(|age| age <= PACKAGES_KEPT));
            if let (true, Ok(path)) = (young, install.strip_prefix(tree)) {
                keep.push("-e".to_string());
                keep.push(format!("/{}/", path.display()));
            }
        }
    }
    ok(git(tree).args(["clean", "--quiet", "-ffdx"]).args(&keep))
}

/// Puts tree, a worktree, back to commit as committed, but keeps its ignored files, such as installed
/// packages and build output; false when git fails.
pub fn restore(tree: &Path, commit: &str) -> bool {
    let ok = |args: &[&str]| {
        git(tree)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status_locked()
            .is_ok_and(|s| s.success())
    };
    ok(&["checkout", "--quiet", "--force", "--detach", commit]) && ok(&["clean", "--quiet", "-ffd"])
}

/// Whether tree's worktree hides files or their changes, as a PR's own code may leave it for the next
/// review to take the folder: a sparse checkout, which checks out only the files its patterns name;
/// files marked skip-worktree, whose edits checkout --force keeps; or files marked assume-unchanged,
/// whose later edits git status and git diff don't show. A new worktree clears all three, as its index
/// and its own config start empty. The check takes under 30 ms a tree on example-org/widgets's 29,000 files;
/// true when git fails. A sparse checkout set in the clone's shared config rather than the worktree's
/// would make every new worktree sparse too; it is left to the user, as hooks there are.
fn hides_files(tree: &Path) -> bool {
    let sparse = git(tree)
        .args(["config", "--type=bool", "--get", "core.sparseCheckout"])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output);
    if sparse.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true") {
        return true;
    }
    // ls-files -v tags a plain entry H, a skip-worktree one S, and an assume-unchanged one in lowercase.
    let Ok(out) = git(tree)
        .args(["ls-files", "-v"])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
    else {
        return true;
    };
    !out.status.success()
        || out
            .stdout
            .split(|&b| b == b'\n')
            .any(|line| !line.is_empty() && !line.starts_with(b"H "))
}

/// Puts commit in tree as a worktree of clone that holds nothing else: the worktree there reset to it,
/// or a new one when tree holds none git can reuse or one that hides files (hides_files). git's error output is passed on. Run under the
/// clone's flock, since a checkout fetches the files the blob-less clone lacks. keep_packages keeps
/// the node_modules folders an earlier review installed, for a repo whose setup script installs them
/// again (NODE_MODULES); without one, nothing would bring them up to date for this commit.
pub fn put(clone: &Path, tree: &Path, commit: &str, keep_packages: bool) -> Result<()> {
    if fs::symlink_metadata(tree).is_ok() {
        if of_clone(clone, tree) && !hides_files(tree) && reset(tree, commit, keep_packages) {
            return Ok(());
        }
        fs::remove_dir_all(tree).or_else(|_| fs::remove_file(tree))?;
    }
    // --force adds the worktree even when the clone still lists one at tree whose folder is gone.
    let out = git(clone)
        .args(["worktree", "add", "--quiet", "--force", "--detach"])
        .arg(tree)
        .arg(commit)
        .stderr(crate::review::to_stderr())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)?;
    crate::proc::check()?;
    if !out.status.success() {
        return Err(Exit::new(crate::proc::code(out.status), ""));
    }
    Ok(())
}

/// Moves tree, a worktree of clone, to to, as git worktree move does, so the clone lists it there; a
/// worktree of clone at to goes first, as git worktree remove does, and any other file there but a
/// worktree of another clone, which it refuses to remove, as that clone would list it still. Run under
/// the clone's flock.
pub fn move_tree(clone: &Path, tree: &Path, to: &Path) -> Result<()> {
    if !of_clone(clone, tree) {
        return Err(Exit::new(
            1,
            format!(
                "whooper: {} is no worktree of {}",
                tree.display(),
                clone.display()
            ),
        ));
    }
    if fs::symlink_metadata(to).is_ok() {
        if of_clone(clone, to) {
            let _ = git(clone)
                .args(["worktree", "remove", "--force", "--force"])
                .arg(to)
                .stderr(Stdio::null())
                .status_locked();
        } else if let Some(other) = common_dir(to) {
            return Err(Exit::new(
                1,
                format!(
                    "whooper: {} is a worktree of {}",
                    to.display(),
                    other.display()
                ),
            ));
        }
        if fs::symlink_metadata(to).is_ok() {
            fs::remove_dir_all(to).or_else(|_| fs::remove_file(to))?;
        }
    }
    // --force moves it even when the clone still lists a worktree at to whose folder is gone.
    let out = git(clone)
        .args(["worktree", "move", "--force"])
        .arg(tree)
        .arg(to)
        .stderr(crate::review::to_stderr())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)?;
    if !out.status.success() {
        return Err(Exit::new(crate::proc::code(out.status), ""));
    }
    Ok(())
}

/// The .git folder of the clone tree is a worktree of, when it is one git still reads.
fn common_dir(tree: &Path) -> Option<PathBuf> {
    if !tree.join(".git").is_file() {
        return None;
    }
    git(tree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)
        .ok()
        .filter(|out| out.status.success())
        .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

/// How long removal waits for a clone's flock, which a review's fetch or checkout holds for seconds.
const REMOVE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Removes tree, as git worktree remove does in the clone tree is a worktree of, under the clone's
/// flock, or the folder alone when it is no worktree; false when the clone stayed busy for
/// REMOVE_WAIT, leaving tree as it was. Run while holding the checkout folder's flock.
pub fn remove_tree(tree: &Path) -> bool {
    if let Some(git_dir) = common_dir(tree)
        && let Some(clone) = git_dir.parent()
    {
        let Some(_held) = lock::clone_write_for(&git_dir, REMOVE_WAIT) else {
            return false;
        };
        let _ = git(clone)
            .args(["worktree", "remove", "--force", "--force"])
            .arg(tree)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status_locked();
    }
    // What git left, such as a folder no clone knows.
    let _ = fs::remove_dir_all(tree);
    true
}

/// Cleans tree, a worktree of clone, back to its commit as checked out, when it is one; what git fails
/// to clean, the next review to take the folder cleans.
pub fn clean(clone: &Path, tree: &Path) {
    if of_clone(clone, tree) {
        reset(tree, "HEAD", true);
    }
}

/// The head and merge-base worktrees of the review run, by the paths its run.json records, or for a
/// run without them, as a review from before checkout folders left, head/ and base/ in run.
pub fn worktrees(run: &Path) -> Result<(PathBuf, PathBuf)> {
    let ran = fsx::read_object(&run.join("run.json")).unwrap_or_default();
    let recorded = |side: &str| {
        ran.get("worktrees")
            .and_then(|w| w.get(side))
            .and_then(Value::as_str)
            .map(PathBuf::from)
    };
    match (recorded("head"), recorded("base")) {
        (Some(head), Some(base)) => Ok((head, base)),
        _ => {
            let root = fs::canonicalize(run)?;
            Ok((root.join("head"), root.join("base")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_refuses_to_replace_another_clones_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |folder: &Path, args: &[&str]| {
            let out = git(folder).args(args).output_locked().unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        for name in ["a", "b"] {
            let clone = root.join(name);
            fs::create_dir(&clone).unwrap();
            run(&clone, &["init", "--quiet"]);
            run(
                &clone,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.com",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "one",
                ],
            );
        }
        let (a, b) = (root.join("a"), root.join("b"));
        let tree = root.join("tree");
        let to = root.join("to");
        run(
            &a,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                tree.to_str().unwrap(),
            ],
        );
        run(
            &b,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                to.to_str().unwrap(),
            ],
        );
        let refused = move_tree(&a, &tree, &to).unwrap_err();
        assert!(
            refused.message.contains("is a worktree of"),
            "{}",
            refused.message
        );
        assert!(of_clone(&b, &to) && of_clone(&a, &tree));
        // A folder no clone knows is replaced.
        run(&b, &["worktree", "remove", "--force", to.to_str().unwrap()]);
        fs::create_dir(&to).unwrap();
        fs::write(to.join("stray"), "").unwrap();
        move_tree(&a, &tree, &to).unwrap();
        assert!(of_clone(&a, &to) && !to.join("stray").exists());
    }
}
