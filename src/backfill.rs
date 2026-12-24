//! whooper backfill: fills in recent history's file contents in the repos' blob-less clones, and
//! keeps each clone under a size cap.
//!
//! Each clone in the cache is a partial clone made with --filter=blob:none (README.md): it holds every
//! commit and folder listing (tree), but a file's contents (blob) only once a command needs them, and
//! git then fetches each missing file from GitHub in a request of its own. A search through old file
//! contents, such as `git log -S`, reads every version of every file, so in example-org/widgets's clone one ran
//! for 8 minutes, and the same search took 1.7 s once the files were local (2026-12-03).
//!
//! A backfill fetches, BATCH at a time, every file version held by the commits of the last [cache]
//! history_days days of the default branch on GitHub, so a search bounded to that window with --since
//! reads only local files; older versions still come one at a time. example-org/widgets, from a fresh blob-less
//! clone of 212 MB on 2026-12-04: the last 30 days took the clone to 346 MB in 26 s, 90 days to 380 MB
//! in 35 s, 180 days to 397 MB in 49 s, 365 days to 403 MB in 52 s, and its whole history to 1.5 GB in
//! 143 s. Most of the first 30 days is the files of one commit; each day after adds well under 1 MB.
//!
//! The fetches run without the clone's flock, so reviews and asks never wait for a backfill: each
//! writes new pack files only, as git's own fetches of missing files do, which run without the flock
//! too. It changes no ref, writes no FETCH_HEAD, and starts no gc, the files the flock keeps two fetches
//! from colliding on. One backfill of a clone runs at a time, by a flock on .git/whooper-backfill.
//! Before it lists the missing files, it runs git's gc --auto under the flock, which packs the
//! thousands of one-file packs git's own fetches leave into one.
//!
//! The clone keeps every file content it fetched, whether a backfill, a checkout, or a read fetched it,
//! and git's gc never drops one, so without a cap it grows towards the repo's whole history and every
//! branch's files. Before it fetches, a backfill measures the clone, and above [cache] clone_gb it drops
//! every file content the clone fetched (drop_contents), down to its commits and trees, then fills the
//! window again. It fetches only while the clone takes at most 3/4 of the cap, so its own fetches seldom
//! take the clone over the cap and into another drop. One batch of large files still can: the backfill
//! then notes the size it left (OVER), and the next one drops and fetches nothing while the clone is no
//! bigger, and says to raise clone_gb or lower history_days, rather than drop and fetch the same files
//! every half hour. A clone that grew since, by reviews' and asks' fetches, drops as before.
//!
//! whooper run starts a backfill of every clone in the cache as it starts and every BACKFILL_EVERY
//! after (src/round.rs), and logs its lines; whooper backfill runs one now.

use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use crate::config::Whooper;
use crate::fsx::{self, Result};
use crate::{clean, lock, proc};

/// How many file versions one fetch asks GitHub for, as git backfill's default batch: a batch of
/// example-org/widgets's took about 20 s.
const BATCH: usize = 50_000;

/// How long each git command of a backfill may take, past which it counts the network as too slow and
/// stops; the next backfill goes on from there. A drop also waits this long at most for the clone's
/// flock, as a review's fetch or an ask's git read may hold it.
pub(crate) const GIT_LIMIT: Duration = Duration::from_secs(5 * 60);

/// How old a pack git left half-written (tmp_*) is, at least, for a drop to delete it: no fetch runs
/// that long.
const STALE_TMP: Duration = Duration::from_secs(3600);

/// The file in a clone's .git folder that holds the size in bytes a backfill's own fetches left it at,
/// above [cache] clone_gb, and the [cache] history_days it filled, so the next backfill leaves it
/// while both stand.
const OVER: &str = "whooper-backfill-over";

/// Whether clone, at size bytes, is no bigger than a backfill's own fetches of days' window left it
/// above the cap, give or take the 5% git's own files, such as gc's and the fetch's records, add;
/// while OVER is there. A shorter window, as the line advises, is another fill.
pub fn overshot(clone: &Path, size: u64, days: i64) -> bool {
    let text = fsx::read_text(&clone.join(".git").join(OVER)).unwrap_or_default();
    let mut words = text.split_whitespace().map(str::parse::<i64>);
    match (words.next(), words.next()) {
        (Some(Ok(left)), Some(Ok(filled))) => filled == days && size as i64 <= left + left / 20,
        _ => false,
    }
}

/// [cache] clone_gb in bytes.
pub fn clone_cap(whooper: &Whooper) -> u64 {
    (whooper.limits.clone_gb * 1024.0 * 1024.0 * 1024.0) as u64
}

/// whooper backfill [--quiet]: backfills each clone in the cache and prints a line for each, or with
/// quiet only for one where it fetched, dropped, or failed.
pub fn backfill(quiet: bool) -> Result<()> {
    let whooper = Whooper::load()?;
    let days = whooper.limits.history_days;
    let cap = clone_cap(&whooper);
    for clone in clean::clones() {
        proc::check()?;
        let name = fsx::name_of(&clone);
        if let Some(line) = backfill_clone(&clone, days, cap, whooper.limits.clone_gb)?
            .filter(|l| !quiet || !l.idle)
        {
            println!("{name}: {}", line.text);
        }
    }
    Ok(())
}

/// What a backfill of one clone says, and whether it did nothing worth logging.
struct Line {
    text: String,
    idle: bool,
}

fn git(clone: &Path) -> Command {
    crate::ask_read::git_in(clone)
}

/// Runs a git command within GIT_LIMIT with input from the file input, if any, and returns its output,
/// or why it failed: its error output's last fatal: or error: line, else its last line, or that it ran
/// over the limit.
fn run(
    command: &mut Command,
    input: Option<fs::File>,
) -> Result<std::result::Result<String, String>> {
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    command
        .stdin(input.map_or_else(Stdio::null, Stdio::from))
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = eevee_os::process::spawn_in_session(command)?;
    let ended = proc::wait(&mut child, Some(GIT_LIMIT));
    let read = |mut f: fs::File| {
        let mut text = String::new();
        let _ = f.rewind().and_then(|_| f.read_to_string(&mut text));
        text
    };
    Ok(match ended {
        proc::Ended::Exited(0) => Ok(read(out)),
        proc::Ended::Exited(_) => {
            let err = read(err);
            let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
            // git ends some errors with advice, such as "and the repository exists.".
            let why = lines
                .iter()
                .rev()
                .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
                .or(lines.last());
            Err(why.unwrap_or(&"git failed without saying why").to_string())
        }
        proc::Ended::TimedOut => Err(format!(
            "git ran over {} minutes, so the network is too slow now",
            GIT_LIMIT.as_secs() / 60
        )),
        proc::Ended::Stopped => return Err(proc::stopped()),
    })
}

/// A fetch from the clone's origin that changes no ref, writes no FETCH_HEAD, starts no gc, and fetches
/// no file contents beyond the objects it names, as git's own fetches of missing files run. With
/// only_named, it tells GitHub none of the commits it has, as those fetches do, which suits file
/// contents only: a fetch of a commit that way gets its whole history again, 110 MB for example-org/widgets.
fn fetch(clone: &Path, only_named: bool) -> Command {
    let mut command = crate::ask_read::git_in(clone);
    if only_named {
        command.args(["-c", "fetch.negotiationAlgorithm=noop"]);
    }
    command.args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--recurse-submodules=no",
        "--no-auto-gc",
        "--filter=blob:none",
    ]);
    command
}

/// Backfills clone, a partial clone or not, with the last days of its default branch and keeps it
/// under cap bytes ([cache] clone_gb = gb), and says what it did; None for a full clone, which holds
/// every file already, and for one another backfill is filling.
fn backfill_clone(clone: &Path, days: i64, cap: u64, gb: f64) -> Result<Option<Line>> {
    let partial = run(
        git(clone).args(["config", "--get", "remote.origin.promisor"]),
        None,
    )?;
    if partial.ok().is_none_or(|v| v.trim() != "true") {
        return Ok(None);
    }
    let held = clone.join(".git/whooper-backfill");
    if !held.exists() {
        fs::write(&held, "")?;
    }
    let Some(_held) = lock::try_exclusive(&held)? else {
        return Ok(None);
    };
    // git's own gc --auto, in the foreground and under the clone's flock, as a review's fetch would start
    // it: git fetches each file a read lacks into a pack of its own, and with thousands of packs every
    // lookup of a missing file reads the pack folder again. example-org/widgets's clone had 3,650 packs after
    // one log -S, and listing the year's missing files took over 5 minutes; after gc's 16 s, 6 s.
    if let Some(_flock) = lock::clone_write_for(&clone.join(".git"), GIT_LIMIT) {
        let _ = run(
            git(clone).args(["-c", "gc.autoDetach=false", "gc", "--auto", "--quiet"]),
            None,
        )?;
    }
    proc::check()?;
    let shown_cap = format!("[cache] clone_gb = {}", fsx::number(gb));
    let mut said = vec![];
    let mut size = clean::disk_usage(clone);
    let over = clone.join(".git").join(OVER);
    if size > cap && overshot(clone, size, days) {
        return Ok(Some(Line {
            text: format!(
                "its last backfill's own fetches took it over {shown_cap}, so it drops and fetches nothing: raise [cache] clone_gb or lower [cache] history_days; the clone takes {}",
                clean::size(size)
            ),
            idle: true,
        }));
    }
    let _ = fs::remove_file(&over);
    if size > cap {
        let before = size;
        if !drop_contents(clone)? {
            return Ok(Some(Line {
                text: format!(
                    "the clone takes {}, above {shown_cap}, but another command held it for {} minutes, so the next backfill drops its file contents",
                    clean::size(before),
                    GIT_LIMIT.as_secs() / 60
                ),
                idle: false,
            }));
        }
        size = clean::disk_usage(clone);
        said.push(format!(
            "the clone took {}, above {shown_cap}, so dropped the file contents it fetched, down to {}",
            clean::size(before),
            clean::size(size)
        ));
        if size > cap {
            // A cap below the clone's commits and trees makes every backfill drop again, each holding the
            // clone for seconds; the line says to raise it.
            said.push(format!(
                "its commits and trees alone take more than {shown_cap}, so raise it"
            ));
        }
    }
    let dropped = !said.is_empty();
    let (text, idle) = if days == 0 {
        (
            "[cache] history_days is 0, so it fills in no history".to_string(),
            true,
        )
    } else {
        fill(clone, days, cap, &shown_cap)?
    };
    said.push(text);
    let after = clean::disk_usage(clone);
    // Only when the fill itself crossed the cap: a clone whose commits and trees alone exceed it
    // was told above to raise it, and lowering history_days can't help.
    if size <= cap && after > cap {
        fs::write(&over, format!("{after} {days}"))?;
        said.push(format!(
            "its own fetches took it over {shown_cap}, so the next backfill leaves it: raise [cache] clone_gb or lower [cache] history_days"
        ));
    }
    Ok(Some(Line {
        text: format!(
            "{}; the clone takes {}, {shown_cap}",
            said.join("; "),
            clean::size(clean::disk_usage(clone))
        ),
        idle: idle && !dropped,
    }))
}

/// Fetches the file versions the commits of the last days of origin's default branch hold that clone
/// lacks, BATCH at a time, while the clone takes at most 3/4 of cap. Returns what it did or why it
/// stopped, since the next backfill goes on from there, and whether that was nothing: the clone lacked
/// none of them.
fn fill(clone: &Path, days: i64, cap: u64, shown_cap: &str) -> Result<(String, bool)> {
    let started = Instant::now();
    let head = match run(git(clone).args(["ls-remote", "origin", "HEAD"]), None)? {
        Ok(out) => out
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string(),
        Err(why) => {
            return Ok((
                format!("couldn't reach origin, so fetched nothing: {why}"),
                false,
            ));
        }
    };
    if head.is_empty() {
        return Ok((
            "origin names no default branch, so fetched nothing".into(),
            false,
        ));
    }
    // Without GIT_NO_LAZY_FETCH, git would fetch a missing commit itself, telling GitHub nothing it has.
    let known = run(
        git(clone).env("GIT_NO_LAZY_FETCH", "1").args([
            "cat-file",
            "-e",
            &format!("{head}^{{commit}}"),
        ]),
        None,
    )?;
    if known.is_err()
        && let Err(why) = run(fetch(clone, false).args(["origin", &head]), None)?
    {
        return Ok((
            format!("couldn't fetch the default branch, so fetched nothing: {why}"),
            false,
        ));
    }
    let listed = run(
        git(clone).args([
            "rev-list",
            "--objects",
            "--missing=print-info",
            &format!("--since={days}.days"),
            &head,
        ]),
        None,
    )?;
    // Each missing object as ?<oid> path=<path> type=blob, sorted by path, so a batch holds the versions
    // of a file together and GitHub stores each as a change to the one before, as git backfill groups
    // them: in the order git lists them example-org/widgets's 365 days took 465 MB in 85 s, by path
    // 403 MB in 52 s.
    let missing: Vec<String> = match listed {
        Ok(out) => {
            let mut missing: Vec<(&str, &str)> = out
                .lines()
                .filter_map(|l| l.strip_prefix('?'))
                .map(|l| l.split_once(' ').unwrap_or((l, "")))
                .collect();
            missing.sort_by_key(|&(_, info)| info);
            missing
                .into_iter()
                .map(|(oid, _)| oid.to_string())
                .collect()
        }
        Err(why) => {
            return Ok((format!("couldn't list the history's files: {why}"), false));
        }
    };
    let window = format!("the last {days} days of the default branch");
    if missing.is_empty() {
        return Ok((format!("{window} hold no file version it lacks"), true));
    }
    let mut fetched = 0;
    for (n, batch) in missing.chunks(BATCH).enumerate() {
        if clean::disk_usage(clone) > cap / 4 * 3 {
            return Ok((
                format!(
                    "fetched {fetched} of the {} file versions {window} hold that it lacked, and stopped at 3/4 of {shown_cap}",
                    missing.len()
                ),
                false,
            ));
        }
        let mut list = tempfile::tempfile()?;
        use std::io::Write;
        for oid in batch {
            writeln!(list, "{oid}")?;
        }
        list.rewind()?;
        if let Err(why) = run(fetch(clone, true).args(["--stdin", "origin"]), Some(list))? {
            return Ok((
                format!(
                    "fetched {fetched} of the {} file versions {window} hold that it lacked, in {n} of {} batches, and stopped: {why}",
                    missing.len(),
                    missing.len().div_ceil(BATCH)
                ),
                false,
            ));
        }
        fetched += batch.len();
    }
    Ok((
        format!(
            "fetched the {fetched} file versions {window} hold that it lacked, in {}, {} s",
            fsx::plural(missing.len().div_ceil(BATCH), "batch", "batches"),
            started.elapsed().as_secs()
        ),
        false,
    ))
}

/// Drops every file content clone fetched from its origin, which git fetches again when a command needs
/// it, and keeps its commits and trees, refs, worktrees, and every object made locally, such as a
/// commit an agent made in a worktree. Returns false when another command held the clone's flock for
/// GIT_LIMIT, as a drop holds it: reviews and asks fetch under it.
///
/// git repack keeps every object of the packs it fetched from a promisor remote (the .promisor packs)
/// whatever its --filter, so this repacks them by hand: it writes one promisor pack of the commits and
/// trees that the refs, the worktrees' HEADs, and the reflogs reach, then deletes the promisor packs
/// that were there before, which held the file contents too. Objects made locally are in no promisor
/// pack, so they stay. A command reading the clone meanwhile keeps the packs it opened, and fetches a
/// file it then lacks. example-org/widgets's 1.6 GB clone took 8 s, down to 210 MB (2026-12-04).
pub fn drop_contents(clone: &Path) -> Result<bool> {
    let Some(_flock) = lock::clone_write_for(&clone.join(".git"), GIT_LIMIT) else {
        proc::check()?;
        return Ok(false);
    };
    let packs = clone.join(".git/objects/pack");
    // The packs to delete, listed before the new one is written, so a pack fetched meanwhile stays.
    let old: Vec<PathBuf> = fsx::entries(&packs)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "promisor"))
        .map(|p| p.with_extension(""))
        .filter(|base| !base.with_extension("keep").exists())
        .collect();
    let written = run(
        git(clone)
            .args([
                "pack-objects",
                "-q",
                "--revs",
                "--all",
                "--reflog",
                "--filter=blob:none",
                "--delta-base-offset",
            ])
            .arg(packs.join("pack")),
        None,
    )?;
    let hash = match written {
        Ok(out) => out.trim().to_string(),
        Err(why) => crate::fail!("whooper-backfill: git pack-objects failed: {why}"),
    };
    fs::write(packs.join(format!("pack-{hash}.promisor")), "")?;
    // The multi-pack index names the packs about to go; git reads the packs themselves without it.
    for file in fsx::entries(&packs) {
        if fsx::name_of(&file).starts_with("multi-pack-index") {
            let _ = fs::remove_file(file);
        }
    }
    let kept = packs.join(format!("pack-{hash}"));
    for base in old.iter().filter(|b| **b != kept) {
        // The index first, which is how git finds a pack.
        for extension in ["idx", "pack", "rev", "bitmap", "mtimes", "promisor"] {
            let _ = fs::remove_file(base.with_extension(extension));
        }
    }
    let now = SystemTime::now();
    for file in fsx::entries(&packs) {
        let stale = fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > STALE_TMP);
        if fsx::name_of(&file).starts_with("tmp_") && stale {
            let _ = fs::remove_file(file);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_command_that_fails_says_its_last_line_of_error_output() {
        let mut failing = Command::new("sh");
        failing.args([
            "-c",
            "echo first >&2; echo 'fatal: the reason' >&2; echo 'and advice.' >&2; exit 1",
        ]);
        assert_eq!(
            run(&mut failing, None).unwrap(),
            Err("fatal: the reason".into())
        );
        let mut echo = Command::new("cat");
        let mut input = tempfile::tempfile().unwrap();
        use std::io::Write;
        writeln!(input, "abc").unwrap();
        input.rewind().unwrap();
        assert_eq!(run(&mut echo, Some(input)).unwrap(), Ok("abc\n".into()));
    }
}
