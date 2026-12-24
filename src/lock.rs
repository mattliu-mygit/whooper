//! Whooper's locks besides the run lock, the round's lock, and each PR's review lock, which
//! eevee-os's run lock makes and takes over (eevee_os::run_lock, src/round.rs and src/review.rs):
//! reading those locks (pid_in, holder, reading), flocks on folders and a clone's .git (try_exclusive,
//! wait_exclusive, clone_read, clone_write), and slots that let a few commands at a time do a step,
//! such as reviews running language servers (wait_slot). Each flock is std's File::lock on the folder
//! or file, which goes with the value or the process.

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::fsx;
use eevee_os::spawn::Spawn;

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
            .output_locked()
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

    /// The command line of process pid, while it lives.
    pub fn line(&self, pid: i64) -> Option<&str> {
        self.0.get(&pid).map(String::as_str)
    }

    /// Whether ps named no process, as when it failed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether process pid runs the Whooper command named, such as whooper-round, by its command
    /// line: bin/whooper round (program).
    pub fn runs(&self, pid: i64, command: &str) -> bool {
        self.0
            .get(&pid)
            .is_some_and(|line| eevee_os::run_lock::runs_program(line, &program(command)))
    }

    /// Processes as if ps listed these lines.
    #[cfg(test)]
    pub fn listing(lines: &[(i64, &str)]) -> Processes {
        Processes(lines.iter().map(|(p, c)| (*p, c.to_string())).collect())
    }

    /// Whether ps listed pid, which it does for every live process when it runs at all.
    pub fn listed(&self, pid: i64) -> bool {
        self.0.contains_key(&pid)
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

/// The words a command line holds for the Whooper command named, such as `whooper review` for
/// whooper-review, as eevee_os::run_lock::runs_program matches them: bin/whooper reviews, which the
/// page runs often, is not whooper-review, so a stale lock whose process ID it reuses stays stale.
pub fn program(command: &str) -> String {
    command.replacen('-', " ", 1)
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

/// An exclusive or shared flock on a folder or file, held while the value lives.
pub struct Flock(#[allow(dead_code)] File);

/// A flock on path, a folder or a file, without waiting: Ok(None) while another holder's flock
/// keeps it from being taken.
fn try_flock(path: &Path, shared: bool) -> std::io::Result<Option<Flock>> {
    let file = File::open(path)?;
    let taken = match shared {
        true => file.try_lock_shared(),
        false => file.try_lock(),
    };
    match taken {
        Ok(()) => Ok(Some(Flock(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Holds an exclusive flock on folder while it lives, for code that reads a file in folder and writes
/// it back: of two such writers at once, in any of Whooper's processes, the second waits for the first
/// and then reads what it wrote. The lock adds no file to the folder and ends with the value or the
/// process.
pub fn folder(folder: &Path) -> std::io::Result<Flock> {
    let file = File::open(folder)?;
    file.lock()?;
    Ok(Flock(file))
}

/// Holds a shared flock on <state>/locks for reading run.lock and round.lock, so a lock read under it
/// has its pid, or lost it to a process killed while making it, which is stale. It waits at most 2
/// seconds, as making a lock takes milliseconds and one stopped meanwhile holds the flock until it
/// goes on, then reads without it. Without the folder it reads at once.
pub fn reading(state: &Path) -> Option<Flock> {
    let locks = state.join("locks");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match try_flock(&locks, true) {
            Ok(Some(held)) => return Some(held),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) | Err(_) => return None,
        }
    }
}

/// Waits for an exclusive flock on folder, looking again every 50 ms, so a stop ends the wait; the
/// flock goes with the process, so a sync killed while it holds one leaves no stale lock.
pub fn wait_exclusive(folder: &Path) -> fsx::Result<Flock> {
    loop {
        if let Some(held) = try_flock(folder, false)? {
            return Ok(held);
        }
        crate::proc::check()?;
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// wait_exclusive for up to limit: None once limit passes, a signal asks this command to stop, or the
/// flock fails, for cleanup that must end even while another process keeps the folder.
pub fn wait_exclusive_for(folder: &Path, limit: Duration) -> Option<Flock> {
    let deadline = Instant::now() + limit;
    loop {
        match try_flock(folder, false) {
            Ok(Some(held)) => return Some(held),
            Ok(None) if !crate::proc::stopping() && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Ok(None) | Err(_) => return None,
        }
    }
}

/// An exclusive flock on folder when no other process holds one, else None, without waiting.
pub fn try_exclusive(folder: &Path) -> std::io::Result<Option<Flock>> {
    try_flock(folder, false)
}

/// The file in a clone's .git folder whose shared flock each command waiting to change the clone holds
/// (clone_write), so reads that come meanwhile wait for it (clone_read).
const WRITERS: &str = "whooper-writers";

/// A shared flock on git_dir, a clone's .git folder, for a command that only reads the clone, such as
/// whooper ask-read git; other reads hold it at the same moment. While a command waits to change the
/// clone (clone_write), a new read waits until that change is done, so a stream of reads cannot keep a
/// review's fetch or cleanup waiting; reads that already hold the flock go on, each for seconds. It
/// looks every 50 ms, so a stop ends the wait; the flock goes with the process.
pub fn clone_read(git_dir: &Path) -> fsx::Result<Flock> {
    let writers = File::options()
        .create(true)
        .append(true)
        .open(git_dir.join(WRITERS))?;
    loop {
        // A writer that waits holds a shared flock on WRITERS, so an exclusive one fails meanwhile.
        if writers.try_lock().is_ok() {
            writers.unlock()?;
            if let Some(held) = try_flock(git_dir, true)? {
                return Ok(held);
            }
        }
        crate::proc::check()?;
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// An exclusive flock on git_dir, a clone's .git folder, for a command that changes the clone, such as
/// a review's fetch, checkouts, and cleanup; it waits for every read and change that holds the flock,
/// and new reads wait for it (clone_read). It waits as wait_exclusive does.
pub fn clone_write(git_dir: &Path) -> fsx::Result<Flock> {
    let _waiting = waiting_writer(git_dir)?;
    wait_exclusive(git_dir)
}

/// clone_write for up to limit, as wait_exclusive_for waits: None once limit passes, a signal asks this
/// command to stop, or the flock fails.
pub fn clone_write_for(git_dir: &Path, limit: Duration) -> Option<Flock> {
    let _waiting = waiting_writer(git_dir).ok()?;
    wait_exclusive_for(git_dir, limit)
}

/// The shared flock on a clone's WRITERS file that a command holds while it waits to change the
/// clone, made when missing.
fn waiting_writer(git_dir: &Path) -> std::io::Result<Flock> {
    let file = File::options()
        .create(true)
        .append(true)
        .open(git_dir.join(WRITERS))?;
    file.lock_shared()?;
    Ok(Flock(file))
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
            let file = File::options().create(true).append(true).open(&path)?;
            if file.try_lock().is_ok() {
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
    fn a_command_line_names_a_command_only_as_the_subcommand_of_whooper() {
        let runs = |line: &str, command: &str| Processes::listing(&[(7, line)]).runs(7, command);
        for line in [
            "/Users/x/whooper/bin/whooper review --item a.json",
            "/Users/x/My Repo/bin/whooper review",
            "whooper review",
        ] {
            assert!(runs(line, "whooper-review"), "{line}");
        }
        for line in [
            "/Users/x/whooper/bin/whooper reviews --since 2031-07-27T00:00:00Z",
            "/Users/x/whooper/bin/whooper-review a.json",
            "/Users/x/whooper/bin/whooper round",
            "vim /Users/x/notes/whooper-review.md",
        ] {
            assert!(!runs(line, "whooper-review"), "{line}");
        }
        assert!(runs("/x/bin/whooper run", "whooper-run"));
        assert!(!runs("/x/bin/whooper round", "whooper-run"));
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
    fn reads_of_a_clone_hold_its_lock_at_once_and_a_write_waits_for_them() {
        let git = tempfile::tempdir().unwrap();
        let first = clone_read(git.path()).unwrap();
        let second = clone_read(git.path()).unwrap();
        assert!(clone_write_for(git.path(), Duration::from_millis(200)).is_none());
        drop((first, second));
        assert!(clone_write_for(git.path(), Duration::from_millis(200)).is_some());
    }

    #[test]
    fn a_read_that_comes_while_a_write_waits_goes_after_the_write() {
        let git = tempfile::tempdir().unwrap();
        let reading = clone_read(git.path()).unwrap();
        let (sender, order) = std::sync::mpsc::channel();
        let (folder, writes) = (git.path().to_path_buf(), sender.clone());
        let writer = std::thread::spawn(move || {
            let held = clone_write(&folder).unwrap();
            let _ = writes.send("write");
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        // The write now waits for the first read.
        std::thread::sleep(Duration::from_millis(200));
        let folder = git.path().to_path_buf();
        let reader = std::thread::spawn(move || {
            let _held = clone_read(&folder).unwrap();
            let _ = sender.send("read");
        });
        assert!(order.recv_timeout(Duration::from_millis(300)).is_err());
        drop(reading);
        assert_eq!(order.recv_timeout(Duration::from_secs(5)), Ok("write"));
        assert_eq!(order.recv_timeout(Duration::from_secs(5)), Ok("read"));
        writer.join().unwrap();
        reader.join().unwrap();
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
