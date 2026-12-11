//! whooper ask-read: the reads an agent may make beyond what Whooper gave it, each of which writes
//! nothing on GitHub and nothing in the repo's clone but a fetched PR head, and only of a repo the
//! config has a [repos] table for. An agent holds no GitHub login, so in an agent's program
//! (broker::VAR set) ask-read sends its arguments to the job's broker, which runs ask-read again in
//! Whooper's own process with the user's login (src/agent/broker.rs); elsewhere, as in the user's
//! terminal and in the broker, it reads itself.
//!
//! - `github <gh read>` runs one of gh's read commands, which src/gh_reads.rs allows, such as
//!   `pr view 12 -R owner/repo` or `repos/owner/repo/pulls/12/files`, a REST endpoint read with GET.
//!   The agents' `gh` runs this (src/agent/github.rs).
//! - `pr <owner/repo> <n>` fetches PR n's head into Whooper's clone of the repo, checks its files out
//!   read-only in a folder of their own (src/ask_trees.rs), and prints its commit and that folder.
//! - `git <owner/repo> <subcommand> [args]` runs one of git's read commands in that clone.
//!
//! A read it refuses exits gh_reads::REFUSED.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::agent::broker;
use crate::config;
use crate::fsx::{Exit, Result};
use crate::gh_reads::{self, refuse};
use crate::proc;

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask-read: {}", message.into()))
}

const USAGE: &str = "usage: whooper ask-read github <gh read>, such as pr view <n> -R <owner/repo>, or <endpoint> [--jq <expr>] [--paginate] [--slurp] [--include] [-f <key>=<value>]... for repos/<owner>/<repo>/..., whooper ask-read pr <owner/repo> <n>, which prints the head's commit and the folder its files are checked out in, or whooper ask-read git <owner/repo> <log|show|diff|grep|ls-tree|blame|merge-base|rev-parse> [args]";

/// The git commands `git` runs, each of which only reads the repository.
const GIT_READS: [&str; 8] = [
    "log",
    "show",
    "diff",
    "grep",
    "ls-tree",
    "blame",
    "merge-base",
    "rev-parse",
];

/// Options of those commands that write a file, run a program, or read a file outside the clone, which
/// `git` refuses, each as the start of a long option, and each start of one's name, such as
/// --open-files, which git takes for the whole name. A denylist, as of git 2.50: an option a newer git
/// adds that writes or runs something needs adding here.
const GIT_REFUSED: [&str; 8] = [
    "--output",
    "--open-files-in-pager",
    "--ext-diff",
    "--textconv",
    "--no-index",
    "--orderfile",
    "--contents",
    "--ignore-revs-file",
];

/// Options of those commands whose names start a name GIT_REFUSED holds, which git takes as themselves.
const GIT_KEPT: [&str; 2] = ["--text", "--ignore-rev"];

/// How long a git command ask-read runs under the clone's flock may take. Reviews and asks wait for the
/// flock, and a search through old files' contents, such as log -S, can take hours in the blob-less
/// clone, which fetches each file it lacks from GitHub one at a time.
const GIT_LIMIT: Duration = Duration::from_secs(5 * 60);

/// whooper ask-read <github|pr|git> ...: see the module's comment.
pub fn ask_read(args: &[String]) -> Result<()> {
    // Forwarding catches no signal, so a stop ends it at once, which closes its connection and has the
    // broker stop the read.
    if let Some(value) = std::env::var_os(broker::VAR)
        && let Some((action, rest)) = args.split_first()
        && ["github", "pr", "git"].contains(&action.as_str())
    {
        let args = match action.as_str() {
            "github" => [vec![action.clone()], gh_reads::with_repo(rest)].concat(),
            _ => args.to_vec(),
        };
        return broker::forward(&value.to_string_lossy(), &args);
    }
    proc::catch_signals();
    match args.split_first() {
        Some((action, rest)) if action == "github" => github(rest),
        Some((action, [repo, n])) if action == "pr" => pr(repo, n),
        Some((action, [repo, sub, rest @ ..])) if action == "git" => git(repo, sub, rest),
        _ => Err(refuse(USAGE)),
    }
}

/// gh with the arguments gh_reads::gh_args makes of args, for the config's repos, run with this
/// process's gh login.
fn github(args: &[String]) -> Result<()> {
    let argv = gh_reads::gh_args(args, &configured()?)?;
    let status = Command::new("gh")
        .args(argv)
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_REPO")
        .env_remove("GH_HOST")
        .stdin(Stdio::null())
        .status()
        .map_err(|e| die(format!("could not start gh: {e}")))?;
    exit_like(status)
}

/// The repos the config has a [repos] table for, the only ones ask-read reads.
fn configured() -> Result<Vec<String>> {
    Ok(config::table(&config::load()?.values, "repos")
        .keys()
        .cloned()
        .collect())
}

/// The clone of repo that reviews check out from, which must exist.
pub(crate) fn clone_of(repo: &str) -> Result<PathBuf> {
    let valid = repo.split_once('/').is_some_and(|(owner, name)| {
        [owner, name].iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    });
    let clone = config::repo_clone(repo);
    if !valid || !configured()?.iter().any(|r| r == repo) || !clone.join(".git").is_dir() {
        return Err(refuse(format!(
            "Whooper has no clone of {repo}: it keeps one only of each repo it reviews, the config's [repos]; read such a repo's PR with gh pr diff, or files with ask-read github repos/{repo}/contents/<path>?ref=<commit>"
        )));
    }
    Ok(clone)
}

pub(crate) fn git_in(clone: &std::path::Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(clone)
        .arg("--no-pager")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    command
}

/// Fetches PR n's head into the clone as refs/whooper/ask/pr-<n>, under the clone's flock as a review
/// fetches, checks it out read-only (ask_trees::checkout), and prints its commit, then the checkout's
/// folder. whooper clean deletes the ref, as it does every ref under refs/whooper/ that no running
/// review owns; the commit stays readable until git's gc drops it.
fn pr(repo: &str, n: &str) -> Result<()> {
    if n.is_empty() || n.len() > 9 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse(format!("{n} is not a PR number")));
    }
    let clone = clone_of(repo)?;
    let target = format!("refs/whooper/ask/pr-{n}");
    {
        let _held = crate::lock::wait_exclusive(&clone.join(".git"))?;
        let fetched = limited(
            git_in(&clone)
                .args(["fetch", "--quiet", "--no-write-fetch-head", "origin"])
                .arg(format!("+refs/pull/{n}/head:{target}")),
            "fetch",
            GIT_LIMIT,
        )?;
        if fetched != 0 {
            return Err(die(format!(
                "git fetch could not fetch {repo}#{n}'s head; see its error above"
            )));
        }
    }
    let head = git_in(&clone)
        .args(["rev-parse", &target])
        .stderr(Stdio::null())
        .output()?;
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
    println!("{sha}");
    // The commit, printed first, stays usable with git below should the checkout fail.
    let (tree, _) = crate::ask_trees::checkout(repo, &clone, &sha).map_err(|e| {
        die(format!(
            "{}; read its files with whooper ask-read git {repo} show {sha}:<path> instead",
            e.message.trim_start_matches("whooper-ask-read: ")
        ))
    })?;
    println!("{}", tree.display());
    Ok(())
}

/// git <sub> [args] in repo's clone, for sub one of GIT_READS, refusing GIT_REFUSED's options, -O, which
/// reads a file or for grep runs a program, and for grep -f, which reads patterns from a file. It holds
/// the clone's flock, as a review does from its fetch through its checkouts, since reading a file the
/// blob-less clone lacks fetches it.
fn git(repo: &str, sub: &str, args: &[String]) -> Result<()> {
    if !GIT_READS.contains(&sub) {
        return Err(refuse(format!(
            "git {sub} is not one of the read commands ask-read runs: {}",
            GIT_READS.join(", ")
        )));
    }
    for arg in args {
        let short = arg.strip_prefix('-').filter(|s| !s.starts_with('-'));
        let name = arg.split('=').next().unwrap_or(arg);
        let abbreviates =
            |o: &str| name.len() > 2 && o.starts_with(name) && !GIT_KEPT.contains(&name);
        let refused = GIT_REFUSED
            .iter()
            .any(|o| arg.starts_with(o) || abbreviates(o))
            || short
                .is_some_and(|s| s.starts_with('O') || (sub == "grep" && s.contains(['f', 'O'])))
            || (sub == "grep" && abbreviates("--file"));
        if refused {
            return Err(refuse(format!(
                "git {sub} {arg} could write a file, run a program, or read outside the clone, so ask-read refuses it"
            )));
        }
    }
    let clone = clone_of(repo)?;
    let _held = crate::lock::wait_exclusive(&clone.join(".git"))?;
    match limited(git_in(&clone).arg(sub).args(args), sub, GIT_LIMIT)? {
        0 => Ok(()),
        code => Err(Exit::new(code, "")),
    }
}

/// Runs git command, the git subcommand sub, which holds the clone's flock, and returns its exit code,
/// stopping it, with everything it started, once it passes limit, or once ask-read's caller is gone:
/// an agent's shell that gave up waiting for it may leave it running when the agent ends, holding the
/// flock with no one to read its output.
fn limited(command: &mut Command, sub: &str, limit: Duration) -> Result<i32> {
    let caller = unsafe { libc::getppid() };
    let mut child = proc::spawn(command)?;
    let ended = proc::wait_ticking(&mut child, Some(limit), false, &mut || {
        let parent = unsafe { libc::getppid() };
        if parent != caller || parent == 1 {
            proc::request_stop();
        }
    });
    match ended {
        proc::Ended::Exited(code) => Ok(code),
        proc::Ended::Stopped => Err(proc::stopped()),
        proc::Ended::TimedOut => Err(die(format!(
            "git {sub} ran over {} minutes, so ask-read stopped it, as reviews and asks wait while it holds Whooper's clone. The clone fetches each old file it lacks from GitHub one at a time, so a read of many old files' contents, such as log -S, -G, or -p, or blame, can take hours: limit it to a path and a few commits, or search a head's files with ask-read git <owner/repo> grep",
            limit.as_secs() / 60
        ))),
    }
}

/// Succeeds when status did, else fails with its exit code and no message, since the command printed
/// its own error.
fn exit_like(status: std::process::ExitStatus) -> Result<()> {
    proc::check()?;
    if status.success() {
        Ok(())
    } else {
        Err(Exit::new(proc::code(status), ""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_command_that_passes_its_time_limit_is_stopped_with_what_to_do_instead() {
        let started = std::time::Instant::now();
        let mut slow = Command::new("sleep");
        slow.arg("30");
        let e = limited(&mut slow, "log", Duration::from_millis(200)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(e.code, 1);
        assert!(
            e.message.starts_with("whooper-ask-read: git log ran over")
                && e.message.contains("so ask-read stopped it")
                && e.message.contains("limit it to a path and a few commits"),
            "{}",
            e.message
        );
        let mut quick = Command::new("sh");
        quick.args(["-c", "exit 3"]);
        assert_eq!(
            limited(&mut quick, "show", Duration::from_secs(30)).ok(),
            Some(3)
        );
    }
}
