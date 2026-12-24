//! The watchdog of a review or an ask: what step it is at, what command that step waits on, when it
//! last showed activity, and what to do once it shows none for [review] or [ask] stall_minutes.
//!
//! A thread beside the review or ask looks every few seconds (Settings::look) and counts as activity
//! any of: a watched file that changed size or time (the run folder's files for a review), a
//! progress stamp from the ask's transcript reader (an agent message, text, or tool call, but not a
//! connection retry), or CPU time used by the processes the review or ask started, above
//! CPU_ACTIVE of the time between looks. The last is a heuristic: a stalled Devin, its MCP servers
//! included, used 0.4% CPU, and one at work about 4% (Devin 3000.11.234, 2026-12-08), so an agent
//! that waits on a slow model without a byte for the whole stall time reads as stalled; no model
//! call takes that long without output, since Devin itself gives up a silent stream after 4 minutes.
//!
//! Once no activity came for the stall time, the watchdog marks the step stalled in the progress
//! file, says so once through [schedule] notify, and checks whether this Mac reaches GitHub and the
//! agent's service (online). It already checks every Settings::net_every once activity stops for a
//! fifth of the stall time, so it knows whether the connection dropped meanwhile. When the agent
//! runs, the Mac is online, and either the connection dropped during the quiet spell or the agent
//! runs no command of its own (so it waits on the model, over a connection that may be dead), it
//! stops the agent with everything it started, and the caller starts it again (take_restart): an
//! ask resumes its session, a review reruns its agent. At most MAX_RECOVERIES times per review or
//! ask; a recovery the user asks for (an ask's Retry) does not count. While the Mac is offline it
//! burns none and says "Offline". A stop the user or a signal asked for is never undone.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::fsx;
use crate::proc;
use eevee_os::spawn::Spawn;

/// How many times a review or an ask restarts its stalled agent on its own.
pub const MAX_RECOVERIES: usize = 2;

/// The share of the time between looks that the processes a review or ask started must spend on the
/// CPU to count as activity (see the module's note).
const CPU_ACTIVE: f64 = 0.01;

/// A command an agent started counts as its own, a tool call rather than one of the servers it starts
/// with (such as an MCP server or `devin -p`'s own ACP server), once it started this long after the
/// agent did.
const TOOL_AFTER: Duration = Duration::from_secs(30);

/// The programs that only start another, such as a shell running a script, which the command a step
/// waits on goes through to the program they start (waiting_on).
const WRAPPERS: [&str; 10] = [
    "sh", "bash", "zsh", "dash", "fish", "env", "nice", "timeout", "xargs", "whooper",
];

/// The interpreters whose script names the program, as `node /opt/homebrew/bin/pnpm install` is
/// pnpm install.
const INTERPRETERS: [&str; 6] = ["node", "python", "python3", "ruby", "perl", "bun"];

/// The most characters the command a step waits on shows.
const COMMAND_CHARS: usize = 80;

/// The most characters a step's last line of output shows.
const OUTPUT_CHARS: usize = 160;

/// The words the page and the status show for each step of a review, by its name in the progress
/// file. An ask has only `agent`.
const LABELS: [(&str, &str); 11] = [
    ("fetch", "Fetching"),
    ("prepare", "Preparing"),
    ("setup", "Setup"),
    ("test-gaps", "Test gaps"),
    ("agent", "Agent"),
    ("examples", "Examples"),
    ("mutation", "Mutation"),
    ("teardown", "Teardown"),
    ("cleanup", "Cleaning up"),
    ("connections", "Connections"),
    ("check", "Checking a disputed finding"),
];

/// The words for step phase, such as "Test gaps" for test-gaps, or its name when it has none.
pub fn label(phase: &str) -> &str {
    LABELS
        .iter()
        .find(|(name, _)| *name == phase)
        .map_or(phase, |(_, label)| label)
}

/// The time a watchdog's stall time sets everything else by.
#[derive(Clone, Copy)]
pub struct Settings {
    pub stall: Duration,
}

impl Settings {
    /// How often the watchdog looks: every 15 seconds for a stall time of 5 minutes or more.
    fn look(self) -> Duration {
        (self.stall / 20).clamp(Duration::from_millis(100), Duration::from_secs(15))
    }

    /// How long without activity before the watchdog starts checking the connection, and how often
    /// it checks: every 2 minutes for the default 10-minute stall time of a review.
    fn net_every(self) -> Duration {
        (self.stall / 5).clamp(Duration::from_millis(200), Duration::from_secs(120))
    }

    /// How far last_activity_at may lag in the progress file: rewriting it at each look would have
    /// the page read the status again every few seconds per review.
    fn activity_write(self) -> Duration {
        (self.stall / 4).clamp(Duration::from_millis(200), Duration::from_secs(30))
    }
}

/// Whom a watchdog's notification is about: its title, "Whooper: review stalled", and the name of
/// the review or ask, "plain-repo#12".
pub struct Notice {
    pub title: String,
    pub name: String,
}

/// What the watchdog knows of the step it watches.
struct State {
    phase: String,
    phase_started: Timestamp,
    /// The process the step runs, when one runs, from which the command it waits on is found.
    root: Option<i32>,
    /// An agent eevee runs (agent::run_watched), which tells no process ID: when it started, and
    /// the flag that stops it. The watchdog counts the processes below this command's that started
    /// TOOL_AFTER later as its tools, as it does a root's, and stops it by its flag.
    agent: Option<(Instant, Arc<AtomicBool>)>,
    /// Whether the watchdog may stop and restart the step: only an agent's.
    recoverable: bool,
    command: Option<String>,
    /// The newest line the step printed, for a step whose output Whooper reads as it runs, as a
    /// setup's on a provider (Watch::output).
    last_output: Option<String>,
    /// The provider the review's steps run on, by its name in eevee's config and the program it
    /// runs as (Watch::on_provider), whose process says nothing of the step it serves.
    provider: Option<(String, String)>,
    /// Whether the command the step waits on is the provider's process, which the step's name
    /// replaces in what the step says.
    on_provider: bool,
    last_activity: Timestamp,
    stalled_since: Option<Timestamp>,
    offline: bool,
    /// Whether a connection check failed since activity last came.
    dropped: bool,
    net_checked: Option<Instant>,
    notified: bool,
    /// The recoveries so far: when, and why.
    recoveries: Vec<(Timestamp, String)>,
    automatic: usize,
    /// Why the watchdog stopped the agent, until the caller takes it.
    restart: Option<String>,
    /// The process groups whose processes the watchdog leaves out, as a review's connections step,
    /// which runs beside the rest.
    excluded: Vec<i32>,
    files: Vec<PathBuf>,
    /// What the progress file last said, so it is written only when something changed.
    written: Option<Value>,
    written_activity: Option<Timestamp>,
}

impl State {
    /// The name of the provider the step waits on, when it waits on the provider's process.
    fn provider_waited(&self) -> Option<&str> {
        self.provider
            .as_ref()
            .filter(|_| self.on_provider)
            .map(|(name, _)| name.as_str())
    }

    /// Says the step showed activity at now, which ends a stall and its warnings.
    fn active(&mut self, now: Timestamp) {
        self.last_activity = now;
        self.stalled_since = None;
        self.offline = false;
        self.dropped = false;
        self.notified = false;
        self.net_checked = None;
    }
}

struct Inner {
    state: Mutex<State>,
    stop: AtomicBool,
    /// The newest progress the agent's transcript showed, in Unix milliseconds (progress_clock).
    progress: Arc<AtomicI64>,
    file: PathBuf,
    settings: Settings,
    notice: Notice,
    notify: Option<PathBuf>,
    hosts: Vec<String>,
    /// The file whose appearance asks the watchdog to restart the agent now (an ask's Retry).
    resume: Option<PathBuf>,
}

/// A running watchdog, which stops when dropped.
pub struct Watch {
    inner: Arc<Inner>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// What a watchdog is set up with: the progress file it writes, its settings, whom it notifies
/// about, the notify script, the hosts its connection check reaches, and an ask's resume file.
pub struct Setup {
    pub file: PathBuf,
    pub settings: Settings,
    pub notice: Notice,
    pub notify: Option<PathBuf>,
    pub hosts: Vec<String>,
    pub resume: Option<PathBuf>,
}

fn stamp(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

impl Watch {
    pub fn start(setup: Setup) -> Watch {
        let now = Timestamp::now();
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                phase: String::new(),
                phase_started: now,
                root: None,
                agent: None,
                recoverable: false,
                command: None,
                last_output: None,
                provider: None,
                on_provider: false,
                last_activity: now,
                stalled_since: None,
                offline: false,
                dropped: false,
                net_checked: None,
                notified: false,
                recoveries: Vec::new(),
                automatic: 0,
                restart: None,
                excluded: Vec::new(),
                files: Vec::new(),
                written: None,
                written_activity: None,
            }),
            stop: AtomicBool::new(false),
            progress: Arc::new(AtomicI64::new(0)),
            file: setup.file,
            settings: setup.settings,
            notice: setup.notice,
            notify: setup.notify,
            hosts: setup.hosts,
            resume: setup.resume,
        });
        let looking = inner.clone();
        let thread = std::thread::spawn(move || looking.run());
        Watch {
            inner,
            thread: Some(thread),
        }
    }

    /// Starts step phase, which the watchdog may restart when recoverable, and whose time and
    /// activity start now.
    pub fn phase(&self, phase: &str, recoverable: bool) {
        let mut s = self.inner.lock();
        let now = Timestamp::now();
        s.phase = phase.to_string();
        s.phase_started = now;
        s.root = None;
        s.agent = None;
        s.recoverable = recoverable;
        s.command = None;
        s.last_output = None;
        s.on_provider = false;
        s.last_activity = now;
        s.stalled_since = None;
        s.offline = false;
        s.dropped = false;
        s.notified = false;
        drop(s);
        self.inner.write(true);
    }

    /// Says the step printed line, its newest, which counts as activity; an empty line, as one the
    /// step could not show, keeps the last one it said.
    pub fn output(&self, line: &str) {
        let mut s = self.inner.lock();
        let line = line.trim();
        if !line.is_empty() {
            s.last_output = Some(match line.char_indices().nth(OUTPUT_CHARS) {
                Some((at, _)) => format!("{}…", &line[..at]),
                None => line.to_string(),
            });
        }
        s.active(Timestamp::now());
    }

    /// Says the review's steps run on provider name, whose process runs as program, such as
    /// /opt/coreweave/coreweave-provider: a step that waits on it says its own name and the provider
    /// rather than "waiting on coreweave-provider serve", which every step on it would say.
    pub fn on_provider(&self, name: &str, program: &str) {
        let program = program.rsplit('/').next().unwrap_or(program).to_string();
        self.inner.lock().provider = Some((name.to_string(), program));
    }

    /// Says the step's process started, as pid, the head of its process group.
    pub fn started(&self, pid: i32) {
        let mut s = self.inner.lock();
        s.root = Some(pid);
        s.agent = None;
        s.last_activity = Timestamp::now();
    }

    /// Says the step's agent started, run by eevee, which tells no process ID: cancel stops it.
    pub fn started_agent(&self, cancel: Arc<AtomicBool>) {
        let mut s = self.inner.lock();
        s.root = None;
        s.agent = Some((Instant::now(), cancel));
        s.last_activity = Timestamp::now();
    }

    /// What leaves out the processes of a group, as of a step that runs beside the rest in a thread
    /// of its own.
    pub fn excluder(&self) -> impl Fn(i32) + Send + 'static {
        let inner = self.inner.clone();
        move |group| inner.lock().excluded.push(group)
    }

    /// Counts a change of any of files, or of what a folder among them lists, as activity.
    pub fn watch_files(&self, files: Vec<PathBuf>) {
        self.inner.lock().files = files;
    }

    /// The clock a transcript reader sets to the time of the agent's newest progress, in Unix
    /// milliseconds.
    pub fn progress_clock(&self) -> Arc<AtomicI64> {
        self.inner.progress.clone()
    }

    /// Why the watchdog stopped the agent that just ended so it would start again, once: "Connection
    /// dropped", "No progress", or "Retried"; None when it did not, or a stop was asked for since.
    pub fn take_restart(&self) -> Option<String> {
        let why = self.inner.lock().restart.take();
        why.filter(|_| !proc::stopping())
    }

    /// For an agent that ended because its CLI gave up reaching the model (agent::DROPPED): waits
    /// until this Mac is online again, checking every Settings::net_every while the progress file
    /// says Offline, and returns why the agent starts again, "Connection dropped", counting it as an
    /// automatic recovery; None once the recoveries ran out, deadline passed, or a stop came, as soon
    /// as either does.
    pub fn wait_online(&self, deadline: Instant) -> Option<String> {
        let inner = &self.inner;
        {
            let mut s = inner.lock();
            if s.automatic >= MAX_RECOVERIES {
                return None;
            }
            // No agent runs meanwhile, so the watchdog's own recovery has nothing to stop.
            s.root = None;
            s.agent = None;
        }
        loop {
            if proc::stopping() || Instant::now() >= deadline {
                return None;
            }
            // A check that answers once the deadline passed is too late to start again.
            let online = online(&inner.hosts);
            if proc::stopping() || Instant::now() >= deadline {
                return None;
            }
            if online {
                let mut s = inner.lock();
                let now = Timestamp::now();
                s.automatic += 1;
                s.recoveries.push((now, "Connection dropped".into()));
                s.stalled_since = None;
                s.offline = false;
                s.dropped = false;
                s.notified = false;
                s.net_checked = None;
                s.last_activity = now;
                drop(s);
                inner.write(true);
                return Some("Connection dropped".into());
            }
            {
                let mut s = inner.lock();
                s.offline = true;
                let since = s.last_activity;
                s.stalled_since.get_or_insert(since);
            }
            inner.write(false);
            let until = (Instant::now() + inner.settings.net_every()).min(deadline);
            while Instant::now() < until && !proc::stopping() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// The recoveries so far, as the progress file lists them.
    pub fn recoveries(&self) -> usize {
        self.inner.lock().recoveries.len()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One process, as ps lists it.
#[derive(Clone, Debug)]
struct Process {
    pid: i32,
    ppid: i32,
    pgid: i32,
    /// CPU seconds, its reaped children's included.
    cpu: f64,
    /// Seconds since it started.
    age: i64,
    command: String,
}

/// Seconds in ps's time or etime, [[dd-]hh:]mm:ss[.ss].
pub(crate) fn seconds(text: &str) -> Option<f64> {
    let (days, rest) = match text.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, text),
    };
    let mut total = 0.0;
    for part in rest.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86400.0 + total)
}

/// Every process, with each one's reaped children's CPU time added to its own: macOS's ps -S, which
/// Linux's procps spells as the BSD option S.
fn processes() -> Vec<Process> {
    let children = if cfg!(target_os = "macos") { "-S" } else { "S" };
    let Ok(out) = Command::new("/bin/ps")
        .args([
            "-A", children, "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "time=", "-o",
            "etime=", "-o", "command=",
        ])
        .output_locked()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let ppid = fields.next()?.parse().ok()?;
            let pgid = fields.next()?.parse().ok()?;
            let cpu = seconds(fields.next()?)?;
            let age = seconds(fields.next()?)? as i64;
            let command = fields.collect::<Vec<_>>().join(" ");
            Some(Process {
                pid,
                ppid,
                pgid,
                cpu,
                age,
                command,
            })
        })
        .collect()
}

/// The processes below root, however deep, by parent process ID, leaving out those of excluded
/// groups and this command's own ps.
fn below(all: &[Process], root: i32, excluded: &[i32]) -> Vec<Process> {
    let mut children: HashMap<i32, Vec<&Process>> = HashMap::new();
    for p in all {
        children.entry(p.ppid).or_default().push(p);
    }
    let mut found = Vec::new();
    let mut next = vec![root];
    while let Some(pid) = next.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if excluded.contains(&child.pgid)
                || (child.ppid == std::process::id() as i32
                    && child.command.starts_with("/bin/ps "))
            {
                continue;
            }
            found.push((*child).clone());
            next.push(child.pid);
        }
    }
    found
}

/// A command line as the page names it: the program by its name, an interpreter's script by the
/// script's name, cut to COMMAND_CHARS.
fn shown_command(command: &str) -> String {
    let mut words: Vec<&str> = command.split_whitespace().collect();
    let name = |word: &str| word.rsplit('/').next().unwrap_or(word).to_string();
    let mut first = words.first().map(|w| name(w)).unwrap_or_default();
    if INTERPRETERS.contains(&first.as_str()) && words.len() > 1 && !words[1].starts_with('-') {
        words.remove(0);
        first = name(words[0]);
    }
    let text = std::iter::once(first)
        .chain(words.iter().skip(1).map(|w| w.to_string()))
        .collect::<Vec<_>>()
        .join(" ");
    match text.char_indices().nth(COMMAND_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

fn program(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or(first).to_string()
}

/// The command a step waits on: from top, down its newest child each time while it is a wrapper
/// (WRAPPERS), such as setup.sh's shell, to the program it runs, as `pnpm install`.
fn waiting_on(all: &[Process], top: &Process) -> String {
    let mut at = top;
    while WRAPPERS.contains(&program(&at.command).as_str()) {
        match all
            .iter()
            .filter(|p| p.ppid == at.pid)
            .min_by_key(|p| p.age)
        {
            Some(child) => at = child,
            None => break,
        }
    }
    shown_command(&at.command)
}

/// Whether this Mac reaches every host, by a HEAD request each with a 5-second limit, or by the
/// program WHOOPER_NET_CHECK names, which the tests use, exiting 0 when online.
fn online(hosts: &[String]) -> bool {
    if let Some(check) = std::env::var_os("WHOOPER_NET_CHECK").filter(|c| !c.is_empty()) {
        return Command::new(check)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status_locked()
            .is_ok_and(|s| s.success());
    }
    hosts.iter().all(|host| {
        Command::new("curl")
            .args(["-sS", "-o", "/dev/null", "--head", "--max-time", "5"])
            .arg(format!("https://{host}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status_locked()
            .is_ok_and(|s| s.success())
    })
}

/// The size and time of each file, and of each entry of each folder, among files.
fn fingerprint(files: &[PathBuf], progress_file: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut seen = BTreeMap::new();
    let progress = fsx::name_of(progress_file);
    let mut add = |path: &Path| {
        let name = fsx::name_of(path);
        // The progress file and the temporary file it is written through.
        if name == progress || name.starts_with(&format!(".{progress}.")) {
            return;
        }
        if let Ok(meta) = fs::metadata(path) {
            seen.insert(
                path.to_path_buf(),
                (
                    meta.len(),
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                ),
            );
        }
    };
    for file in files {
        if file.is_dir() {
            for entry in fsx::entries(file) {
                add(&entry);
            }
        } else {
            add(file);
        }
    }
    seen
}

fn minutes(d: Duration) -> String {
    fsx::number((d.as_secs_f64() / 60.0 * 10.0).round() / 10.0)
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self) {
        let me = std::process::id() as i32;
        let look = self.settings.look();
        let (mut cpu_before, mut at_before): (Option<f64>, Instant) = (None, Instant::now());
        let mut seen = BTreeMap::new();
        while !self.stop.load(Ordering::SeqCst) {
            // In short sleeps, so dropping the Watch, as a review or ask ends, waits for no look.
            let until = Instant::now() + look;
            while Instant::now() < until && !self.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let all = processes();
            let (excluded, files, root, agent, recoverable) = {
                let s = self.lock();
                (
                    s.excluded.clone(),
                    s.files.clone(),
                    s.root,
                    s.agent.clone(),
                    s.recoverable,
                )
            };
            let mine = below(&all, me, &excluded);
            // Activity: CPU, files, the transcript's progress.
            let cpu: f64 = mine.iter().map(|p| p.cpu).sum();
            let elapsed = at_before.elapsed().as_secs_f64();
            let busy =
                cpu_before.is_some_and(|b| elapsed > 0.0 && (cpu - b) / elapsed >= CPU_ACTIVE);
            cpu_before = Some(cpu);
            at_before = Instant::now();
            let now_seen = fingerprint(&files, &self.file);
            let changed = !seen.is_empty() && now_seen != seen;
            seen = now_seen;
            let progressed = self.progress.load(Ordering::SeqCst);
            // The command the step waits on, and for an agent whether it runs one of its own: a
            // process below this command's that started TOOL_AFTER after the agent did.
            let tools_of = |age: i64, agent: Option<i32>| {
                let after = age - TOOL_AFTER.as_secs() as i64;
                let tools: Vec<&Process> = mine
                    .iter()
                    .filter(|p| Some(p.pid) != agent && p.age < after)
                    .collect();
                // The newest of the tools whose parent is no tool.
                let top = tools
                    .iter()
                    .filter(|p| !tools.iter().any(|q| q.pid == p.ppid))
                    .min_by_key(|p| p.age);
                (top.map(|p| waiting_on(&all, p)), top.is_some())
            };
            let (command, tool) = match root.and_then(|r| all.iter().find(|p| p.pid == r)) {
                Some(agent) if recoverable => tools_of(agent.age, Some(agent.pid)),
                Some(top) => (Some(waiting_on(&all, top)), false),
                None if recoverable && agent.is_some() => {
                    let since = agent.as_ref().map(|(at, _)| at.elapsed().as_secs() as i64);
                    tools_of(since.unwrap_or_default(), None)
                }
                None => (
                    mine.iter()
                        .filter(|p| p.ppid == me)
                        .min_by_key(|p| p.age)
                        .map(|p| waiting_on(&all, p)),
                    false,
                ),
            };
            let resume_asked = self
                .resume
                .as_ref()
                .is_some_and(|f| fs::remove_file(f).is_ok());
            let mut s = self.lock();
            // The provider's process says nothing of the step it serves, which says its own name.
            let provider = s.provider.as_ref().map(|(_, program)| program.as_str());
            s.on_provider = provider.is_some()
                && command.as_deref().and_then(|c| c.split_whitespace().next()) == provider;
            s.command = if s.on_provider { None } else { command };
            let now = Timestamp::now();
            let progress_at = Timestamp::from_millisecond(progressed).ok();
            if busy || changed || progress_at.is_some_and(|p| p > s.last_activity) {
                s.active(now);
            }
            let quiet = now.duration_since(s.last_activity).unsigned_abs();
            // The connection checks, once quiet for a fifth of the stall time, then as often.
            let due = quiet >= self.settings.net_every()
                && s.net_checked
                    .is_none_or(|t| t.elapsed() >= self.settings.net_every());
            if due && !proc::stopping() {
                s.net_checked = Some(Instant::now());
                drop(s);
                let up = online(&self.hosts);
                s = self.lock();
                s.offline = !up;
                s.dropped |= !up;
            }
            if quiet >= self.settings.stall && s.stalled_since.is_none() {
                s.stalled_since = Some(s.last_activity);
            }
            let stalled = s.stalled_since.is_some();
            if stalled && !s.notified {
                s.notified = true;
                let message = format!(
                    "{} · no progress for {} min{}",
                    self.notice.name,
                    minutes(self.settings.stall),
                    waiting(
                        &s.phase,
                        s.last_output.as_deref(),
                        s.command.as_deref(),
                        s.provider_waited()
                    )
                );
                if let Some(script) = &self.notify
                    && !crate::round::run_notify(script, &self.notice.title, &message)
                {
                    eprintln!("whooper: notify failed: {}", self.notice.title);
                }
            }
            // The recovery: on the user's Retry, or once stalled while online, when the connection
            // dropped meanwhile or the agent only waits on the model.
            let can = recoverable
                && (root.is_some() || agent.is_some())
                && s.restart.is_none()
                && !proc::stopping();
            let why = if !can {
                None
            } else if resume_asked {
                Some("Retried")
            } else if stalled
                && !s.offline
                && s.automatic < MAX_RECOVERIES
                && (s.dropped || !tool)
                && s.net_checked.is_some()
            {
                Some(if s.dropped {
                    "Connection dropped"
                } else {
                    "No progress"
                })
            } else {
                None
            };
            if let Some(why) = why {
                if why != "Retried" {
                    s.automatic += 1;
                }
                s.recoveries.push((now, why.to_string()));
                s.restart = Some(why.to_string());
                s.stalled_since = None;
                s.last_activity = now;
                s.dropped = false;
                s.offline = false;
                s.notified = false;
                s.net_checked = None;
                drop(s);
                self.write(true);
                if let Some(pid) = root {
                    proc::stop_tree(pid);
                } else if let Some((_, cancel)) = &agent {
                    cancel.store(true, Ordering::SeqCst);
                }
                continue;
            }
            drop(s);
            self.write(false);
        }
    }

    /// Writes the progress file when what it says changed, or its last activity moved on by
    /// Settings::activity_write, or always with force.
    fn write(&self, force: bool) {
        let mut s = self.lock();
        let label = label(&s.phase);
        let value = json!({
            "phase": s.phase,
            "label": label,
            "phase_started_at": stamp(s.phase_started),
            "command": s.command,
            "last_output": s.last_output,
            "provider": s.provider_waited(),
            "stall_minutes": self.settings.stall.as_secs_f64() / 60.0,
            "stalled_since": s.stalled_since.map(stamp),
            "offline": s.offline && s.stalled_since.is_some(),
            "recoveries": s.recoveries.iter().map(|(at, why)| json!({"at": stamp(*at), "why": why})).collect::<Vec<_>>(),
            "recoveries_left": MAX_RECOVERIES.saturating_sub(s.automatic),
        });
        let lagging = s.written_activity.is_none_or(|w| {
            s.last_activity.duration_since(w).unsigned_abs() >= self.settings.activity_write()
        });
        if !force && s.written.as_ref() == Some(&value) && !lagging {
            return;
        }
        let mut full = value.clone();
        full["last_activity_at"] = json!(stamp(s.last_activity));
        if eevee_os::fs::write_atomic(&self.file, (fsx::pretty(&full) + "\n").as_bytes(), 0o600)
            .is_ok()
        {
            s.written = Some(value);
            s.written_activity = Some(s.last_activity);
        }
    }
}

/// What a stalled step last did, after "no progress": the step's last line of output when Whooper
/// read one, " · setup: Go: downloaded the modules.", else, for a step that waits on the provider's
/// process (provider), the step and the provider, " · test-gaps on coreweave", else the command it
/// waits on, " · waiting on git fetch", else nothing. The command this Mac runs for a step on a
/// provider is the provider's own process, which says nothing of the step.
fn waiting(
    phase: &str,
    last_output: Option<&str>,
    command: Option<&str>,
    provider: Option<&str>,
) -> String {
    match (last_output, provider, command) {
        (Some(line), _, _) => format!(" · {phase}: {line}"),
        (None, Some(provider), _) => format!(" · {phase} on {provider}"),
        (None, None, Some(command)) => format!(" · waiting on {command}"),
        (None, None, None) => String::new(),
    }
}

/// The progress a review or an ask saved, for the status and the page, or null when it saved none.
pub fn read(file: &Path) -> Value {
    fsx::read_json(file)
        .filter(Value::is_object)
        .unwrap_or(Value::Null)
}

/// What a step's progress says in words that do not change by the minute, for Prompting Time's
/// sidebar, which reads the status only now and then: "Agent since 3:42", "No progress since 3:42 ·
/// waiting on git fetch", "· setup: <its last line>", or "· test-gaps on coreweave" (waiting), "Offline · will retry when back", or, while the agent waits on an approval
/// the status added (src/approvals.rs), "Waiting on your approval since 3:42 · Run make test".
pub fn words(progress: &Value, now: &jiff::Zoned) -> Option<String> {
    if let Some(approval) = progress["approvals"].as_array().and_then(|a| a.first()) {
        let since = approval["asked_at"]
            .as_str()
            .map(|t| crate::status::short_time(t, now))
            .unwrap_or_default();
        return Some(format!(
            "Waiting on your approval since {since} · {}",
            approval["title"].as_str().unwrap_or_default()
        ));
    }
    let label = progress["label"].as_str()?;
    let waiting = waiting(
        progress["phase"].as_str().unwrap_or_default(),
        progress["last_output"].as_str(),
        progress["command"].as_str(),
        progress["provider"].as_str(),
    );
    let at = |key: &str| {
        progress[key]
            .as_str()
            .map(|t| crate::status::short_time(t, now))
            .unwrap_or_default()
    };
    Some(if progress["offline"] == true {
        "Offline · will retry when back".into()
    } else if progress["stalled_since"].is_string() {
        format!("No progress since {}{waiting}", at("stalled_since"))
    } else {
        format!("{label} since {}", at("phase_started_at"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: i32, ppid: i32, age: i64, command: &str) -> Process {
        Process {
            pid,
            ppid,
            pgid: pid,
            cpu: 0.0,
            age,
            command: command.into(),
        }
    }

    #[test]
    fn ps_times_read_as_seconds() {
        assert_eq!(seconds("0:08.67"), Some(8.67));
        assert_eq!(seconds("01:02:03"), Some(3723.0));
        assert_eq!(seconds("2-01:02:03"), Some(2.0 * 86400.0 + 3723.0));
        assert_eq!(seconds("x"), None);
    }

    #[test]
    fn a_step_waits_on_the_program_its_shells_start() {
        let all = [
            process(10, 1, 100, "/bin/bash /Users/sam/.config/whooper/setup.sh"),
            process(11, 10, 90, "git fetch --quiet origin"),
            process(
                12,
                10,
                20,
                "node /opt/homebrew/bin/pnpm install --frozen-lockfile",
            ),
            process(13, 12, 5, "node /tmp/x/postinstall.js"),
        ];
        assert_eq!(waiting_on(&all, &all[0]), "pnpm install --frozen-lockfile");
        let step = [
            process(
                20,
                1,
                50,
                "/Users/sam/whooper/bin/whooper step test-gaps /run",
            ),
            process(21, 20, 40, "/bin/zsh -c go test ./..."),
            process(22, 21, 39, "go test ./..."),
        ];
        assert_eq!(waiting_on(&step, &step[0]), "go test ./...");
        let long = process(30, 1, 1, &format!("git {}", "x".repeat(100)));
        assert_eq!(
            waiting_on(std::slice::from_ref(&long), &long)
                .chars()
                .count(),
            COMMAND_CHARS + 1
        );
    }

    #[test]
    fn a_step_on_a_provider_says_its_name_and_the_provider_not_the_providers_process() {
        assert_eq!(
            waiting("test-gaps", None, None, Some("coreweave")),
            " · test-gaps on coreweave"
        );
        assert_eq!(
            waiting("setup", Some("bun install"), None, Some("coreweave")),
            " · setup: bun install"
        );
        assert_eq!(
            waiting("agent", None, Some("git fetch"), None),
            " · waiting on git fetch"
        );
        let progress = json!({"phase": "agent", "label": "Agent", "command": null,
            "provider": "coreweave", "stalled_since": "2026-12-20T23:42:00Z"});
        let now = Timestamp::from_second(1_798_000_000)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        let words = words(&progress, &now).unwrap();
        assert!(words.ends_with(" · agent on coreweave"), "{words}");
    }
}
