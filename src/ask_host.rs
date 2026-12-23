//! A swarm agent's conversation on a provider as one eevee Session, which a host process of the
//! conversation's own holds between its messages: the agent's own run (src/swarm_place.rs), then the
//! user's follow-ups, which follow it there (src/ask_place.rs). Every other Ask conversation on a
//! provider is a chat, which whooper run's host holds (src/ask_chat.rs). A follow-up opens the
//! conversation again from the review's or the swarm's snapshot (swarm_place::start_ask) once its
//! host has ended, so the host keeps both ways in.
//!
//! Each `whooper ask` is a process of its own that ends once its answer is saved, so a session it
//! started would end with it. The conversation's first message on a provider therefore starts its
//! host, `whooper ask <run-id> --host <thread>`, in a session of its own whose parent exits at once
//! (so a stop of the ask never reaches it), and each message of the conversation talks to it over a
//! Unix socket in the user's temporary folder (the run folder's path can pass the 104 bytes macOS lets
//! a socket's path hold), named in asks/<thread>.host.json. One host runs per conversation, holding
//! asks/<thread>.host.lock; it answers one message at a time, so a follow-up sent meanwhile waits
//! for the one before, and goes to the next host when this one ends before taking it, as it does
//! once the message before is stopped.
//!
//! A message opens the conversation (`open`): the host, holding none yet, takes its place on the
//! provider (src/swarm_place.rs; a swarm agent's own run makes the swarm's snapshot when there is
//! none), and opens its eevee Session at full there (a swarm agent's own run at its AI's
//! review_level, which the session keeps for its follow-ups), from the review's snapshot, starting in
//! the head's checkout, with the environment file's start command as a service and only its
//! work_network: resumed from the session archive asks/<thread>.state.tar.gz when
//! asks/<thread>.state.json names the session for the same AI, else new. It answers with the session
//! the conversation continues, if any, from which the ask writes its prompt, whole or only the
//! question (src/ask.rs); then the message's `turn` runs, its events going back to the ask as
//! activity for its watchdog, its transcript and error output copied as they grow to the ask's
//! <n>.transcript.jsonl and <n>.stderr.log, and its answer the last message of the turn. A follow-up
//! sent to a live session takes seconds plus the agent's own time.
//!
//! After `[ask] provider_idle_minutes` without a message eevee pauses the session: it runs AFTER_ASK
//! as the agent (src/review/env_place.rs), saves the session and the checkouts' patches, and deletes
//! the environment; the next message resumes it in a new environment, which BEFORE_ASK gives the
//! patches back. eevee also saves after each turn (a checkpoint), so a lost environment costs at most
//! the turn it ran. A minute after that idle time the host stops the session and exits; the next
//! message starts a new host, which resumes the session from the archive. A Stop of a message signals
//! the host, which interrupts the turn, stops the session (its last save, then the environment's
//! delete), and exits, its place starting whooper clean --run <id> --ask <thread> as a review's does.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use eevee::events::{EndReason, Event};
use eevee::session::Answer;
use serde_json::{Value, json};

use crate::agent::{Job, ProviderSession};
use crate::ask_workspace::Session as Kept;
use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::proc::{self, Ended};
use crate::review::env_place::{ASK_OUTPUTS, Carry};

/// How often the host and an ask look for what comes next.
const LOOK: Duration = Duration::from_millis(50);
/// How long a new host may take to listen.
const HOST_START: Duration = Duration::from_secs(20);
/// How long past the idle time eevee pauses the session after the host stops it and exits, so it
/// never cuts a pause short.
const HOST_MARGIN: Duration = Duration::from_secs(60);
/// How long an ask waits for the end of a turn past its own time limit, which the host enforces.
const END_GRACE: Duration = Duration::from_secs(60);

/// The files of conversation thread in asks.
fn file(asks: &Path, thread: u64, suffix: &str) -> PathBuf {
    asks.join(format!("{thread}.{suffix}"))
}

/// The session archive of the conversation, which eevee saves and restores.
fn state(asks: &Path, thread: u64) -> PathBuf {
    file(asks, thread, "state.tar.gz")
}

/// The session the conversation continues when agent runs it: the one asks/<thread>.state.json
/// names, while its archive is there.
fn kept(asks: &Path, thread: u64, agent: &str) -> Option<Kept> {
    if !state(asks, thread).is_file() {
        return None;
    }
    let record = fsx::read_json(&file(asks, thread, "state.json"))?;
    if record["agent"] != agent {
        return None;
    }
    Some(Kept {
        id: record["id"].as_str()?.to_string(),
        asked_at: record["asked_at"].as_i64().unwrap_or(0),
        drafts: record.get("drafts").cloned().filter(|d| !d.is_null()),
    })
}

fn keep(asks: &Path, thread: u64, agent: &str, id: &str, asked_at: i64, drafts: &Value) {
    let record = json!({"agent": agent, "id": id, "asked_at": asked_at, "drafts": drafts});
    let _ = fsx::write_file(
        &file(asks, thread, "state.json"),
        &fsx::pretty(&record),
        false,
    );
}

/// The host's process ID and socket, as asks/<thread>.host.json names them, and whether it is
/// closing: no longer listening, its session saving and its environment going, while it still
/// holds the conversation's lock.
fn host_info(asks: &Path, thread: u64) -> Option<(i32, PathBuf, bool)> {
    let info = fsx::read_json(&file(asks, thread, "host.json"))?;
    Some((
        info["pid"].as_i64()? as i32,
        PathBuf::from(info["socket"].as_str()?),
        info["closing"].as_bool().unwrap_or(false),
    ))
}

/// Whether pid is the host of a conversation of run run_id.
fn is_host(pid: i32, run_id: &str) -> bool {
    let processes = crate::lock::Processes::of([pid as i64]);
    processes.runs(pid as i64, "whooper-ask")
        && processes.line(pid as i64).is_some_and(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            words.contains(&run_id) && words.contains(&"--host")
        })
}

/// Stops the host of conversation thread, if one runs: its session's last save, then its
/// environment's delete. For a conversation that moved to this Mac.
pub fn stop_host(asks: &Path, run_id: &str, thread: u64) {
    if let Some((pid, _, _)) = host_info(asks, thread)
        && is_host(pid, run_id)
    {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

/// The lines a stream sends, as a channel that closes when the stream does.
fn lines(stream: &UnixStream) -> Result<Receiver<Value>> {
    let reader = BufReader::new(stream.try_clone()?);
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in reader.lines() {
            let Ok(line) = line else {
                return;
            };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if send.send(value).is_err() {
                return;
            }
        }
    });
    Ok(lines)
}

fn send(stream: &mut UnixStream, value: &Value) -> std::io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())
}

/// An ask's connection to its conversation's host.
pub struct Host {
    stream: UnixStream,
    lines: Receiver<Value>,
    pid: i32,
    /// How many turns this connection sent, which numbers each turn and its interrupt, so an
    /// interrupt that comes late never cuts the next turn.
    turns: u64,
    run_id: String,
    asks: PathBuf,
    thread: u64,
}

/// What the host answers an open: the session the conversation continues, if any, the provider's
/// name, whether the environment file has a start command, and the run directory's file of what the
/// snapshot's setup printed.
pub struct Opened {
    pub session: Option<Kept>,
    pub provider: String,
    pub start: bool,
    pub setup_log: String,
}

/// How a turn ended, its answer, and the notes the answer starts with.
pub struct TurnEnd {
    pub ended: Ended,
    pub answer: String,
    pub notes: Vec<String>,
}

impl Host {
    /// Connects to the host of conversation thread of run run_id, whose asks folder is asks, starting
    /// one when none runs, until deadline; a host that is closing is waited for, then replaced.
    pub fn connect(run_id: &str, asks: &Path, thread: u64, deadline: Instant) -> Result<Host> {
        let mut gave_up = Instant::now() + HOST_START;
        let mut started = false;
        loop {
            let live = host_info(asks, thread).filter(|(pid, _, _)| is_host(*pid, run_id));
            if let Some((pid, socket, false)) = &live
                && let Ok(stream) = UnixStream::connect(socket)
            {
                return Ok(Host {
                    lines: lines(&stream)?,
                    stream,
                    pid: *pid,
                    turns: 0,
                    run_id: run_id.to_string(),
                    asks: asks.to_path_buf(),
                    thread,
                });
            }
            // Its successor starts once it ends, which frees the conversation's lock.
            let closing = live.as_ref().is_some_and(|(_, _, closing)| *closing);
            if closing {
                gave_up = Instant::now() + HOST_START;
            }
            if proc::stopping() {
                return Err(proc::stopped());
            }
            if Instant::now() >= gave_up.min(deadline) {
                crate::fail!(
                    "whooper-ask: the conversation's host didn't start; see {}",
                    file(asks, thread, "host.log").display()
                )
            }
            // Only once no host runs: one that runs but takes no connection is closing, though
            // host.json may not say so yet, and holds the lock a new host would exit without.
            if !started && live.is_none() {
                spawn_host(run_id, asks, thread)?;
                started = true;
            }
            std::thread::sleep(LOOK);
        }
    }

    /// The next line the host sends, until deadline; None once the host closed the connection.
    fn next(&mut self, until: Instant) -> Result<Option<Value>> {
        loop {
            match self.lines.recv_timeout(LOOK) {
                Ok(value) => return Ok(Some(value)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if proc::stopping() {
                self.signal();
                return Err(proc::stopped());
            }
            if Instant::now() >= until {
                crate::fail!(
                    "whooper-ask: the conversation's host didn't answer in time; see {}",
                    file(&self.asks, self.thread, "host.log").display()
                )
            }
        }
    }

    fn ended(&self) -> Exit {
        Exit::new(
            1,
            format!(
                "whooper-ask: the conversation's host ended without an answer; see {}",
                file(&self.asks, self.thread, "host.log").display()
            ),
        )
    }

    /// Stops the host, which stops the session as it ends.
    pub fn signal(&self) {
        unsafe { libc::kill(self.pid, libc::SIGTERM) };
    }

    /// Opens the conversation for ask n (open's request), until deadline. A host that ends before
    /// it answers, as one does once the message ahead of this one is stopped, never took this one,
    /// which goes to the next host.
    pub fn open(&mut self, request: Value, deadline: Instant) -> Result<Opened> {
        let reply = loop {
            let reply = match send(&mut self.stream, &json!({"open": request})) {
                Ok(()) => self.next(deadline)?,
                Err(_) => None,
            };
            if let Some(reply) = reply {
                break reply;
            }
            *self = Host::connect(&self.run_id, &self.asks, self.thread, deadline)?;
        };
        if let Some(error) = reply["error"].as_str() {
            let code = reply["code"].as_i64().filter(|&c| c > 0).unwrap_or(1) as i32;
            return Err(Exit::new(code, format!("whooper-ask: {error}")));
        }
        let session = (!reply["session"].is_null())
            .then(|| {
                Some(Kept {
                    id: reply["session"]["id"].as_str()?.to_string(),
                    asked_at: reply["session"]["asked_at"].as_i64().unwrap_or(0),
                    drafts: reply["session"]
                        .get("drafts")
                        .cloned()
                        .filter(|d| !d.is_null()),
                })
            })
            .flatten();
        Ok(Opened {
            session,
            provider: reply["provider"].as_str().unwrap_or_default().to_string(),
            start: reply["start"].as_bool().unwrap_or(false),
            setup_log: reply["setup_log"]
                .as_str()
                .unwrap_or("setup.log")
                .to_string(),
        })
    }

    /// Runs a turn (turn's request) until deadline, calling active for each thing the agent does,
    /// and interrupting it once cancel is set, as the watchdog does to restart a stalled agent. A
    /// stop of this command stops the host.
    pub fn turn(
        &mut self,
        request: Value,
        deadline: Instant,
        cancel: &std::sync::atomic::AtomicBool,
        active: &dyn Fn(),
    ) -> Result<TurnEnd> {
        use std::sync::atomic::Ordering;
        let mut request = request;
        self.turns += 1;
        request["seq"] = json!(self.turns);
        request["limit_ms"] = json!(
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64
        );
        send(&mut self.stream, &json!({"turn": request}))?;
        let mut interrupted = false;
        loop {
            match self.lines.recv_timeout(LOOK) {
                Ok(line) => {
                    if line.get("active").is_some() {
                        active();
                    }
                    if let Some(text) = line["status"].as_str() {
                        active();
                        eprintln!("whooper-ask: {text}");
                    }
                    if let Some(end) = line.get("end") {
                        // No room on the provider ends the ask as open's does. (Its exit code is
                        // also agent::DROPPED's, which the ask resumes once online.)
                        if end["how"] == "no_room" {
                            return Err(Exit::new(
                                crate::review::env_place::QUOTA,
                                format!("whooper-ask: {}", end["error"].as_str().unwrap_or("")),
                            ));
                        }
                        return Ok(turn_end(end));
                    }
                }
                Err(RecvTimeoutError::Disconnected) if proc::stopping() => {
                    return Ok(TurnEnd {
                        ended: Ended::Stopped,
                        answer: String::new(),
                        notes: Vec::new(),
                    });
                }
                Err(RecvTimeoutError::Disconnected) => return Err(self.ended()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if proc::stopping() && !interrupted {
                interrupted = true;
                self.signal();
            }
            if cancel.load(Ordering::SeqCst) && !interrupted {
                interrupted = true;
                let _ = send(&mut self.stream, &json!({"interrupt": self.turns}));
            }
            if Instant::now() >= deadline + END_GRACE {
                self.signal();
                return Ok(TurnEnd {
                    ended: Ended::TimedOut,
                    answer: String::new(),
                    notes: Vec::new(),
                });
            }
        }
    }
}

/// The TurnEnd the host's end says.
fn turn_end(end: &Value) -> TurnEnd {
    let code = end["code"].as_i64().unwrap_or(1) as i32;
    let ended = match end["how"].as_str() {
        Some("timed_out") => Ended::TimedOut,
        Some("stopped") => Ended::Stopped,
        _ => Ended::Exited(code),
    };
    if let Some(error) = end["error"].as_str() {
        eprintln!("whooper-ask: {error}");
    }
    TurnEnd {
        ended,
        answer: end["answer"].as_str().unwrap_or_default().to_string(),
        notes: end["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect(),
    }
}

/// Starts the host of conversation thread in a session of its own whose parent, a shell, exits at
/// once, so a stop of this ask never reaches it, its output added to asks/<thread>.host.log.
fn spawn_host(run_id: &str, asks: &Path, thread: u64) -> Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >>\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(file(asks, thread, "host.log"))
        .arg(fsx::me()?)
        .args(["ask", run_id, "--host", &thread.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = proc::spawn(&mut command)?;
    child.wait()?;
    Ok(())
}

/// The conversation a host holds: the AI it runs on, its place on the provider, and its session.
struct Conversation {
    agent: String,
    /// Dropped after the session stops: what of the conversation's the provider still lists goes,
    /// and the host takes itself out of the snapshot's users.
    place: Option<crate::swarm_place::Agent>,
    session: Option<ProviderSession>,
    /// Whether the session resumed from the archive, so the next turn's answer says when the
    /// edits from before didn't carry.
    resumed: bool,
}

impl Conversation {
    fn id(&self) -> String {
        self.session
            .as_ref()
            .map_or(String::new(), |s| s.session.id().to_string())
    }

    /// Stops the session, saving it one last time and deleting its environment, then ends the place.
    fn close(mut self) {
        if let Some(session) = self.session.take()
            && let Err(e) = session.session.stop()
        {
            eprintln!("whooper-ask: the session's last save failed: {e}");
        }
        drop(self.place.take());
    }
}

/// whooper ask <run-id> --host <thread>: holds conversation thread's session until it sits idle past
/// [ask] provider_idle_minutes and a minute, or a stop comes.
pub fn serve(run_id: &str, thread: &str) -> Result<()> {
    let thread: u64 = thread.parse().map_err(|_| {
        Exit::new(
            2,
            format!("whooper-ask: --host takes a conversation's number, not {thread}"),
        )
    })?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, run_id, "whooper-ask")?;
    let asks = run.join("asks");
    let lock = file(&asks, thread, "host.lock");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock)?;
    // Another host serves the conversation.
    let Some(_held) = crate::lock::try_exclusive(&lock)? else {
        return Ok(());
    };
    proc::catch_signals();
    let folder = crate::agent::broker::user_temp_dir().join("whooper-asks");
    fs::create_dir_all(&folder)?;
    let meta = fs::symlink_metadata(&folder)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        crate::fail!(
            "whooper-ask: {} is not a folder of this user's",
            folder.display()
        )
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    let socket = folder.join(format!("{}.sock", crate::agent::broker::random_hex(8)?));
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    fsx::write_file(
        &file(&asks, thread, "host.json"),
        &fsx::pretty(&json!({"pid": std::process::id(), "socket": socket})),
        false,
    )?;
    let work = asks.join(format!("{thread}.host"));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let idle = Duration::from_secs_f64(whooper.limits.provider_idle * 60.0) + HOST_MARGIN;
    let mut host = Served {
        whooper,
        run: &run,
        asks: &asks,
        thread,
        work: &work,
        conversation: None,
        stale: None,
    };
    let mut last = Instant::now();
    while !proc::stopping() {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                if let Err(e) = host.client(stream) {
                    eprintln!("whooper-ask: {}", e.message);
                }
                last = Instant::now();
                // A conversation whose session didn't open has nothing to hold.
                if host.conversation.is_none() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // Past the idle time, or once the run's folder is gone, as a test's is.
                if last.elapsed() >= idle || !asks.is_dir() {
                    break;
                }
                std::thread::sleep(LOOK);
            }
            Err(e) => {
                eprintln!("whooper-ask: the host's socket failed: {e}");
                break;
            }
        }
    }
    drop(listener);
    // Closing while the session stops, so a new message waits for this host to end, which frees the
    // conversation's lock, and starts the next.
    let _ = fsx::write_file(
        &file(&asks, thread, "host.json"),
        &fsx::pretty(&json!({"pid": std::process::id(), "socket": socket, "closing": true})),
        false,
    );
    let _ = fs::remove_file(&socket);
    if let Some(conversation) = host.conversation.take() {
        conversation.close();
    }
    let _ = fs::remove_dir_all(&work);
    if host_info(&asks, thread).is_some_and(|(pid, _, _)| pid == std::process::id() as i32) {
        let _ = fs::remove_file(file(&asks, thread, "host.json"));
    }
    Ok(())
}

/// A host's own: what it serves, and the conversation it holds.
struct Served<'a> {
    /// Whooper's config, with the model a swarm's conversation runs on.
    whooper: Whooper,
    run: &'a Path,
    asks: &'a Path,
    thread: u64,
    work: &'a Path,
    conversation: Option<Conversation>,
    /// The `stale` note the last answer gave, which each save of the environment it is about
    /// brings back.
    stale: Option<String>,
}

impl Served<'_> {
    /// Answers one ask: its open, then each of its turns, a restart of a cut turn included.
    fn client(&mut self, mut stream: UnixStream) -> Result<()> {
        let lines = lines(&stream)?;
        let next = |lines: &Receiver<Value>| loop {
            match lines.recv_timeout(LOOK) {
                Ok(value) => return Some(value),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) if proc::stopping() => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        let Some(open) = next(&lines) else {
            return Ok(());
        };
        let Some(open) = open.get("open") else {
            return Ok(());
        };
        let reply = match self.open(open) {
            Ok(reply) => reply,
            Err(e) => json!({
                "error": e.message.trim_start_matches("whooper-ask: ").trim_start_matches("whooper-swarm: ").trim_start_matches("whooper-review: "),
                "code": e.code,
            }),
        };
        send(&mut stream, &reply)?;
        if reply.get("error").is_some() {
            return Ok(());
        }
        while let Some(line) = next(&lines) {
            let Some(turn) = line.get("turn") else {
                continue;
            };
            let end = self.turn(turn, &lines, &mut stream);
            let _ = send(&mut stream, &json!({"end": end}));
        }
        Ok(())
    }

    /// Opens the conversation for request: its place and session, when the host holds none for the
    /// request's AI, and says which session goes on.
    fn open(&mut self, request: &Value) -> Result<Value> {
        let agent = request["agent"].as_str().unwrap_or_default().to_string();
        let n = request["n"].as_u64().unwrap_or(self.thread);
        let minutes = request["minutes"]
            .as_f64()
            .unwrap_or(self.whooper.limits.ask);
        if let Some(model) = request["model"].as_str() {
            self.whooper.set_agent_setting(&agent, "ask_model", model);
        }
        let whooper = &self.whooper;
        if self
            .conversation
            .as_ref()
            .is_some_and(|c| c.agent != agent || c.session.is_none())
            && let Some(conversation) = self.conversation.take()
        {
            conversation.close();
        }
        let deadline = Instant::now() + Duration::from_secs_f64(minutes * 60.0);
        // The session outlives this message, and each turn comes with its own limit (limit_ms),
        // which the host enforces: eevee's limit for every turn is the longest an ask may have, so
        // a follow-up sent after [ask] timeout_minutes rose isn't cut at this message's.
        let limit = Duration::from_secs_f64(crate::config::MAX_ASK_MINUTES * 60.0);
        if self.conversation.is_none() {
            let record =
                crate::ask::read_ask(&self.asks.join(format!("{n}.json"))).unwrap_or_default();
            let first = crate::ask::read_ask(&self.asks.join(format!("{}.json", self.thread)))
                .unwrap_or_else(|| record.clone());
            let place = crate::ask_place::place(
                whooper,
                self.run,
                &agent,
                &record,
                &first,
                n,
                self.thread,
            )?;
            let Some(chosen) = place.provider else {
                crate::fail!(
                    "whooper-ask: {}",
                    place
                        .why_here
                        .unwrap_or_else(|| "the conversation no longer runs on a provider".into())
                )
            };
            let place_name = chosen.provider.name.clone();
            let resume = kept(self.asks, self.thread, &agent);
            let saved = file(self.asks, self.thread, "workspace");
            fs::create_dir_all(&saved)?;
            let carry = Carry {
                state: state(self.asks, self.thread),
                restore: resume.is_some(),
                saved,
            };
            let staging = self.work.join("place");
            // What the place does before the agent starts, such as setting the review's environment
            // up again, shows among the message's steps, and in its log.
            let steps = self.asks.join(format!("{n}.steps.txt"));
            let progress = |line: &str| {
                eprintln!("whooper-ask: {line}");
                let mut text = fsx::read_text(&steps).unwrap_or_default();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(line);
                let _ = fsx::write_file(&steps, &text, false);
            };
            let placed = match crate::swarm_place::is_agent(&record) {
                true => crate::swarm_place::start(
                    whooper,
                    chosen,
                    &agent,
                    self.run,
                    self.thread,
                    record["swarm"]["angle"].as_str().unwrap_or_default(),
                    &staging,
                    deadline,
                    carry.clone(),
                    &progress,
                )?,
                false => crate::swarm_place::start_ask(
                    whooper,
                    chosen,
                    &agent,
                    self.run,
                    self.thread,
                    &staging,
                    deadline,
                    carry.clone(),
                    &progress,
                )?,
            };
            // A stop saves the session before its environment goes.
            placed.reap_at_end();
            let mut conversation = Conversation {
                agent: agent.clone(),
                place: Some(placed),
                session: None,
                resumed: false,
            };
            let opened = self.open_session(&conversation, request, limit, resume.as_ref());
            let opened = match opened {
                // A session that can't resume starts anew, from the conversation so far; one the
                // provider failed or ran out of time for keeps its archive for the next message.
                Ok(Err(e))
                    if resume.is_some()
                        && !matches!(
                            e.kind,
                            eevee::error::Kind::Sandbox(_) | eevee::error::Kind::Timeout
                        ) =>
                {
                    eprintln!(
                        "whooper-ask: the conversation's session couldn't resume, so a new one starts: {e}"
                    );
                    if let Some(place) = conversation.place.as_mut() {
                        place.step.carry = Some(Carry {
                            restore: false,
                            ..carry
                        });
                    }
                    self.open_session(&conversation, request, limit, None)
                        .map(|o| o.map(|s| (s, false)))
                }
                other => other.map(|o| o.map(|s| (s, resume.is_some()))),
            };
            let (session, resumed) = match opened {
                Ok(Ok(opened)) => opened,
                Ok(Err(e)) => {
                    let missing_cli =
                        (conversation.place.as_ref()).and_then(|place| place.step.missing_cli(&e));
                    conversation.close();
                    // A provider with no room ends the message as a review's agent step does
                    // (env_place::QUOTA), so it can be sent again later.
                    if e.kind == eevee::error::Kind::Sandbox(eevee_sandbox::error::ErrorKind::Quota)
                    {
                        return Err(Exit::new(
                            crate::review::env_place::QUOTA,
                            format!(
                                "whooper-ask: provider {} has no room for the ask agent's environment: {}",
                                place_name, e.message
                            ),
                        ));
                    }
                    // An environment without the agent's CLI says so (env_place::cli_check).
                    if let Some(why) = missing_cli {
                        return Err(Exit::new(1, why));
                    }
                    crate::fail!(
                        "whooper-ask: the conversation's session on the provider didn't open: {e}"
                    )
                }
                Err(e) => {
                    conversation.close();
                    return Err(e);
                }
            };
            conversation.resumed = resumed;
            if !resumed {
                let _ = fs::remove_file(state(self.asks, self.thread));
                let _ = fs::remove_file(file(self.asks, self.thread, "state.json"));
            }
            // eevee gave the agent's user the kept sandbox's /workspace: the copies of the
            // checks there go back to their user (env_place::GIVE_BACK).
            if let Some(place) = conversation.place.as_ref() {
                place.step.give_back(false);
            }
            conversation.session = Some(session);
            self.conversation = Some(conversation);
        }
        let conversation = self.conversation.as_ref().expect("opened above");
        let place = conversation
            .place
            .as_ref()
            .expect("a conversation holds its place");
        let session = match fsx::read_json(&file(self.asks, self.thread, "state.json")) {
            Some(record) if record["agent"] == agent && record["id"] == conversation.id() => {
                json!({
                    "id": conversation.id(),
                    "asked_at": record["asked_at"],
                    "drafts": record["drafts"],
                })
            }
            _ => Value::Null,
        };
        Ok(json!({
            "session": session,
            "provider": place.provider,
            "start": place.start,
            "setup_log": place.setup_log,
        }))
    }

    /// Opens the conversation's session on its place for request, each turn within limit, resuming
    /// resume when given.
    fn open_session(
        &self,
        conversation: &Conversation,
        request: &Value,
        limit: Duration,
        resume: Option<&Kept>,
    ) -> Result<std::result::Result<ProviderSession, eevee::error::Error>> {
        let place = conversation
            .place
            .as_ref()
            .expect("a conversation holds its place");
        let path = |key: &str| PathBuf::from(request[key].as_str().unwrap_or_default());
        let (prompt, answer, prefix) = (path("prompt"), path("answer"), path("prefix"));
        let job = Job::Ask {
            prompt: &prompt,
            answer: &answer,
            prefix: &prefix,
            run: self.run,
            workspace: None,
            resume: None,
            fix: None,
            place: Some(&place.step),
        };
        let whooper = &self.whooper;
        crate::agent::open_provider_session(
            whooper,
            &conversation.agent,
            &job,
            limit,
            file(self.asks, self.thread, "github-reads.jsonl"),
            Duration::from_secs_f64(whooper.limits.provider_idle * 60.0),
            resume.map(|k| k.id.as_str()),
        )
    }

    /// Runs request's turn on the conversation's session, sending the ask its activity, and says how
    /// it ended, for the ask. An interrupt line from the ask, or the ask's leaving, interrupts it; a
    /// stop of the host ends it as stopped.
    fn turn(&mut self, request: &Value, lines: &Receiver<Value>, stream: &mut UnixStream) -> Value {
        let failed =
            |code: i32, error: String| json!({"how": "exited", "code": code, "error": error});
        let Some(conversation) = self.conversation.as_mut() else {
            return failed(1, "the conversation has no session".into());
        };
        let Some(place) = conversation.place.as_ref() else {
            return failed(1, "the conversation has no place".into());
        };
        let provider = place.provider.clone();
        place.touch();
        let path = |key: &str| PathBuf::from(request[key].as_str().unwrap_or_default());
        let (prompt, answer, prefix) = (path("prompt"), path("answer"), path("prefix"));
        let job = Job::Ask {
            prompt: &prompt,
            answer: &answer,
            prefix: &prefix,
            run: self.run,
            workspace: None,
            resume: None,
            fix: None,
            place: Some(&place.step),
        };
        let text = match crate::agent::provider_ask_text(&self.whooper, &conversation.agent, &job) {
            Ok(text) => text,
            Err(e) => return failed(1, e.message),
        };
        let Some(session) = conversation.session.as_ref() else {
            return failed(1, "the conversation has no session".into());
        };
        let session = &session.session;
        let limit = Duration::from_millis(request["limit_ms"].as_u64().unwrap_or(0));
        let deadline = Instant::now() + limit;
        let copies = Copies::start(session.transcript(), &prefix);
        let mut resumed = std::mem::take(&mut conversation.resumed);
        let turn = match session.turn(&text) {
            Ok(turn) => turn,
            Err(e) => {
                copies.stop();
                // A session that can't take a turn opens again at the next message.
                if let Some(conversation) = self.conversation.take() {
                    conversation.close();
                }
                return match e.kind {
                    eevee::error::Kind::Timeout => {
                        json!({"how": "timed_out", "error": e.to_string()})
                    }
                    // A paused session resuming in a new environment: no room ends the message as
                    // open's does, and the archive stays for the next.
                    // Its code is for an ask from before no_room, which reads only the code.
                    eevee::error::Kind::Sandbox(eevee_sandbox::error::ErrorKind::Quota) => json!({
                        "how": "no_room",
                        "code": crate::review::env_place::QUOTA,
                        "error": format!(
                            "provider {provider} has no room for the ask agent's environment: {}",
                            e.message
                        ),
                    }),
                    _ => failed(1, format!("the session couldn't start the turn: {e}")),
                };
            }
        };
        let mut answer_text = String::new();
        let (mut interrupted, mut timed_out, mut gave_up, mut asked_to) =
            (false, false, false, false);
        loop {
            match turn.events().recv_timeout(LOOK) {
                Ok(event) => {
                    let _ = send(stream, &json!({"active": true}));
                    match event {
                        Event::Message { text, .. } => answer_text = text,
                        Event::Status { text } => {
                            if text == "resuming: starting the environment" {
                                resumed = true;
                            }
                            let _ = send(stream, &json!({"status": text}));
                        }
                        // Nobody answers a conversation's approvals on a provider: its level runs
                        // what it runs, and the rest is refused.
                        Event::ApprovalRequested { request_id, .. }
                        | Event::QuestionAsked { request_id, .. } => {
                            let _ = turn.respond(&request_id, Answer::Cancel);
                        }
                        Event::TurnEnded { error, .. } => {
                            gave_up = error.is_some_and(|e| e.contains(crate::agent::GAVE_UP));
                        }
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !interrupted {
                let asked = match lines.try_recv() {
                    Ok(line) => line.get("interrupt").is_some_and(|k| *k == request["seq"]),
                    Err(mpsc::TryRecvError::Disconnected) => true,
                    Err(mpsc::TryRecvError::Empty) => false,
                };
                if asked || proc::stopping() || Instant::now() >= deadline {
                    interrupted = true;
                    timed_out = !asked && !proc::stopping();
                    asked_to = asked;
                    let _ = turn.interrupt();
                }
            }
        }
        copies.stop();
        let reason = turn.wait();
        let (how, code) = match reason {
            _ if timed_out => ("timed_out", 1),
            Ok(EndReason::Completed) => ("exited", 0),
            Ok(EndReason::Interrupted) if proc::stopping() => ("stopped", 1),
            // The ask's watchdog stopped it to start it again, as a TERM did.
            Ok(EndReason::Interrupted) if asked_to => ("exited", 128 + libc::SIGTERM),
            Ok(EndReason::Failed) if gave_up => ("exited", crate::agent::DROPPED),
            Ok(_) => ("exited", 1),
            Err(ref e) if e.kind == eevee::error::Kind::Timeout => ("timed_out", 1),
            Err(_) => ("exited", 1),
        };
        let error = match &reason {
            Ok(EndReason::Completed) => None,
            Ok(other) => Some(format!("the session's turn ended {other:?}")),
            Err(e) => Some(e.to_string()),
        };
        let asked_at = request["asked_at"].as_i64().unwrap_or(0);
        keep(
            self.asks,
            self.thread,
            &conversation.agent,
            session.id(),
            asked_at,
            &request["drafts"],
        );
        let notes = self.notes(resumed);
        let mut end = json!({"how": how, "code": code, "answer": answer_text, "notes": notes});
        if let Some(error) = error {
            end["error"] = json!(error);
        }
        end
    }

    /// The notes an answer starts with: that the edits from before the session's environment last
    /// started didn't carry, when it resumed for this turn and the last save said why in `lost`; and
    /// that the patches no longer applied there (`stale`, which each save of that environment brings
    /// back with a mark of the environment's own, so the first answer after the save that brought it,
    /// and only that, says so).
    fn notes(&mut self, resumed: bool) -> Vec<String> {
        let saved = file(self.asks, self.thread, "workspace");
        let mut notes = Vec::new();
        if let Some(why) = fsx::read_text(&saved.join(ASK_OUTPUTS[3]))
            && resumed
        {
            notes.push(format!(
                "The conversation's edits to the checkouts from before its environment paused didn't carry, so this answer started from the PR's head: {}.",
                why.trim().trim_end_matches('.')
            ));
        }
        if let Some(mark) = fsx::read_text(&saved.join(ASK_OUTPUTS[2]))
            && self.stale.as_deref() != Some(mark.as_str())
        {
            self.stale = Some(mark);
            notes.push(STALE.to_string());
        }
        notes
    }
}

/// The note an answer starts with when the conversation's earlier edits no longer applied as its
/// environment started again.
pub const STALE: &str = "The conversation's earlier edits no longer applied to the review's checkouts when its environment started again, so it went on from the PR's head.";

/// The threads that copy what a turn adds to the session's transcript and error output to the ask's
/// files, as it grows.
struct Copies {
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Copies {
    fn start(transcript: &eevee::once::Transcript, prefix: &Path) -> Copies {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pairs = [
            (
                transcript.raw.clone(),
                with_suffix(prefix, ".transcript.jsonl"),
            ),
            (
                transcript.stderr.clone(),
                with_suffix(prefix, ".stderr.log"),
            ),
        ];
        let threads = pairs
            .into_iter()
            .map(|(from, to)| {
                let done = done.clone();
                let start = fs::metadata(&from).map_or(0, |m| m.len());
                let _ = fs::write(&to, b"");
                std::thread::spawn(move || copy_from(&from, &to, start, &done))
            })
            .collect();
        Copies { done, threads }
    }

    fn stop(self) {
        self.done.store(true, std::sync::atomic::Ordering::SeqCst);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

fn with_suffix(prefix: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", prefix.display()))
}

/// Appends what from holds past offset start to to, as it grows, whole lines at a time, until done,
/// then the rest.
fn copy_from(from: &Path, to: &Path, start: u64, done: &std::sync::atomic::AtomicBool) {
    use std::io::{Read, Seek, SeekFrom};
    let mut at = start;
    loop {
        let last = done.load(std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut file) = fs::File::open(from)
            && file.seek(SeekFrom::Start(at)).is_ok()
        {
            let mut bytes = Vec::new();
            if file.read_to_end(&mut bytes).is_ok() {
                let whole = match last {
                    true => bytes.len(),
                    false => bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1),
                };
                if whole > 0
                    && let Ok(mut out) = fs::OpenOptions::new().append(true).create(true).open(to)
                    && out.write_all(&bytes[..whole]).is_ok()
                {
                    at += whole as u64;
                }
            }
        }
        if last {
            return;
        }
        std::thread::sleep(LOOK);
    }
}
