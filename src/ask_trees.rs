//! The read-only checkouts an ask's agent reads code in with its file tools: every file of a repo at one
//! commit, at <cache>/ask-trees/<owner>-<repo>/<commit>/, with write permission removed from each file
//! and folder. whooper ask checks out the review's head and merge base before its agent starts, and
//! whooper ask-read pr checks out the head of any PR the agent names; the agent reads them with Read,
//! Grep, and Glob, as Claude's asks and reviews are given the whole ask-trees folder with --add-dir
//! (src/agent/). A review's agent checks out the other PRs of its stack with ask-read pr too.
//! A checkout holds files only, no .git: git reads go through whooper ask-read git.
//!
//! An ask reuses a commit's checkout, which sets its folder's modification time, the time it was last
//! used. After each new checkout, trim deletes the least recently used ones once all of them take more
//! than CAP, keeping any used in the last IN_USE, which an ask may still read; whooper clean --yes
//! deletes every one not used in the last IN_USE.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use crate::config;
use crate::fsx::{self, Exit, Result};
use eevee_sandbox::spawn::Spawn;

/// The folder of every ask checkout, whooper/ask-trees under $XDG_CACHE_HOME (default ~/.cache).
pub fn dir() -> PathBuf {
    config::xdg_dir("XDG_CACHE_HOME", ".cache").join("ask-trees")
}

/// How much disk the checkouts may take before a new one deletes the least recently used: about 15 of
/// example-org/widgets's, 337 MB each (2026-12-01). A constant; make it a setting should a repo's checkouts be
/// so big that this holds too few for one ask's head, base, and the stack's PRs.
pub const CAP: u64 = 5 * 1024 * 1024 * 1024;

/// How recently a checkout was used for trim and whooper clean to keep it, as an ask may still read
/// it: an ask stops at [ask] timeout_minutes, 30 by default, so a limit set above an hour needs this
/// raised.
const IN_USE: Duration = Duration::from_secs(3600);

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask-read: {}", message.into()))
}

/// The read-only checkout of commit, which names a commit in clone, the clone of repo: reused when it
/// exists, else checked out from the clone under its flock, which fetches the files the blob-less clone
/// lacks, as a review's checkout does. Returns the checkout's folder and the commit in full.
pub fn checkout(repo: &str, clone: &Path, commit: &str) -> Result<(PathBuf, String)> {
    let sha = crate::ask_read::git_in(clone)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg(format!("{commit}^{{commit}}"))
        .stderr(Stdio::null())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)?;
    let sha = String::from_utf8_lossy(&sha.stdout).trim().to_string();
    if sha.is_empty() {
        return Err(die(format!(
            "{repo} has no commit {commit} in Whooper's clone"
        )));
    }
    let parent = dir().join(repo.replace('/', "-"));
    let tree = parent.join(&sha);
    let mut made = false;
    if !tree.is_dir() {
        fs::create_dir_all(&parent)?;
        let _held = crate::lock::clone_write(&clone.join(".git"))?;
        if !tree.is_dir() {
            make(clone, &parent, &sha)?;
            made = true;
        }
    }
    used(&tree)?;
    if made {
        trim(CAP);
    }
    Ok((tree, sha))
}

/// Checks out sha in parent/.<sha>.<pid> with an index of its own, so the clone's index, HEAD, and
/// worktrees stay as they are; removes write permission there; and renames it to parent/<sha>. A
/// checkout cut off by a kill leaves the dot folder, which trim deletes once IN_USE old.
fn make(clone: &Path, parent: &Path, sha: &str) -> Result<()> {
    let partial = parent.join(format!(".{sha}.{}", std::process::id()));
    let index = parent.join(format!(".{sha}.{}.index", std::process::id()));
    let _ = remove(&partial);
    fs::create_dir(&partial)?;
    let status = crate::ask_read::git_in(clone)
        .env("GIT_INDEX_FILE", &index)
        .arg("--work-tree")
        .arg(&partial)
        .args(["read-tree", "--reset", "-u", sha])
        .stdout(Stdio::null())
        .status_locked();
    let _ = fs::remove_file(&index);
    crate::proc::check()?;
    if !status.is_ok_and(|s| s.success()) {
        let _ = remove(&partial);
        return Err(die(format!(
            "git could not check out {sha}; see its error above"
        )));
    }
    read_only(&partial)?;
    fs::rename(&partial, parent.join(sha))?;
    Ok(())
}

/// Removes write permission from path and everything under it; links are left alone.
fn read_only(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            read_only(&entry?.path())?;
        }
    }
    let mode = meta.permissions().mode() & !0o222;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// Deletes path with everything under it, first giving its owner write permission on each folder,
/// without which a folder's files cannot be deleted.
fn remove(path: &Path) -> std::io::Result<()> {
    fn writable(path: &Path) -> std::io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_dir() {
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(meta.permissions().mode() | 0o700),
            )?;
            for entry in fs::read_dir(path)? {
                writable(&entry?.path())?;
            }
        }
        Ok(())
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            writable(path)?;
            fs::remove_dir_all(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    }
}

/// Marks tree used now by setting its folder's modification time, which its owner may do without
/// write permission.
fn used(tree: &Path) -> std::io::Result<()> {
    fs::File::open(tree)?.set_modified(SystemTime::now())
}

/// When path was last used, by its modification time.
fn last_used(path: &Path) -> SystemTime {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// What trim found: the checkouts' size before and after.
pub struct Trimmed {
    pub before: u64,
    pub after: u64,
}

/// Deletes the least recently used checkouts until all of them take at most cap bytes, skipping those
/// used in the last IN_USE, and deletes the dot folders of checkouts a kill cut off once that old. What
/// it cannot delete stays for the next trim. It measures every file each time, about 0.4 s for each of
/// example-org/widgets's checkouts (2026-12-01), so 5 s at the cap; should that slow asks, keep each checkout's
/// size beside it when it is made.
pub fn trim(cap: u64) -> Trimmed {
    let fresh = SystemTime::now() - IN_USE;
    let mut trees: Vec<(SystemTime, u64, PathBuf)> = vec![];
    for repo in fsx::entries(&dir()) {
        for entry in fsx::entries(&repo) {
            let when = last_used(&entry);
            if fsx::name_of(&entry).starts_with('.') {
                if when < fresh {
                    let _ = remove(&entry);
                }
                continue;
            }
            trees.push((when, crate::clean::disk_usage(&entry), entry));
        }
    }
    let before: u64 = trees.iter().map(|(_, bytes, _)| bytes).sum();
    let mut after = before;
    trees.sort();
    for (when, bytes, tree) in trees {
        if after <= cap || when >= fresh {
            break;
        }
        if remove(&tree).is_ok() {
            after -= bytes;
        }
    }
    Trimmed { before, after }
}
