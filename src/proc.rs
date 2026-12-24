//! Process control: the stop flag that INT, TERM, and HUP set, children started in sessions of their
//! own, time limits, and stopping a child's whole process tree.
//!
//! Every program Whooper starts runs in a session of its own, so it and everything it starts form one
//! process group, and none of it reads the terminal. When the program ends, passes its time limit, or
//! the command that started it stops, its tree is stopped (stop_tree): a TERM to its group, then, 4
//! seconds later, a SIGKILL to whatever is left of it and of every group below it, so no part of a
//! review, such as a server a probe started, keeps running.

use eevee_os::spawn::Spawn;
use std::collections::BTreeSet;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const SIGNALS: [i32; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Turns INT, TERM, and HUP into the stop flag, so every wait wakes up and the command cleans up in
/// its normal control flow (eevee_os::signals, which every product shares). It unblocks them too,
/// as whooper run blocks them across the exec that restarts it in place (signals::blocked).
pub fn catch_signals() {
    eevee_os::signals::catch();
}

/// Sets the stop flag, as INT, TERM, or HUP does, for a command that finds by itself that it should
/// stop, such as an ask-read whose caller is gone.
pub fn request_stop() {
    eevee_os::signals::catch().store(true, Ordering::SeqCst);
}

/// Whether a signal asked this command to stop.
pub fn stopping() -> bool {
    eevee_os::signals::stopping()
}

/// Ignores INT, TERM, and HUP from now on, for cleanup that must not be cut short, such as removing a
/// lock. The stop flag stays set.
pub fn ignore_signals() {
    for signal in SIGNALS {
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
}

/// The error a command returns when a signal stopped it: exit code 130, as a shell's.
pub fn stopped() -> crate::fsx::Exit {
    crate::fsx::Exit::new(130, "")
}

/// Fails with stopped once a signal asked this command to stop.
pub fn check() -> crate::fsx::Result<()> {
    if stopping() {
        return Err(stopped());
    }
    Ok(())
}

/// Starts command in a session of its own, with no input unless the caller set one, so it and
/// everything it starts form one process group that stop_tree stops whole.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            // The child starts with the default handlers, not ignored signals of a cleanup.
            for signal in SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    command.spawn_locked()
}

/// Starts whooper with args through a shell that starts it in the background and ends at once, in a
/// session of its own, so its parent is gone once it starts: stop_tree, which finds what to stop
/// through parent process IDs, never reaches it, and it outlives a stop that kills the command that
/// started it. What it prints is appended to log.
pub fn spawn_apart<S: AsRef<std::ffi::OsStr>>(
    args: &[S],
    log: &std::path::Path,
) -> std::io::Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >>\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(log)
        .arg(crate::fsx::me()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn(&mut command)?.wait()?;
    Ok(())
}

/// The process groups of pid's children other than pid's own group.
pub(crate) fn child_groups(pid: i64) -> Vec<i32> {
    let Ok(out) = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid="])
        .output_locked()
    else {
        return Vec::new();
    };
    let rows: Vec<[i64; 3]> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let f: Vec<i64> = l
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            <[i64; 3]>::try_from(f).ok()
        })
        .collect();
    let own = rows.iter().find(|r| r[0] == pid).map(|r| r[2]);
    let mut groups: Vec<i32> = rows
        .iter()
        .filter(|r| r[1] == pid && Some(r[2]) != own)
        .map(|r| r[2] as i32)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

/// Starts command in this command's process group, with the default signal handlers, so a signal to
/// the group, such as a harness's SIGKILL of a command it timed out, ends it too; stop_process stops
/// it and what it started.
pub fn spawn_in_group(command: &mut Command) -> std::io::Result<Child> {
    unsafe {
        command.pre_exec(|| {
            for signal in SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    command.spawn_locked()
}

/// How a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exited(i32),
    TimedOut,
    Stopped,
}

/// The exit code of status, with 128 plus the signal for a program a signal ended.
pub fn code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Whether child has ended, without reaping it, so its process group ID stays reserved until
/// stop_tree has stopped what is left of the group.
pub fn ended(child: &Child) -> bool {
    look(child.id() as i32).is_none_or(|running| !running)
}

/// Whether this process's child pid still runs, without reaping it, or None when pid is no child of
/// this process's.
fn look(pid: i32) -> Option<bool> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    (r == 0).then(|| unsafe { info.si_pid() } == 0)
}

/// Whether pid is a child of this process's, running or ended and not yet reaped, as a round whooper
/// run started stays across the exec that restarts whooper run in place.
pub fn is_child(pid: i32) -> bool {
    look(pid).is_some()
}

/// wait_ticking for this process's child pid, which it knows by process ID only, as whooper run knows
/// the round it started before it restarted in place.
pub fn wait_pid_ticking(pid: i32, tick: &mut dyn FnMut()) -> Ended {
    let stopped = loop {
        if look(pid).is_none_or(|running| !running) {
            break false;
        }
        tick();
        if stopping() {
            break true;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    stop_tree(pid);
    let mut status = 0;
    let reaped = unsafe { libc::waitpid(pid, &mut status, 0) } == pid;
    match (stopped, reaped) {
        (true, _) => Ended::Stopped,
        (false, true) => Ended::Exited(code(ExitStatus::from_raw(status))),
        (false, false) => Ended::Exited(1),
    }
}

/// Waits for child until it exits, passes limit, or a signal asks this command to stop (unless
/// ignore_stop), and stops its whole tree before returning, whatever happened.
pub fn wait_with(child: &mut Child, limit: Option<Duration>, ignore_stop: bool) -> Ended {
    wait_ticking(child, limit, ignore_stop, &mut || {})
}

/// wait_with that calls tick between its looks at child, such as whooper run's check for a sync that
/// is due while its round runs. The wait goes on while tick runs.
pub fn wait_ticking(
    child: &mut Child,
    limit: Option<Duration>,
    ignore_stop: bool,
    tick: &mut dyn FnMut(),
) -> Ended {
    wait_stopping(child, limit, ignore_stop, tick, stop_tree)
}

/// wait_ticking that ends child with stop, given its process ID: stop_tree for a child that leads a
/// group of its own (spawn), stop_process for one in this command's group (spawn_in_group).
pub fn wait_stopping(
    child: &mut Child,
    limit: Option<Duration>,
    ignore_stop: bool,
    tick: &mut dyn FnMut(),
    stop: fn(i32),
) -> Ended {
    let deadline = limit.map(|l| Instant::now() + l);
    let how = loop {
        if ended(child) {
            break None;
        }
        tick();
        if !ignore_stop && stopping() {
            break Some(Ended::Stopped);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break Some(Ended::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    stop(child.id() as i32);
    let status = child.wait();
    match how {
        Some(how) => how,
        None => Ended::Exited(status.map(code).unwrap_or(1)),
    }
}

/// wait_with that a signal to this command ends.
pub fn wait(child: &mut Child, limit: Option<Duration>) -> Ended {
    wait_with(child, limit, false)
}

/// What run_captured returns: the exit code, or None once the command passed its limit or this
/// command was stopped, with its output and error output.
pub struct Captured {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Runs command in a session of its own with no input and its output captured.
pub fn run_captured(command: &mut Command, limit: Option<Duration>) -> std::io::Result<Captured> {
    use std::io::{Read, Seek};
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    command
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let mut child = spawn(command)?;
    let ended = wait(&mut child, limit);
    let read = |mut f: std::fs::File| -> String {
        let mut bytes = Vec::new();
        let _ = f.rewind();
        let _ = f.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(Captured {
        code: match ended {
            Ended::Exited(c) => Some(c),
            _ => None,
        },
        out: read(out),
        err: read(err),
    })
}

/// Whether a process of any of groups still runs. A signal to a group reaches only its live processes
/// on macOS, but on Linux a zombie counts too, such as the child that led the group and waits for its
/// wait: so there, when a group answers, ps says whether any of its processes is more than a zombie.
/// Were the zombie counted, every stop would wait out its 4 and 2 seconds on Linux.
fn alive(groups: &BTreeSet<i32>) -> bool {
    let answering: BTreeSet<i32> = groups
        .iter()
        .copied()
        .filter(|&g| unsafe { libc::kill(-g, 0) == 0 })
        .collect();
    if answering.is_empty() || cfg!(target_os = "macos") {
        return !answering.is_empty();
    }
    let Ok(out) = Command::new("/bin/ps")
        .args(["-A", "-o", "pgid=", "-o", "stat="])
        .output_locked()
    else {
        return true;
    };
    String::from_utf8_lossy(&out.stdout).lines().any(|l| {
        let mut f = l.split_whitespace();
        f.next()
            .and_then(|g| g.parse().ok())
            .is_some_and(|g| answering.contains(&g))
            && f.next().is_some_and(|stat| !stat.starts_with('Z'))
    })
}

/// The process groups below groups: the group of each process in them and of each process those
/// started, however deep, by parent process ID, leaving out the groups of this process and its
/// ancestors, so a reused group ID never stops this command or its caller.
fn below(groups: &BTreeSet<i32>) -> BTreeSet<i32> {
    let Ok(out) = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid="])
        .output_locked()
    else {
        return groups.clone();
    };
    let rows: Vec<(i32, i32, i32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let f: Vec<i32> = l
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            (f.len() == 3).then(|| (f[0], f[1], f[2]))
        })
        .collect();
    let mut under: BTreeSet<i32> = rows
        .iter()
        .filter(|r| groups.contains(&r.2))
        .map(|r| r.0)
        .collect();
    loop {
        let more: Vec<i32> = rows
            .iter()
            .filter(|r| !under.contains(&r.0) && under.contains(&r.1))
            .map(|r| r.0)
            .collect();
        if more.is_empty() {
            break;
        }
        under.extend(more);
    }
    let mut mine = BTreeSet::new();
    let mut p = std::process::id() as i32;
    while p > 1 {
        let Some(row) = rows.iter().find(|r| r.0 == p) else {
            break;
        };
        mine.insert(row.2);
        p = row.1;
    }
    rows.iter()
        .filter(|r| under.contains(&r.0) && !mine.contains(&r.2))
        .map(|r| r.2)
        .collect()
}

/// wait, for a wait whose end means a process failed to do what it should have by then, such as an
/// ask that saved no record after its stop, times WHOOPER_WAIT_SCALE when that is a number above 1.
/// The black-box tests set it, so a loaded machine's slow process starts don't run such waits out;
/// unset, the wait is as given.
pub fn give_up_after(wait: Duration) -> Duration {
    let scale = std::env::var("WHOOPER_WAIT_SCALE")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 1.0)
        .unwrap_or(1.0);
    wait.mul_f64(scale)
}

/// How long stop_tree and stop_process wait after their TERM before they SIGKILL what is left: under
/// the 5 seconds Prompting Time gives whooper run between its TERM and its SIGKILL, so whooper run's
/// own stop ends what it started first.
const TERM_GRACE: Duration = Duration::from_secs(4);
const _: () = assert!(TERM_GRACE.as_millis() < 5000);

/// Stops the process group group and every group below it: a TERM to the group, up to 4 seconds for
/// it all to end, under the 5 Prompting Time gives whooper run between its TERM and its SIGKILL, then
/// SIGSTOP to what is left until no new group appears, and a SIGKILL to all of it, and up to 2 seconds
/// more for it to end.
pub fn stop_tree(group: i32) {
    if group <= 1 {
        return;
    }
    let mut groups = below(&BTreeSet::from([group]));
    groups.insert(group);
    if !alive(&groups) {
        return;
    }
    unsafe { libc::kill(-group, libc::SIGTERM) };
    let deadline = Instant::now() + TERM_GRACE;
    while alive(&groups) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if !alive(&groups) {
        return;
    }
    loop {
        for &g in &groups {
            unsafe { libc::kill(-g, libc::SIGSTOP) };
        }
        let mut found = below(&groups);
        found.extend(groups.iter().copied());
        if found == groups {
            break;
        }
        groups = found;
    }
    for &g in &groups {
        unsafe { libc::kill(-g, libc::SIGKILL) };
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while alive(&groups) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Stops process pid and every process below it, by parent process ID, as stop_tree stops groups: a
/// TERM to each, up to 4 seconds for them to end, then a SIGKILL to what is left. A process that ended
/// and waits for its parent to read its status (a zombie) counts as ended. Each signal goes to the tree
/// as it stands once SIGSTOP froze it: ps takes a while on a loaded Mac, and a child a process started
/// meanwhile would miss the signal, then outlive its parent's end, out of reach of a look by parent.
pub fn stop_process(pid: i32) {
    if pid <= 1 {
        return;
    }
    // The processes at or below pid that still run, by ps's pid, ppid, and state.
    let tree = || {
        let Ok(out) = Command::new("/bin/ps")
            .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "stat="])
            .output_locked()
        else {
            return vec![pid];
        };
        let rows: Vec<(i32, i32, bool)> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                let (p, pp) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                Some((p, pp, f.next().is_some_and(|s| s.starts_with('Z'))))
            })
            .collect();
        let mut found = vec![pid];
        let mut i = 0;
        while i < found.len() {
            let parent = found[i];
            found.extend(rows.iter().filter(|r| r.1 == parent).map(|r| r.0));
            i += 1;
        }
        found.retain(|p| rows.iter().any(|r| r.0 == *p && !r.2));
        found
    };
    // The tree, each process in it stopped, so none starts another until it continues.
    let frozen = || {
        let mut found = tree();
        loop {
            for &p in &found {
                unsafe { libc::kill(p, libc::SIGSTOP) };
            }
            let again = tree();
            if again.iter().all(|p| found.contains(p)) {
                return found;
            }
            let new: Vec<i32> = again.into_iter().filter(|p| !found.contains(p)).collect();
            found.extend(new);
        }
    };
    let running = frozen();
    if running.is_empty() {
        return;
    }
    for &p in &running {
        unsafe { libc::kill(p, libc::SIGTERM) };
    }
    for &p in &running {
        unsafe { libc::kill(p, libc::SIGCONT) };
    }
    let deadline = Instant::now() + TERM_GRACE;
    while !tree().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    for p in frozen() {
        unsafe { libc::kill(p, libc::SIGKILL) };
    }
}

/// Forgets a stop a signal asked for, so the waits that follow, such as a cleanup's teardown script,
/// stop only at a new signal.
pub fn clear() {
    if stopping() {
        eevee_os::signals::catch().store(false, Ordering::SeqCst);
    }
}
