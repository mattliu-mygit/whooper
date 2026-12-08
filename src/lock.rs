//! Whooper's locks: run.lock and round.lock in the state folder, and one lock a PR under locks/, each a
//! folder holding the process ID of the command that holds it. mkdir is atomic, so of two commands
//! started at once only one gets the lock. A lock whose process is gone, or now runs another program,
//! is stale, and the next command takes it over. Commands hold an exclusive flock on <state>/locks
//! while they make a lock or take one over, so no command reads a lock another is still making. Slots
//! (wait_slot) let a few commands at a time do a step, such as reviews running language servers.

use std::collections::HashMap;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::fsx;

/// The command lines of live processes, as ps prints them, read with one ps call for every process ID
/// a command checks, so whooper status starts ps twice rather than once a lock.
pub struct Processes(HashMap<i64, String>);

impl Processes {
    /// The processes pids names that are live. A process ID no process can have, such as 0, a negative
    /// one, or one above macOS's PID_MAX from a damaged pid file, names none and is left out, since ps
    /// fails the whole call for a process ID it refuses.
    pub fn of(pids: impl IntoIterator<Item = i64>) -> Processes {
        const PID_MAX: i64 = if cfg!(target_os = "macos") {
            99_999
        } else {
            i32::MAX as i64
        };
        let mut list: Vec<i64> = pids
            .into_iter()
            .filter(|&p| p > 0 && p <= PID_MAX)
            .collect();
        list.sort_unstable();
        list.dedup();
        if list.is_empty() {
            return Processes(HashMap::new());
        }
        let joined: Vec<String> = list.iter().map(i64::to_string).collect();
        // ps exits 1 when one of the processes is gone, and still prints the others.
        let Ok(out) = Command::new("/bin/ps")
            .args(["-o", "pid=,command=", "-p", &joined.join(",")])
            .output()
        else {
            return Processes(HashMap::new());
        };
        Processes(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| {
                    let (pid, command) = line.trim_start().split_once(' ')?;
                    Some((pid.parse().ok()?, command.trim_start().to_string()))
                })
                .collect(),
        )
    }

    /// Whether process pid runs the Whooper command named, such as whooper-round, by its command
    /// line: bin/whooper-round, or bin/whooper round. Both spellings count, so a lock taken by a copy
    /// of Whooper from before its commands became subcommands still counts while that copy runs.
    pub fn runs(&self, pid: i64, command: &str) -> bool {
        self.0.get(&pid).is_some_and(|line| names(line, command))
    }

    /// Whether process pid runs program, by the file name of its command line's first word, such as
    /// devin for /opt/homebrew/bin/devin acp.
    pub fn runs_program(&self, pid: i64, program: &str) -> bool {
        self.0.get(&pid).is_some_and(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|word| word.rsplit('/').next() == Some(program))
        })
    }
}

/// Whether process pid runs the Whooper command named (see Processes::runs).
pub fn runs(pid: i64, command: &str) -> bool {
    Processes::of([pid]).runs(pid, command)
}

/// Whether a command line runs command, such as whooper-review: a word whose file name is the whole
/// command, or one whose file name is the program, whooper, followed by the subcommand as a whole word.
/// bin/whooper reviews, which the page runs often, is not whooper-review, so a stale lock whose process
/// ID it reuses stays stale.
fn names(line: &str, command: &str) -> bool {
    let (program, sub) = command.split_once('-').unwrap_or((command, ""));
    let words: Vec<&str> = line.split_whitespace().collect();
    words.iter().enumerate().any(|(i, word)| {
        let name = word.rsplit('/').next().unwrap_or(word);
        name == command || (name == program && words.get(i + 1) == Some(&sub))
    })
}

/// The process ID in a lock's pid file, or None while it has none.
pub fn pid_in(lock: &Path) -> Option<i64> {
    fs::read_to_string(lock.join("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The process that holds lock, when it is live and runs command; None for a stale lock or none.
pub fn holder(lock: &Path, command: &str) -> Option<i64> {
    pid_in(lock).filter(|&pid| runs(pid, command))
}

/// An exclusive or shared flock on a folder, held while the value lives.
pub struct Flock(#[allow(dead_code)] fs::File);

fn flock(folder: &Path, operation: i32) -> std::io::Result<Flock> {
    let file = fs::File::open(folder)?;
    if unsafe { libc::flock(file.as_raw_fd(), operation) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Flock(file))
}

/// The outcome of take.
pub enum Taken {
    Mine,
    HeldBy(i64),
}

/// Takes the lock folder for this process, writing its pid with fill's other files first, under the
/// flock on <state>/locks: a lock held by a live process running command refuses with that process's
/// ID, and a stale one is taken over. fill writes the lock's other files before the pid, so a lock
/// whose pid names a process has all of its files.
pub fn take(
    state: &Path,
    lock: &Path,
    command: &str,
    fill: impl Fn(&Path) -> std::io::Result<()>,
) -> fsx::Result<Taken> {
    let locks = state.join("locks");
    fs::create_dir_all(&locks)?;
    let _guard = flock(&locks, libc::LOCK_EX)?;
    let attempt = || -> std::io::Result<bool> {
        match fs::create_dir(lock) {
            Ok(()) => {
                fill(lock)?;
                fsx::write_file(
                    &lock.join("pid"),
                    &format!("{}\n", std::process::id()),
                    false,
                )?;
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    };
    if attempt()? {
        return Ok(Taken::Mine);
    }
    if let Some(pid) = holder(lock, command) {
        return Ok(Taken::HeldBy(pid));
    }
    let _ = fs::remove_dir_all(lock);
    if attempt()? {
        return Ok(Taken::Mine);
    }
    Err(fsx::Exit::new(
        1,
        format!("{command}: could not take over {}", lock.display()),
    ))
}

/// Removes lock when this process holds it.
pub fn release(lock: &Path) {
    if pid_in(lock) == Some(std::process::id() as i64) {
        let _ = fs::remove_dir_all(lock);
    }
}

/// Holds a shared flock on <state>/locks for reading run.lock and round.lock, so a lock read under it
/// has its pid, or lost it to a process killed while making it, which is stale. It waits at most 2
/// seconds, as making a lock takes milliseconds and one stopped meanwhile holds the flock until it
/// goes on, then reads without it. Without the folder it reads at once.
pub fn reading(state: &Path) -> Option<Flock> {
    let locks = state.join("locks");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match flock(&locks, libc::LOCK_SH | libc::LOCK_NB) {
            Ok(held) => return Some(held),
            Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(_) => return None,
        }
    }
}

/// Waits for an exclusive flock on folder, looking again every 50 ms, so a stop ends the wait; the
/// flock goes with the process, so a sync killed while it holds one leaves no stale lock.
pub fn wait_exclusive(folder: &Path) -> fsx::Result<Flock> {
    loop {
        match flock(folder, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(held) => return Ok(held),
            Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => {
                crate::proc::check()?;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// wait_exclusive for up to limit: None once limit passes, a signal asks this command to stop, or the
/// flock fails, for cleanup that must end even while another process keeps the folder.
pub fn wait_exclusive_for(folder: &Path, limit: Duration) -> Option<Flock> {
    let deadline = Instant::now() + limit;
    loop {
        match flock(folder, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(held) => return Some(held),
            Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => {
                if crate::proc::stopping() || Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

/// An exclusive flock on folder when no other process holds one, else None, without waiting.
pub fn try_exclusive(folder: &Path) -> std::io::Result<Option<Flock>> {
    match flock(folder, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(held) => Ok(Some(held)),
        Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Waits for one of count slots named name, each an exclusive flock on the file <state>/locks/<name>.<n>,
/// looking again every 50 ms, so a stop, or cancel once set, ends the wait; the slot goes when the value
/// or the process does, so a review killed while it holds one leaves none taken.
pub fn wait_slot(
    state: &Path,
    name: &str,
    count: usize,
    cancel: &std::sync::atomic::AtomicBool,
) -> fsx::Result<Flock> {
    let locks = state.join("locks");
    fs::create_dir_all(&locks)?;
    loop {
        for n in 0..count {
            let path = locks.join(format!("{name}.{n}"));
            let file = fs::File::options().create(true).append(true).open(&path)?;
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Flock(file));
            }
        }
        crate::proc::check()?;
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::proc::stopped());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_names_a_command_only_as_whole_words() {
        for line in [
            "/Users/x/whooper/bin/whooper review --item a.json",
            "/Users/x/whooper/bin/whooper-review a.json",
            "/Users/x/My Repo/bin/whooper review",
            "whooper review",
        ] {
            assert!(names(line, "whooper-review"), "{line}");
        }
        for line in [
            "/Users/x/whooper/bin/whooper reviews --since 2031-07-27T00:00:00Z",
            "/Users/x/whooper/bin/whooper-reviews",
            "/Users/x/whooper/bin/whooper round",
            "vim /Users/x/notes/whooper-review.md",
        ] {
            assert!(!names(line, "whooper-review"), "{line}");
        }
        assert!(names("/x/bin/whooper run", "whooper-run"));
        assert!(!names("/x/bin/whooper round", "whooper-run"));
    }

    #[test]
    fn a_limited_wait_gives_up_while_another_process_holds_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let held = try_exclusive(folder.path()).unwrap().unwrap();
        let started = Instant::now();
        // flock is per open file, so this second open waits as another process's would.
        assert!(wait_exclusive_for(folder.path(), Duration::from_millis(200)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(200));
        drop(held);
        assert!(wait_exclusive_for(folder.path(), Duration::from_millis(200)).is_some());
    }

    #[test]
    fn a_slot_waits_while_every_one_is_taken() {
        let state = tempfile::tempdir().unwrap();
        let go_on = std::sync::atomic::AtomicBool::new(false);
        let first = wait_slot(state.path(), "steps", 2, &go_on).unwrap();
        let _second = wait_slot(state.path(), "steps", 2, &go_on).unwrap();
        let (sender, taken) = std::sync::mpsc::channel();
        let folder = state.path().to_path_buf();
        std::thread::spawn(move || {
            let slot = wait_slot(
                &folder,
                "steps",
                2,
                &std::sync::atomic::AtomicBool::new(false),
            );
            let _ = sender.send(slot.is_ok());
        });
        assert!(taken.recv_timeout(Duration::from_millis(300)).is_err());
        drop(first);
        assert_eq!(taken.recv_timeout(Duration::from_secs(5)), Ok(true));
    }
}
