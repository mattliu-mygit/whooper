//! whooper submit --with-fixes: replays the fixes the user included (src/fixes.rs) onto the PR's head
//! as git am would, one commit per fix with the user's git identity as author, and pushes them to the
//! PR's branch without force, so a push the author made meanwhile makes it fail rather than lose their
//! commits. It builds each commit in an index of its own, never a checkout, so the clone's own branches
//! and checkouts never change and a large repo's files are not written out: checking out and removing
//! a 29,000-file repo took about 13 seconds of a 20-second submit. When GitHub refuses
//! the push, as for a fork whose author doesn't allow maintainers' edits, each fix posts with its
//! comment instead: as a suggestion GitHub can apply when it changes one range of lines the PR's diff
//! shows, else as the patch in a code block.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::diff::{self, FileDiff};
use crate::fsx::{Exit, Result};
use eevee_os::spawn::Spawn;

/// What a push of the fixes came to.
pub enum Pushed {
    /// The branch's head is now head, with one commit for each fix, each (short SHA, subject).
    Done {
        head: String,
        commits: Vec<(String, String)>,
    },
    /// The branch has commits the push did not start from, so git refused it as no fast-forward.
    Rejected,
    /// GitHub did not let the user push, with why.
    Refused(String),
}

/// The URL whooper submit pushes to: the repository on GitHub that holds the PR's branch, over HTTPS,
/// as Whooper's clones fetch, with the user's git credentials.
fn url(repo: &str) -> String {
    format!("https://github.com/{repo}.git")
}

/// git in folder, with no GIT_DIR, GIT_WORK_TREE, or GIT_INDEX_FILE from the environment, no hooks,
/// which belong to the user's own commits, and no prompt for a login; what it printed, or its error
/// output and output.
fn git(folder: &Path, args: &[&str]) -> std::result::Result<String, String> {
    git_fed(folder, args, None, None)
}

/// git as git runs it, with input, when given, on its standard input, and index, when given, as its
/// index file.
fn git_fed(
    folder: &Path,
    args: &[&str],
    input: Option<&str>,
    index: Option<&Path>,
) -> std::result::Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args(["-c", "core.hooksPath=/dev/null"])
        // Each commit's automatic maintenance (gc, git maintenance run --auto) takes minutes on a
        // large clone, such as example-org/example-monorepo's, and the push needs none of it.
        .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(input.map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let mut child = command.spawn_locked().map_err(|e| e.to_string())?;
    // Each command fed here reads all its input before it prints much, so writing it first cannot
    // block on output.
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let printed = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(printed)
    } else {
        Err(format!("{}{printed}", String::from_utf8_lossy(&out.stderr))
            .trim()
            .to_string())
    }
}

/// Replays patches, in order, onto commit head in clone, each as its own commit with its message
/// and the user's git identity as author and committer, and pushes them to branch of repo on GitHub
/// without force, all under the clone's write flock. Each commit is made as git am makes it, with
/// git mailinfo, git apply, and git commit-tree, but in an index of its own in a temporary folder,
/// so nothing is checked out. Each patch is its file in the run folder, which names it in errors,
/// and the text the submit's fingerprint hashed, which git reads on its standard input: anything
/// that can write the run folder or the temporary folder, such as an ask's agent, could change a
/// file after the hash. Fails, pushing nothing, when a patch does not apply or git has no identity
/// for the user.
pub fn push(
    clone: &Path,
    head: &str,
    patches: &[(&Path, &str)],
    repo: &str,
    branch: &str,
) -> Result<Pushed> {
    let die = |what: &str, why: String| {
        Exit::new(
            1,
            format!("whooper-submit: nothing pushed or posted: {what}:\n{why}"),
        )
    };
    if !clone.join(".git").is_dir() {
        return Err(die("no clone of the repo", clone.display().to_string()));
    }
    let _held = crate::lock::clone_write(&clone.join(".git"))?;
    if git(clone, &["cat-file", "-e", &format!("{head}^{{commit}}")]).is_err() {
        crate::fsx::progress("Fetching the PR's head");
        git(
            clone,
            &["fetch", "--quiet", "--no-write-fetch-head", "origin", head],
        )
        .map_err(|why| die("couldn't fetch the PR's head", why))?;
    }
    let dir = tempfile::tempdir()?;
    let index = dir.path().join("index");
    let (message, diff) = (dir.path().join("message"), dir.path().join("diff"));
    let at = |path: &Path| path.display().to_string();
    let in_index = |args: &[&str], input: Option<&str>| git_fed(clone, args, input, Some(&index));
    in_index(&["read-tree", head], None).map_err(|why| die("couldn't read the PR's head", why))?;
    let mut new = head.to_string();
    // commit-tree doesn't read commit.gpgSign, which git am did, so a user who signs commits signs
    // the fixes too, and a branch that requires signed commits takes them.
    let sign =
        git(clone, &["config", "--type=bool", "commit.gpgSign"]).is_ok_and(|v| v.trim() == "true");
    for (i, (file, text)) in patches.iter().enumerate() {
        crate::fsx::progress(&format!("Committing fix {} of {}", i + 1, patches.len()));
        let applies = |why| {
            die(
                &format!("{} does not apply on the PR's head", file.display()),
                why,
            )
        };
        // mailinfo splits the patch into its message, without the subject, and its diff, and prints
        // the subject; git am's message is the subject, a blank line, and the rest, tidied.
        let info = git_fed(
            clone,
            &["mailinfo", &at(&message), &at(&diff)],
            Some(text),
            None,
        )
        .map_err(applies)?;
        let subject = info
            .lines()
            .find_map(|line| line.strip_prefix("Subject: "))
            .unwrap_or_default();
        let rest = std::fs::read_to_string(&message)?;
        let whole = git_fed(
            clone,
            &["stripspace"],
            Some(&format!("{subject}\n\n{rest}")),
            None,
        )
        .map_err(applies)?;
        in_index(&["apply", "--cached", &at(&diff)], None).map_err(applies)?;
        let tree = in_index(&["write-tree"], None).map_err(applies)?;
        new = git_fed(
            clone,
            &[
                &["commit-tree", tree.trim(), "-p", &new, "-F", "-"][..],
                if sign { &["-S"] } else { &[] },
            ]
            .concat(),
            Some(&whole),
            None,
        )
        .map_err(|why| die("couldn't commit a fix as you", why))?
        .trim()
        .to_string();
    }
    let refspec = format!("{new}:refs/heads/{branch}");
    crate::fsx::progress(&format!("Pushing to {repo} branch {branch}"));
    if let Err(why) = git(clone, &["push", "--quiet", &url(repo), &refspec]) {
        return if why.contains("[rejected]")
            || why.contains("non-fast-forward")
            || why.contains("fetch first")
        {
            Ok(Pushed::Rejected)
        } else if [
            "Permission to",
            "403",
            "denied",
            "[remote rejected]",
            "protected branch",
        ]
        .iter()
        .any(|word| why.contains(word))
        {
            let line = why
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or_default();
            Ok(Pushed::Refused(
                line.trim_start_matches("remote: ").to_string(),
            ))
        } else {
            Err(die(&format!("pushing to {repo} failed"), why))
        };
    }
    let log = git(
        clone,
        &[
            "log",
            "--reverse",
            "--format=%h%x09%s",
            &format!("{head}..{new}"),
        ],
    )
    .map_err(|why| die("git failed", why))?;
    let commits = log
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(sha, subject)| (sha.to_string(), subject.to_string()))
        .collect();
    Ok(Pushed::Done { head: new, commits })
}

/// Pushes, without force, one commit on top of branch of repo as it is now that undoes the fixes a
/// submit pushed, head..pushed, each commits' (short SHA, subject), after GitHub refused the review
/// they came with: the diff of head and pushed applied in reverse to the branch's head, in an index
/// of its own, as push commits, with the user's identity and signature. The revert commit's SHA, or
/// why it couldn't revert, as when the author changed the fixed lines since or pushed again meanwhile.
pub fn revert(
    clone: &Path,
    head: &str,
    pushed: &str,
    commits: &[(String, String)],
    repo: &str,
    branch: &str,
) -> std::result::Result<String, String> {
    let _held = crate::lock::clone_write(&clone.join(".git")).map_err(|e| e.message)?;
    crate::fsx::progress("Reverting the fixes");
    let now = branch_head(clone, repo, branch)
        .ok_or_else(|| format!("couldn't read branch {branch} of {repo}"))?;
    if git(clone, &["cat-file", "-e", &format!("{now}^{{commit}}")]).is_err() {
        git(
            clone,
            &[
                "fetch",
                "--quiet",
                "--no-write-fetch-head",
                &url(repo),
                &format!("refs/heads/{branch}"),
            ],
        )?;
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let index = dir.path().join("index");
    let diff = dir.path().join("diff");
    let in_index = |args: &[&str], input: Option<&str>| git_fed(clone, args, input, Some(&index));
    in_index(&["read-tree", &now], None)?;
    let fixes = git(clone, &["diff", "--binary", head, pushed])?;
    std::fs::write(&diff, fixes).map_err(|e| e.to_string())?;
    in_index(
        &[
            "apply",
            "--cached",
            "--reverse",
            &diff.display().to_string(),
        ],
        None,
    )
    .map_err(|why| format!("the fixes no longer undo on the branch's head {now}: {why}"))?;
    let tree = in_index(&["write-tree"], None)?;
    let listed: String = commits
        .iter()
        .map(|(sha, subject)| format!("- {sha} {subject}\n"))
        .collect();
    let message = format!(
        "Revert the fixes Whooper pushed\n\nGitHub refused the review they came with, so this reverts:\n{listed}"
    );
    let sign =
        git(clone, &["config", "--type=bool", "commit.gpgSign"]).is_ok_and(|v| v.trim() == "true");
    let new = git_fed(
        clone,
        &[
            &["commit-tree", tree.trim(), "-p", &now, "-F", "-"][..],
            if sign { &["-S"] } else { &[] },
        ]
        .concat(),
        Some(&message),
        None,
    )?
    .trim()
    .to_string();
    git(
        clone,
        &[
            "push",
            "--quiet",
            &url(repo),
            &format!("{new}:refs/heads/{branch}"),
        ],
    )?;
    Ok(new)
}

/// The head of branch of repo on GitHub now, as git reads it from clone, for a push git rejected; None
/// when it cannot tell.
pub fn branch_head(clone: &Path, repo: &str, branch: &str) -> Option<String> {
    let out = git(
        clone,
        &["ls-remote", &url(repo), &format!("refs/heads/{branch}")],
    )
    .ok()?;
    let sha = out.split_whitespace().next()?;
    (sha.len() == 40).then(|| sha.to_string())
}

/// Fetches each of shas that clone lacks from GitHub, under the clone's write flock, as for the
/// commits a push of the fixes made, which no branch of the clone keeps, so git may prune them. A
/// fetch that fails leaves it to the reads after it, which then find nothing.
pub fn fetch_missing(clone: &Path, shas: &[&str]) {
    if !clone.join(".git").is_dir() {
        return;
    }
    let missing: Vec<&str> = shas
        .iter()
        .copied()
        .filter(|sha| git(clone, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_err())
        .collect();
    if missing.is_empty() {
        return;
    }
    let Ok(_held) = crate::lock::clone_write(&clone.join(".git")) else {
        return;
    };
    for sha in missing {
        let _ = git(
            clone,
            &["fetch", "--quiet", "--no-write-fetch-head", "origin", sha],
        );
    }
}

/// The lines between the commits old and new in clone, one diff part per file with no context, which
/// moved_line reads; empty when git cannot tell.
pub fn changes(clone: &Path, old: &str, new: &str) -> Vec<FileDiff> {
    diff::diff_files(
        &git(
            clone,
            &["diff", "--no-color", "--no-ext-diff", "-U0", old, new],
        )
        .unwrap_or_default(),
    )
}

/// Where line of path at the commit changes starts from sits at the commit it ends at: moved by the
/// lines each change above it adds or removes; a line a change replaced moves to that change's first
/// line.
pub fn moved_line(changes: &[FileDiff], path: &str, line: i64) -> i64 {
    let Some(file) = changes.iter().find(|f| f.old.as_deref() == Some(path)) else {
        return line;
    };
    let mut shift = 0;
    for &[old_start, old_count, new_start, new_count] in &file.hunks {
        // With no context, a hunk that removes nothing adds its lines after line old_start.
        let last = if old_count == 0 {
            old_start
        } else {
            old_start + old_count - 1
        };
        if last < line {
            shift += new_count - old_count;
        } else if old_count > 0 && old_start <= line {
            return new_start.max(1);
        }
    }
    line + shift
}

/// A fence of backticks for a code block holding text: three, or one more than the longest run in it.
fn fence(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

/// The diff of patch, a commit as git format-patch writes it, without its header and signature.
fn diff_of(patch: &str) -> &str {
    let start = patch.find("diff --git ").unwrap_or(0);
    let body = &patch[start..];
    body.rfind("\n-- \n")
        .map_or(body, |end| &body[..=end])
        .trim_end()
}

/// The suggestion patch makes, when it changes one range of lines in one file and every line of the
/// range is on the RIGHT side of the PR's diff (files), where GitHub takes a suggestion: (path, first
/// line, last line, the lines that replace them). A change that only adds lines takes the line above
/// it, or else below it, into its range, since a suggestion replaces at least one line. None for any
/// other change, such as one in two places, a new file, or one at a file's end without a newline.
fn suggestion(patch: &str, files: &[FileDiff]) -> Option<(String, i64, i64, Vec<String>)> {
    let diff = diff_of(patch);
    let changed = diff::diff_files(diff);
    let [file] = changed.as_slice() else {
        return None;
    };
    if file.old.as_deref() != Some(file.path.as_str())
        || file.hunks.len() != 1
        || diff.contains("\n\\ ")
    {
        return None;
    }
    let lines: Vec<&str> = diff
        .split('\n')
        .skip_while(|l| !l.starts_with("@@ "))
        .skip(1)
        .collect();
    let context = |l: &&&str| l.starts_with(' ') || l.is_empty();
    let before = lines.iter().take_while(context).count();
    let after = lines.iter().rev().take_while(context).count();
    let mut first = file.hunks[0][0] + before as i64;
    let mut middle: Vec<&str> = lines[before..lines.len() - after].to_vec();
    if !middle.iter().any(|l| !l.starts_with('+')) {
        if before > 0 {
            first -= 1;
            middle.insert(0, lines[before - 1]);
        } else if after > 0 {
            middle.push(lines[lines.len() - after]);
        } else {
            return None;
        }
    }
    let replaced = middle.iter().filter(|l| !l.starts_with('+')).count() as i64;
    let last = first + replaced - 1;
    if !(first..=last).all(|line| diff::in_diff(files, &file.path, "RIGHT", line)) {
        return None;
    }
    let new = middle
        .iter()
        .filter(|l| !l.starts_with('-'))
        .map(|l| l.get(1..).unwrap_or_default().to_string())
        .collect();
    Some((file.path.clone(), first, last, new))
}

/// The comment that posts in place of a pushed fix's comment when GitHub refuses the push: the comment
/// as it would post (placed, with its path, side, line, and body), then the fix as a suggestion on
/// the lines it changes when it can be one (suggestion) and suggest is true, else the patch's diff in a
/// code block, on the comment's own line. files is the PR's diff at the head the patch applies to.
pub fn fallback(
    placed: &Value,
    body: &str,
    patch: &str,
    files: &[FileDiff],
    suggest: bool,
) -> Value {
    if let Some((path, first, last, new)) = suggest.then(|| suggestion(patch, files)).flatten() {
        let text = new.join("\n");
        let fence = fence(&text);
        let mut comment = json!({"path": path, "line": last, "side": "RIGHT",
            "body": format!("{body}\n\n{fence}suggestion\n{text}\n{fence}")});
        if first < last {
            comment["start_line"] = json!(first);
            comment["start_side"] = json!("RIGHT");
        }
        return comment;
    }
    let diff = diff_of(patch);
    let fence = fence(diff);
    json!({"path": placed["path"], "line": placed["line"], "side": placed["side"],
        "body": format!("{body}\n\nThe fix, which Whooper couldn't push:\n\n{fence}diff\n{diff}\n{fence}")})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A commit as git format-patch writes it, changing a.txt with hunk.
    fn patch(hunk: &str) -> String {
        format!(
            "From 1a2b3c4 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] Fix: it\n\n---\n a.txt | 2 +-\n\ndiff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n{hunk}-- \n2.50.0\n\n"
        )
    }

    /// The PR's diff: a.txt's lines 1 to 8 are new.
    fn pr() -> Vec<FileDiff> {
        diff::diff_files("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,8 @@\n")
    }

    #[test]
    fn a_fix_of_one_range_in_the_diff_is_a_suggestion() {
        let one = patch("@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n");
        let placed = json!({"path": "a.txt", "line": 5, "side": "RIGHT"});
        let comment = fallback(&placed, "**nit:** Shout.", &one, &pr(), true);
        assert_eq!(comment["line"], 2);
        assert!(comment.get("start_line").is_none());
        assert_eq!(
            comment["body"],
            "**nit:** Shout.\n\n```suggestion\nTWO\n```"
        );
        // A change that only adds a line takes the line above it.
        let added = patch("@@ -2,2 +2,3 @@\n two\n+two and a half\n three\n");
        let comment = fallback(&placed, "Add it.", &added, &pr(), true);
        assert_eq!(comment["line"], 2);
        assert_eq!(
            comment["body"],
            "Add it.\n\n```suggestion\ntwo\ntwo and a half\n```"
        );
    }

    #[test]
    fn a_fix_in_two_places_or_outside_the_diff_shows_its_diff() {
        let two = patch("@@ -1,1 +1,1 @@\n-one\n+ONE\n@@ -8,1 +8,1 @@\n-eight\n+EIGHT\n");
        let placed = json!({"path": "a.txt", "line": 5, "side": "RIGHT"});
        let comment = fallback(&placed, "Shout.", &two, &pr(), true);
        assert_eq!(comment["line"], 5);
        let body = comment["body"].as_str().unwrap();
        assert!(
            body.starts_with(
                "Shout.\n\nThe fix, which Whooper couldn't push:\n\n```diff\ndiff --git a/a.txt"
            ),
            "{body}"
        );
        assert!(body.ends_with("+EIGHT\n```"), "{body}");
        let outside = patch("@@ -9,1 +9,1 @@\n-nine\n+NINE\n");
        assert!(
            fallback(&placed, "x", &outside, &pr(), true)["body"]
                .as_str()
                .unwrap()
                .contains("```diff")
        );
        let one = patch("@@ -1,1 +1,1 @@\n-one\n+ONE\n");
        assert!(
            fallback(&placed, "x", &one, &pr(), false)["body"]
                .as_str()
                .unwrap()
                .contains("```diff")
        );
    }

    #[test]
    fn a_line_moves_by_the_lines_changes_above_it_add() {
        let changes = diff::diff_files(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -2,0 +3,2 @@\n+x\n+y\n@@ -5,2 +7 @@\n-a\n-b\n+c\n",
        );
        assert_eq!(moved_line(&changes, "a.txt", 1), 1);
        assert_eq!(moved_line(&changes, "a.txt", 2), 2);
        assert_eq!(moved_line(&changes, "a.txt", 3), 5);
        assert_eq!(moved_line(&changes, "a.txt", 6), 7);
        assert_eq!(moved_line(&changes, "a.txt", 9), 10);
        assert_eq!(moved_line(&changes, "b.txt", 9), 9);
    }

    #[test]
    fn a_fence_is_longer_than_any_run_of_backticks_in_its_text() {
        assert_eq!(fence("plain"), "```");
        assert_eq!(fence("a ```` b"), "`````");
    }
}
