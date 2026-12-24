//! The GitHub reader of an agent job: Whooper reads GitHub for its agents, which hold no GitHub
//! credential (github::seal).
//!
//! The job's own whooper process, which runs with the user's environment and gh login, starts a
//! Broker before the agent and stops it once the agent ends. The broker listens on a Unix socket in
//! whooper-readers in the user's temporary folder, a folder only the user may open (the state folder's
//! path can pass the 104 bytes macOS lets a socket's path hold), and answers only a request that
//! carries the job's random
//! pass. The agent's programs get both in WHOOPER_GITHUB_READER, as <pass>@<socket>; a variable whose
//! name holds no TOKEN or KEY, which Codex would drop from its shells. `ask-read` and the agents' `gh`,
//! which runs `whooper ask-read github` (github::seal), send their arguments there (forward). The
//! broker runs `whooper ask-read <arguments>` in the user's environment, which refuses all but its
//! allowlisted reads (src/ask_read.rs, src/gh_reads.rs), and sends back its output and exit code as it
//! runs: frames of a tag byte, o for output, e for error output, or x for the exit code, a 4-byte
//! big-endian length, and the bytes. Each request goes on a line of the job's audit log.
//!
//! The pass keeps other jobs' agents and other programs that don't know it out. It is no OS sandbox:
//! an agent's programs run as the user, so one that means to can read another agent's pass from its
//! environment, or the user's login itself (github.rs).

use eevee_os::signals;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fsx::{self, Exit, Result};
use crate::gh_reads::REFUSED;
use crate::proc;

/// The variable that hands an agent's programs the job's broker: <pass>@<socket>, or empty for a
/// program that gets no GitHub reads, as a review's setup script and steps, which run the PR's code.
pub const VAR: &str = "WHOOPER_GITHUB_READER";

/// The ask-read actions the broker runs.
const ACTIONS: [&str; 3] = ["github", "pr", "git"];

/// How long one read may take, above ask-read git's own 5 minutes, so its message shows first.
const LIMIT: Duration = Duration::from_secs(10 * 60);

/// The most output, both streams together, one read may send, such as a big PR's diff.
const MOST_OUTPUT: usize = 64 << 20;

/// The most a request's line may hold.
const MOST_REQUEST: u64 = 1 << 20;

/// A running broker, which stops, with every read it runs, when dropped.
pub struct Broker {
    socket: PathBuf,
    pass: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Broker {
    /// Starts a broker whose reads go on lines of log.
    pub fn start(log: PathBuf) -> std::io::Result<Broker> {
        Broker::start_as(log, false)
    }

    /// Starts a broker for an agent in a provider's environment, which reaches it through eevee's
    /// socket bridge (src/review/env_place.rs). What comes through the bridge is the environment's,
    /// so the broker takes it as untrusted: it answers the same allowlisted reads, but refuses
    /// ask-read pr, whose checkout is on this Mac where the environment can't read it, and its audit
    /// log keeps none of a request's bytes, only which action it asked for and what came of it, since
    /// an agent there may send its login.
    pub fn start_bridged(log: PathBuf) -> std::io::Result<Broker> {
        Broker::start_as(log, true)
    }

    /// The socket the broker listens at.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The job's pass, which a request must carry.
    pub fn pass(&self) -> &str {
        &self.pass
    }

    fn start_as(log: PathBuf, bridged: bool) -> std::io::Result<Broker> {
        let (listener, socket) = private_socket("whooper-readers", true)?;
        let pass = random_hex(32)?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (pass, stop) = (pass.clone(), stop.clone());
            std::thread::spawn(move || serve(listener, pass, log, stop, bridged))
        };
        Ok(Broker {
            socket,
            pass,
            stop,
            thread: Some(thread),
        })
    }

    /// The value of VAR for the job's programs.
    pub fn value(&self) -> String {
        format!("{}@{}", self.pass, self.socket.display())
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept the serving thread waits in.
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.socket);
    }
}

/// A socket of a random name, listening, in folder name of the user's own temporary folder, which
/// only the user can open. With sweep, the sockets in it a SIGKILL left, which nothing answers, go:
/// the check connects to each, so only a folder whose servers take a connection that sends nothing
/// sweeps.
pub(crate) fn private_socket(name: &str, sweep: bool) -> std::io::Result<(UnixListener, PathBuf)> {
    let folder = user_temp_dir().join(name);
    fs::create_dir_all(&folder)?;
    let meta = fs::symlink_metadata(&folder)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return Err(std::io::Error::other(format!(
            "{} is not a folder of this user's",
            folder.display()
        )));
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    for old in fsx::entries(&folder).into_iter().filter(|_| sweep) {
        if old.extension().is_some_and(|e| e == "sock")
            && UnixStream::connect(&old)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
        {
            let _ = fs::remove_file(&old);
        }
    }
    let socket = folder.join(format!("{}.sock", random_hex(8)?));
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    Ok((listener, socket))
}

/// The user's own temporary folder, whatever TMPDIR says, which a review sets for its programs: on
/// macOS the one confstr names, else temp_dir.
pub(crate) fn user_temp_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let mut buffer = vec![0u8; 1024];
        let n = unsafe {
            libc::confstr(
                libc::_CS_DARWIN_USER_TEMP_DIR,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
            )
        };
        if n > 1 && n <= buffer.len() {
            buffer.truncate(n - 1);
            return PathBuf::from(String::from_utf8_lossy(&buffer).into_owned());
        }
    }
    std::env::temp_dir()
}

pub(crate) fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut buffer = vec![0u8; bytes];
    fs::File::open("/dev/urandom")?.read_exact(&mut buffer)?;
    Ok(buffer.iter().map(|b| format!("{b:02x}")).collect())
}

/// Answers each connection in a thread of its own until stop, then waits for them all.
fn serve(listener: UnixListener, pass: String, log: PathBuf, stop: Arc<AtomicBool>, bridged: bool) {
    let log = Arc::new(Mutex::new(log));
    let mut answering: Vec<JoinHandle<()>> = vec![];
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        answering.retain(|t| !t.is_finished());
        let (pass, log, stop) = (pass.clone(), log.clone(), stop.clone());
        answering.push(std::thread::spawn(move || {
            answer(stream, &pass, &log, &stop, bridged)
        }));
    }
    for thread in answering {
        let _ = thread.join();
    }
}

/// Writes one frame, under the stream's lock, so the output's and the error output's frames don't mix.
fn frame(stream: &Mutex<UnixStream>, tag: u8, bytes: &[u8]) -> std::io::Result<()> {
    let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = Vec::with_capacity(bytes.len() + 5);
    all.push(tag);
    all.extend((bytes.len() as u32).to_be_bytes());
    all.extend(bytes);
    stream.write_all(&all)
}

/// Whether the caller closed its end of stream: it sends nothing after its request, so a read that
/// finds the end means it is gone.
fn closed(stream: &UnixStream) -> bool {
    let mut byte = 0u8;
    let n = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            (&mut byte as *mut u8).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    n == 0
}

/// Adds a line to the audit log: the read's arguments, what came of it, its exit code, and how many
/// bytes it sent. A bridged broker's line names only the read's action, when it is one of ACTIONS,
/// in place of its arguments, which hold whatever the environment sent.
#[allow(clippy::too_many_arguments)]
fn audit(
    log: &Mutex<PathBuf>,
    args: &[String],
    bridged: bool,
    result: &str,
    code: i32,
    out: usize,
    err: usize,
) {
    let path = log.lock().unwrap_or_else(|e| e.into_inner());
    let mut line = json!({"at": fsx::utc_stamp(), "args": args, "result": result, "code": code,
        "stdout_bytes": out, "stderr_bytes": err});
    if bridged {
        line.as_object_mut().map(|l| l.remove("args"));
        line["action"] = args
            .first()
            .filter(|a| ACTIONS.contains(&a.as_str()))
            .map_or(Value::Null, |a| json!(a));
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&*path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Reads one request, {"pass": ..., "args": [...]}, and answers it.
fn answer(stream: UnixStream, pass: &str, log: &Mutex<PathBuf>, stop: &AtomicBool, bridged: bool) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    let _ = BufReader::new((&stream).take(MOST_REQUEST)).read_line(&mut line);
    // A connection that sends nothing, as another broker's check for sockets nothing answers.
    if line.is_empty() {
        return;
    }
    let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let args: Vec<String> = request["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let given = request["pass"].as_str().unwrap_or_default();
    let stream = Mutex::new(stream);
    let refuse = |why: &str| {
        let message =
            format!("whooper-ask-read: Whooper's GitHub reader refused the read: {why}\n");
        let _ = frame(&stream, b'e', message.as_bytes());
        let _ = frame(&stream, b'x', &REFUSED.to_be_bytes());
        audit(
            log,
            &args,
            bridged,
            &format!("refused: {why}"),
            REFUSED,
            0,
            message.len(),
        );
    };
    // Compares every byte, however early they differ, so the time taken tells nothing of the pass.
    let same = given.len() == pass.len()
        && given
            .bytes()
            .zip(pass.bytes())
            .fold(0u8, |d, (a, b)| d | (a ^ b))
            == 0;
    if !same {
        return refuse("its pass is not this job's");
    }
    if !args.first().is_some_and(|a| ACTIONS.contains(&a.as_str())) {
        return refuse("it runs only ask-read github, pr, and git");
    }
    if bridged && args[0] == "pr" {
        return refuse(
            "ask-read pr runs only on this Mac, where it checks the PR out, and an agent on a provider can't read that checkout; read the PR's files with ask-read git <owner/repo> show <commit>:<path> instead",
        );
    }
    let me = match fsx::me() {
        Ok(me) => me,
        Err(e) => return refuse(&format!("could not find whooper: {e}")),
    };
    let mut command = Command::new(me);
    command
        .arg("ask-read")
        .args(&args)
        .env_remove(VAR)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let started = eevee_os::process::spawn_in_session(&mut command);
    let mut child = match started {
        Ok(child) => child,
        Err(e) => return refuse(&format!("could not start whooper ask-read: {e}")),
    };
    let sent = Arc::new(AtomicUsize::new(0));
    let gone = Arc::new(AtomicBool::new(false));
    let stream = Arc::new(stream);
    let counts: Vec<Arc<AtomicUsize>> = vec![Arc::default(), Arc::default()];
    let pumps: Vec<JoinHandle<()>> = [
        (
            b'o',
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
        ),
        (
            b'e',
            child
                .stderr
                .take()
                .map(|e| Box::new(e) as Box<dyn Read + Send>),
        ),
    ]
    .into_iter()
    .zip(counts.iter().cloned())
    .filter_map(|((tag, pipe), count)| {
        let mut pipe = pipe?;
        let (stream, sent, gone) = (stream.clone(), sent.clone(), gone.clone());
        Some(std::thread::spawn(move || {
            let mut buffer = vec![0u8; 64 * 1024];
            while let Ok(n) = pipe.read(&mut buffer) {
                if n == 0 || sent.fetch_add(n, Ordering::SeqCst) + n > MOST_OUTPUT {
                    break;
                }
                count.fetch_add(n, Ordering::SeqCst);
                if frame(&stream, tag, &buffer[..n]).is_err() {
                    gone.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }))
    })
    .collect();
    let deadline = Instant::now() + LIMIT;
    let cut = loop {
        if eevee_os::process::exited(child.id()) {
            break None;
        }
        if gone.load(Ordering::SeqCst) || closed(&stream.lock().unwrap_or_else(|e| e.into_inner()))
        {
            break Some("caller gone");
        }
        if stop.load(Ordering::SeqCst) || signals::stopping() {
            break Some("stopped");
        }
        if sent.load(Ordering::SeqCst) > MOST_OUTPUT {
            break Some("too large");
        }
        if Instant::now() >= deadline {
            break Some("timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    proc::stop_tree(child.id() as i32);
    let status = child.wait();
    // A program the read left that holds its output open could keep a pump waiting: give them 2 s.
    let waited = Instant::now();
    while pumps.iter().any(|p| !p.is_finished()) && waited.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    // A read can end before the loop sees its output pass the limit, when its last bytes fit in the pipe.
    let cut = cut.or((sent.load(Ordering::SeqCst) > MOST_OUTPUT).then_some("too large"));
    let mut code = match cut {
        None => status.map(proc::code).unwrap_or(1),
        Some(_) => 1,
    };
    let said = match cut {
        Some("too large") => format!(
            "printed over {} MB, so Whooper stopped it: read less at a time, such as one file or --name-only",
            MOST_OUTPUT >> 20
        ),
        Some("timed out") => format!(
            "ran over {} minutes, so Whooper stopped it",
            LIMIT.as_secs() / 60
        ),
        Some("stopped") => "stopped, since the job that started this agent is ending".into(),
        _ => String::new(),
    };
    if !said.is_empty() {
        let message = format!("whooper-ask-read: the read {said}\n");
        counts[1].fetch_add(message.len(), Ordering::SeqCst);
        if frame(&stream, b'e', message.as_bytes()).is_err() {
            code = 1;
        }
    }
    let _ = frame(&stream, b'x', &code.to_be_bytes());
    let result = match (cut, code) {
        (Some(why), _) => why,
        (None, 0) => "ok",
        (None, REFUSED) => "refused",
        (None, _) => "failed",
    };
    audit(
        log,
        &args,
        bridged,
        result,
        code,
        counts[0].load(Ordering::SeqCst),
        counts[1].load(Ordering::SeqCst),
    );
}

/// Sends args to the broker value names, as `ask-read` and the agents' `gh` do in an agent's program,
/// and prints what the read prints, ending as it ends. An empty value means this program gets no
/// GitHub reads.
pub fn forward(value: &str, args: &[String]) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    match forward_to(value, args, &mut out, &mut err)? {
        0 => Ok(()),
        code => Err(Exit::new(code, "")),
    }
}

/// forward, writing what the read prints to out and err, and returning its exit code, as Whooper's
/// tools do for a chat's agent (src/ask_tools.rs).
pub fn forward_to(
    value: &str,
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    let Some((pass, socket)) = value.split_once('@') else {
        return Err(Exit::new(
            1,
            "whooper-ask-read: Whooper reads GitHub for its agents, and this program gets no such reads: a review's setup and teardown scripts and its steps run the PR's code and get no GitHub access",
        ));
    };
    let mut stream = UnixStream::connect(Path::new(socket)).map_err(|e| {
        Exit::new(
            1,
            format!(
                "whooper-ask-read: Whooper's GitHub reader for this agent is gone ({e}): it runs only while the job that started the agent runs, so this program outlived its job, or the job stopped"
            ),
        )
    })?;
    writeln!(stream, "{}", json!({"pass": pass, "args": args}))?;
    loop {
        let mut head = [0u8; 5];
        if stream.read_exact(&mut head).is_err() {
            return Err(Exit::new(
                1,
                "whooper-ask-read: Whooper's GitHub reader stopped before the read ended, as when the job that started this agent ends",
            ));
        }
        let mut bytes =
            vec![0u8; u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize];
        stream.read_exact(&mut bytes)?;
        match head[0] {
            b'o' => out.write_all(&bytes)?,
            b'e' => err.write_all(&bytes)?,
            b'x' if bytes.len() == 4 => {
                out.flush()?;
                return Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
            }
            _ => {}
        }
    }
}
