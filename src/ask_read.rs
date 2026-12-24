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
//! - `git <owner/repo> <subcommand> [args]` runs one of git's read commands in that clone, with only
//!   the options GIT_READS lists for it, and no path outside the clone.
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
use eevee_os::signals;
use eevee_os::spawn::Spawn;

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask-read: {}", message.into()))
}

const USAGE: &str = "usage: whooper ask-read github <gh read>, such as pr view <n> -R <owner/repo>, or <endpoint> [--jq <expr>] [--paginate] [--slurp] [--include] [-f <key>=<value>]... for repos/<owner>/<repo>/..., whooper ask-read pr <owner/repo> <n>, which prints the head's commit and the folder its files are checked out in, or whooper ask-read git <owner/repo> <log|show|diff|grep|ls-tree|blame|merge-base|rev-parse> [args]";

/// What an option of a git read takes after its name, which must be what git takes: were git to take
/// the next argument as the value of an option listed here as taking none, checked would read that
/// argument as an option, and might take the one after it as its value, which git would then read
/// as an option of its own.
#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Nothing,
    /// A value, which git always takes: attached, as --name=value or -Xvalue, or else the next
    /// argument, even one that starts with '-'.
    Text,
    /// A whole number, taken as Text is.
    Number,
    /// An optional value, which git takes only attached, so the next argument is never it.
    Attached,
}

/// An option of a git read: its names, the long one first, and what it takes.
struct Opt(&'static [&'static str], Takes);

use Takes::{Attached, Nothing, Number, Text};

/// Diff options of log, show, and diff.
const DIFF: &[Opt] = &[
    Opt(&["--patch", "-p", "-u"], Nothing),
    Opt(&["--no-patch", "-s"], Nothing),
    Opt(&["--unified", "-U"], Attached),
    Opt(&["--function-context", "-W"], Nothing),
    Opt(&["--stat"], Attached),
    Opt(&["--shortstat"], Nothing),
    Opt(&["--numstat"], Nothing),
    Opt(&["--summary"], Nothing),
    Opt(&["--name-only"], Nothing),
    Opt(&["--name-status"], Nothing),
    Opt(&["--raw"], Nothing),
    Opt(&["--find-renames", "-M"], Attached),
    Opt(&["--find-copies", "-C"], Attached),
    Opt(&["--no-renames"], Nothing),
    Opt(&["--diff-filter"], Text),
    Opt(&["-S"], Text),
    Opt(&["-G"], Text),
    Opt(&["--pickaxe-regex"], Nothing),
    Opt(&["--pickaxe-all"], Nothing),
    Opt(&["--ignore-all-space", "-w"], Nothing),
    Opt(&["--ignore-space-change", "-b"], Nothing),
    Opt(&["--ignore-blank-lines"], Nothing),
    Opt(&["--word-diff"], Attached),
    Opt(&["--color-words"], Attached),
    Opt(&["--minimal"], Nothing),
    Opt(&["--patience"], Nothing),
    Opt(&["--histogram"], Nothing),
    Opt(&["--text", "-a"], Nothing),
    Opt(&["-R"], Nothing),
    Opt(&["--abbrev"], Attached),
    Opt(&["--color"], Attached),
    Opt(&["--no-color"], Nothing),
    Opt(&["--no-ext-diff"], Nothing),
    Opt(&["--no-textconv"], Nothing),
];

/// Options of log and show that pick and print commits.
const COMMITS: &[Opt] = &[
    Opt(&["--max-count", "-n"], Number),
    Opt(&["--skip"], Number),
    Opt(&["--since"], Text),
    Opt(&["--after"], Text),
    Opt(&["--until"], Text),
    Opt(&["--before"], Text),
    Opt(&["--author"], Text),
    Opt(&["--committer"], Text),
    Opt(&["--grep"], Text),
    Opt(&["--all-match"], Nothing),
    Opt(&["--invert-grep"], Nothing),
    Opt(&["--regexp-ignore-case", "-i"], Nothing),
    Opt(&["--extended-regexp", "-E"], Nothing),
    Opt(&["--fixed-strings", "-F"], Nothing),
    Opt(&["--oneline"], Nothing),
    Opt(&["--format"], Attached),
    Opt(&["--pretty"], Attached),
    Opt(&["--date"], Text),
    Opt(&["--abbrev-commit"], Nothing),
    Opt(&["--no-abbrev-commit"], Nothing),
    Opt(&["--decorate"], Attached),
    Opt(&["--no-decorate"], Nothing),
    Opt(&["--all"], Nothing),
    Opt(&["--first-parent"], Nothing),
    Opt(&["--no-merges"], Nothing),
    Opt(&["--merges"], Nothing),
    Opt(&["--reverse"], Nothing),
    Opt(&["--follow"], Nothing),
    Opt(&["--graph"], Nothing),
    Opt(&["--topo-order"], Nothing),
    Opt(&["--date-order"], Nothing),
    Opt(&["--full-history"], Nothing),
    Opt(&["--simplify-by-decoration"], Nothing),
    Opt(&["--left-right"], Nothing),
    Opt(&["--cc"], Nothing),
    Opt(&["-m"], Nothing),
];

/// A git command `git` runs, which only reads the repository, with the options it passes.
struct GitRead {
    name: &'static str,
    options: &'static [&'static [Opt]],
    /// Whether `-<n>` is an option, as log's -3, which is -n 3, and grep's, which is -C 3.
    counts: bool,
}

/// The git commands `git` runs and the options each passes, an allowlist of options that read the
/// clone, each with what git 2.56 takes after it. Every other option is refused: those that write a
/// file, run a program, or read outside the clone, such as --output, --ext-diff, --textconv,
/// --no-index, -O, grep's -f and --open-files-in-pager, and blame's -S, --contents, and
/// --ignore-revs-file, and any a newer git adds. An option a review needs gets added here.
const GIT_READS: [GitRead; 8] = [
    GitRead {
        name: "log",
        options: &[DIFF, COMMITS, &[Opt(&["-L"], Text)]],
        counts: true,
    },
    GitRead {
        name: "show",
        options: &[DIFF, COMMITS],
        counts: false,
    },
    GitRead {
        name: "diff",
        options: &[DIFF, &[Opt(&["--merge-base"], Nothing)]],
        counts: false,
    },
    GitRead {
        name: "grep",
        options: &[&[
            Opt(&["--line-number", "-n"], Nothing),
            Opt(&["--ignore-case", "-i"], Nothing),
            Opt(&["--word-regexp", "-w"], Nothing),
            Opt(&["--invert-match", "-v"], Nothing),
            Opt(&["--extended-regexp", "-E"], Nothing),
            Opt(&["--fixed-strings", "-F"], Nothing),
            Opt(&["--basic-regexp", "-G"], Nothing),
            Opt(&["--perl-regexp", "-P"], Nothing),
            Opt(&["-e"], Text),
            Opt(&["--and"], Nothing),
            Opt(&["--or"], Nothing),
            Opt(&["--not"], Nothing),
            Opt(&["--all-match"], Nothing),
            Opt(&["--files-with-matches", "-l"], Nothing),
            Opt(&["--name-only"], Nothing),
            Opt(&["--files-without-match", "-L"], Nothing),
            Opt(&["--count", "-c"], Nothing),
            Opt(&["--only-matching", "-o"], Nothing),
            Opt(&["--quiet", "-q"], Nothing),
            Opt(&["--max-count", "-m"], Number),
            Opt(&["--context", "-C"], Number),
            Opt(&["--before-context", "-B"], Number),
            Opt(&["--after-context", "-A"], Number),
            Opt(&["--show-function", "-p"], Nothing),
            Opt(&["--function-context", "-W"], Nothing),
            Opt(&["--text", "-a"], Nothing),
            Opt(&["-I"], Nothing),
            Opt(&["-h"], Nothing),
            Opt(&["-H"], Nothing),
            Opt(&["--full-name"], Nothing),
            Opt(&["--heading"], Nothing),
            Opt(&["--break"], Nothing),
            Opt(&["--column"], Nothing),
            Opt(&["--max-depth"], Number),
            Opt(&["--color"], Attached),
            Opt(&["--no-color"], Nothing),
        ]],
        counts: true,
    },
    GitRead {
        name: "ls-tree",
        options: &[&[
            Opt(&["-r"], Nothing),
            Opt(&["-d"], Nothing),
            Opt(&["-t"], Nothing),
            Opt(&["--long", "-l"], Nothing),
            Opt(&["--name-only"], Nothing),
            Opt(&["--name-status"], Nothing),
            Opt(&["--object-only"], Nothing),
            Opt(&["--full-name"], Nothing),
            Opt(&["--full-tree"], Nothing),
            Opt(&["--format"], Text),
            Opt(&["--abbrev"], Attached),
        ]],
        counts: false,
    },
    GitRead {
        name: "blame",
        options: &[&[
            Opt(&["-L"], Text),
            Opt(&["--ignore-rev"], Text),
            Opt(&["--show-email", "-e"], Nothing),
            Opt(&["--show-name", "-f"], Nothing),
            Opt(&["--show-number", "-n"], Nothing),
            Opt(&["--porcelain", "-p"], Nothing),
            Opt(&["--line-porcelain"], Nothing),
            Opt(&["-c"], Nothing),
            Opt(&["-t"], Nothing),
            Opt(&["-l"], Nothing),
            Opt(&["-s"], Nothing),
            Opt(&["-w"], Nothing),
            Opt(&["-b"], Nothing),
            Opt(&["-M"], Attached),
            Opt(&["-C"], Attached),
            Opt(&["--root"], Nothing),
            Opt(&["--minimal"], Nothing),
            Opt(&["--abbrev"], Attached),
            Opt(&["--date"], Text),
            Opt(&["--since"], Text),
            Opt(&["--first-parent"], Nothing),
            Opt(&["--reverse"], Nothing),
            Opt(&["--color-lines"], Nothing),
            Opt(&["--color-by-age"], Nothing),
        ]],
        counts: false,
    },
    GitRead {
        name: "merge-base",
        options: &[&[
            Opt(&["--all", "-a"], Nothing),
            Opt(&["--octopus"], Nothing),
            Opt(&["--independent"], Nothing),
            Opt(&["--is-ancestor"], Nothing),
            Opt(&["--fork-point"], Nothing),
        ]],
        counts: false,
    },
    GitRead {
        name: "rev-parse",
        options: &[&[
            Opt(&["--verify"], Nothing),
            Opt(&["--quiet", "-q"], Nothing),
            Opt(&["--short"], Attached),
            Opt(&["--abbrev-ref"], Attached),
            Opt(&["--symbolic"], Nothing),
            Opt(&["--symbolic-full-name"], Nothing),
        ]],
        counts: false,
    },
];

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
    signals::catch();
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
        .status_locked()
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
        let _held = crate::lock::clone_write(&clone.join(".git"))?;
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
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output)?;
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

/// git <sub> [args] in repo's clone, for sub one of GIT_READS, with only the options it passes
/// (checked). It holds the clone's flock shared with other reads (lock::clone_read), so it waits only
/// for a command that changes the clone, such as a review's fetch. Reading a file the blob-less clone
/// lacks fetches it: git writes each fetched pack to a file of its own and renames it into place, so
/// reads that fetch at once do not collide, and gc.auto=0 and maintenance.auto=false keep such a fetch
/// from starting a gc that repacks under the other reads.
fn git(repo: &str, sub: &str, args: &[String]) -> Result<()> {
    let Some(read) = GIT_READS.iter().find(|r| r.name == sub) else {
        return Err(refuse(format!(
            "git {sub} is not one of the read commands ask-read runs: {}",
            GIT_READS.map(|r| r.name).join(", ")
        )));
    };
    checked(read, args)?;
    let clone = clone_of(repo)?;
    let _held = crate::lock::clone_read(&clone.join(".git"))?;
    // git takes a unique start of a long option's name for the whole name; checked passes only whole
    // names, and this has git refuse the rest too.
    let mut command = git_in(&clone);
    command
        .env("GIT_TEST_DISALLOW_ABBREVIATED_OPTIONS", "1")
        .args(["-c", "gc.auto=0", "-c", "maintenance.auto=false"])
        .arg(sub)
        .args(args);
    match limited(&mut command, sub, GIT_LIMIT)? {
        0 => Ok(()),
        code => Err(Exit::new(code, "")),
    }
}

/// Refuses args unless each option is one read passes, named in full, with the value it takes, and
/// every other argument, a commit or a path, stays inside the clone (outside). Short options may come
/// together, as -nw, and a letter that takes a value takes the rest, as -U5 or -L10,20, as git reads
/// them. An argument that starts with '-' is an option until `--`, after which every argument is a
/// path. grep's first other argument, when no -e gave a pattern, is its pattern, any text.
fn checked(read: &GitRead, args: &[String]) -> Result<()> {
    let sub = read.name;
    let find = |name: &str| {
        read.options
            .iter()
            .flat_map(|group| group.iter())
            .find(|o| o.0.contains(&name))
    };
    let not_passed = |what: &str| {
        let all: Vec<String> = read
            .options
            .iter()
            .flat_map(|group| group.iter())
            .map(|o| o.0.join("/"))
            .collect();
        refuse(format!(
            "{what} is not an option ask-read passes to git {sub}, so ask-read refuses it; it passes only options that read the clone: {}{}",
            all.join(", "),
            if read.counts { ", -<n>" } else { "" }
        ))
    };
    let mut rest = args.iter();
    let mut options = true;
    let mut pattern = sub == "grep";
    while let Some(arg) = rest.next() {
        if options && arg == "--" {
            options = false;
            continue;
        }
        if !options || !arg.starts_with('-') {
            if std::mem::take(&mut pattern) {
                continue;
            }
            if outside(arg) {
                return Err(refuse(format!(
                    "git {sub} {arg} names a path outside the clone, which git would look for on disk, so ask-read refuses it: name a path in the repository, relative and with no .. part"
                )));
            }
            continue;
        }
        if read.counts && arg.len() > 1 && arg[1..].bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // Each option in arg, with its value when attached: one long option, or each short one of
        // a cluster up to the first that takes a value, which takes the rest.
        let given: Vec<(String, Option<&str>)> = if arg.starts_with("--") {
            match arg.split_once('=') {
                Some((name, value)) => vec![(name.to_string(), Some(value))],
                None => vec![(arg.clone(), None)],
            }
        } else {
            let mut given = vec![];
            for (i, letter) in arg.char_indices().skip(1) {
                let name = format!("-{letter}");
                if find(&name).is_some_and(|o| o.1 != Nothing) {
                    let attached = &arg[i + letter.len_utf8()..];
                    given.push((name, Some(attached).filter(|v| !v.is_empty())));
                    break;
                }
                given.push((name, None));
            }
            given
        };
        if given.is_empty() {
            return Err(not_passed(arg));
        }
        for (name, value) in given {
            if name == "-e" {
                pattern = false;
            }
            let what = if name == *arg || arg.starts_with("--") {
                name.clone()
            } else {
                format!("{name} in {arg}")
            };
            let Some(Opt(_, takes)) = find(&name) else {
                return Err(not_passed(&what));
            };
            let value = match (takes, value) {
                (Nothing, Some(_)) => {
                    return Err(refuse(format!("git {sub} {name} takes no value")));
                }
                (Nothing | Attached, _) => continue,
                (Text | Number, Some(value)) => value,
                (Text | Number, None) => rest
                    .next()
                    .ok_or_else(|| refuse(format!("git {sub} {name} needs a value")))?,
            };
            if *takes == Number && (value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(refuse(format!(
                    "git {sub} {name} takes a whole number, not {value}"
                )));
            }
        }
    }
    Ok(())
}

/// Whether git, given arg as a commit or a path, could look on disk outside the clone, and so say in
/// its error whether a file there exists: git show HEAD:/etc/hosts says "exists on disk, but not in
/// 'HEAD'", and git rev-parse /etc/hosts prints the path, but each fails otherwise. That is so for a
/// path that is absolute or has a `..` part, alone, after a `<commit>:` or `:<stage>:`, or after the
/// pathspec magic `:!`, `:^`, or `:/`, which git strips before it looks, as in :!/etc/hosts or
/// :/../x. :/<text>, the newest commit whose message matches text, looks for text inside the clone,
/// so it passes. git diff given such a path does worse: it compares the files themselves, as
/// --no-index does, so it would print any file.
fn outside(arg: &str) -> bool {
    let arg = [":/", ":!", ":^"]
        .iter()
        .find_map(|magic| arg.strip_prefix(magic))
        .unwrap_or(arg);
    arg.split(':')
        .any(|path| path.starts_with('/') || path.split('/').any(|part| part == ".."))
}

/// Runs git command, the git subcommand sub, which holds the clone's flock, and returns its exit code,
/// stopping it, with everything it started, once it passes limit, or once ask-read's caller is gone:
/// an agent's shell that gave up waiting for it may leave it running when the agent ends, holding the
/// flock with no one to read its output.
fn limited(command: &mut Command, sub: &str, limit: Duration) -> Result<i32> {
    let caller = unsafe { libc::getppid() };
    // In ask-read's own process group, so a harness that kills the group of a command it timed out
    // ends git too, rather than leave it holding the clone's flock with nothing to stop it.
    let mut child = command.spawn_locked()?;
    let tick = &mut || {
        let parent = unsafe { libc::getppid() };
        if parent != caller || parent == 1 {
            signals::catch().store(true, std::sync::atomic::Ordering::SeqCst);
        }
    };
    let ended = proc::wait_ticking(&mut child, Some(limit), tick);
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
        // Well under the sleep's 30 s, so the limit stopped it, with room for a loaded machine.
        assert!(started.elapsed() < Duration::from_secs(25));
        assert_eq!(e.code, 1);
        assert!(
            e.message.starts_with("whooper-ask-read: git log ran over")
                && e.message.contains("so ask-read stopped it")
                && e.message.contains("limit it to a path and a few commits"),
            "{}",
            e.message
        );
        // git stays in ask-read's process group, so a harness's SIGKILL of the group ends it too,
        // and a stop at the limit still ends what it started. On a loaded machine the shell may not
        // reach its sleep before a short limit, so the limit grows until it does.
        let dir = tempfile::tempdir().unwrap();
        let (group, inner) = (dir.path().join("group"), dir.path().join("inner"));
        let mut limit = Duration::from_millis(500);
        let sleeping = loop {
            let _ = std::fs::remove_file(&group);
            let _ = std::fs::remove_file(&inner);
            let mut nested = Command::new("sh");
            nested.arg("-c").arg(format!(
                "ps -o pgid= -p $$ > '{g}.tmp' && mv '{g}.tmp' '{g}'; sleep 300 & echo $! > '{i}.tmp' && mv '{i}.tmp' '{i}'; wait",
                g = group.display(),
                i = inner.display()
            ));
            assert!(limited(&mut nested, "log", limit).is_err());
            if let (Ok(group), Ok(inner)) = (
                std::fs::read_to_string(&group),
                std::fs::read_to_string(&inner),
            ) {
                let pgid = group.trim().parse::<i32>().unwrap();
                assert_eq!(pgid, unsafe { libc::getpgrp() });
                break inner.trim().parse::<i32>().unwrap();
            }
            assert!(
                limit < Duration::from_secs(20),
                "the shell never reached its sleep"
            );
            limit *= 2;
        };
        // The stop ends the sleep; a loaded machine may take a while to reap it.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while unsafe { libc::kill(sleeping, 0) } == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_ne!(
            unsafe { libc::kill(sleeping, 0) },
            0,
            "the sleep git started still runs: {}",
            String::from_utf8_lossy(
                &Command::new("ps")
                    .args([
                        "-o",
                        "pid,ppid,pgid,stat,command",
                        "-p",
                        &sleeping.to_string()
                    ])
                    .output_locked()
                    .unwrap()
                    .stdout
            )
        );
        let mut quick = Command::new("sh");
        quick.args(["-c", "exit 3"]);
        assert_eq!(
            limited(&mut quick, "show", Duration::from_secs(30)).ok(),
            Some(3)
        );
    }
}
