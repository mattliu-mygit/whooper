//! Sandboxes kept for follow-ups: a review's sandbox on a provider that stays after the review, for
//! the follow-ups that come next (the fix agent's checks, asks, fixes generated again), and the
//! sandboxes `whooper sandbox run` opens from a repo's dependency store (src/sandbox_check.rs).
//!
//! Each is a record in `<state>/sandboxes/<id>.json`: the provider, the repo, the PR, the review's
//! run or the checkout a check sandbox is for, the commits whose objects its head checkout holds
//! (`have`), when it was last active, and the processes that use it now (`users`). Activity is a
//! follow-up that starts there, a check that runs there, or an ask's message. A keeper,
//! `whooper sandbox-keeper <id>`, a process of its own that outlives whoever kept the sandbox,
//! deletes it after `[review] sandbox_keep_minutes` with no activity and no user, running the repo's
//! teardown command first, or once its lifetime on the provider (KEEP_LIFETIME at most, the
//! provider's longest at most) is about to end. A review that is removed or marked done has its
//! kept sandbox deleted at once (`whooper sandbox-keeper --run <id>`).
//!
//! A crash or a restart can't leave one behind: the provider ends each at its lifetime; whooper run
//! starts `whooper sandbox-keeper --sweep` as it starts and at each round, which deletes what is
//! past its time, starts a keeper for each record whose keeper is gone, and deletes the
//! environments labelled as check sandboxes that no record names; and whooper clean leaves alone
//! only the environments a record names while it holds them.
//!
//! Before a follow-up uses a kept sandbox (reset), what the one before it left there goes: the
//! processes of its user (a check's runs as a user of its own, an ask's agent as eevee's agent
//! user, the review's steps each as their own), and, for an ask, its edits to the checkouts; the
//! build caches and the store's dependencies stay. When the follow-up is another than the last, the
//! repo's teardown command and then its start command run again, so a database starts as the
//! review's did.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eevee_env::runner::{self, Command as EnvCommand, Hooks, Runner};
use eevee_sandbox::client::Provider;
use eevee_sandbox::error::Error as SandboxError;
use eevee_sandbox::types::EnvironmentId;
use serde_json::{Value, json};

use crate::fsx::{self, Object, Result};
use crate::proc;

/// The folder of the records, in Whooper's state.
pub const DIR: &str = "sandboxes";
/// How long past the review's own use, or from its open for a check sandbox, a kept sandbox may
/// live on its provider at most, which bounds what a sandbox whose keeper and records were all lost
/// costs.
pub const KEEP_LIFETIME: Duration = Duration::from_secs(3 * 3600);
/// The lifetime a sandbox must have left for a follow-up to start there, beyond the follow-up's own
/// limit; a keeper deletes one with less than this left.
pub const LEFT_MARGIN: Duration = Duration::from_secs(5 * 60);
/// How long a check waits for a review that is ending to keep its sandbox (pending).
pub const PENDING_WAIT: Duration = Duration::from_secs(5 * 60);
/// How often a keeper looks at its record.
const KEEPER_LOOK: Duration = Duration::from_millis(500);
/// The keepers' and sweeps' log, in DIR.
const LOG: &str = "keeper.log";

/// The kinds of kept sandboxes: a review's, kept for its follow-ups, and one `whooper sandbox run`
/// opened.
pub const REVIEW: &str = "review";
pub const CHECK: &str = "check";

/// A span of seconds in words: "42 s" below two minutes, else "3.5 minutes".
pub fn span(seconds: f64) -> String {
    match seconds < 120.0 {
        true => format!("{} s", fsx::number((seconds * 10.0).round() / 10.0)),
        false => format!("{} minutes", fsx::number((seconds / 6.0).round() / 10.0)),
    }
}

/// The time now, in Unix milliseconds, as the records keep it.
pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub fn folder(state: &Path) -> PathBuf {
    state.join(DIR)
}

/// The file of record id: its characters but letters, digits, `-`, and `_` replaced.
fn path(state: &Path, id: &str) -> PathBuf {
    let name: String = id
        .chars()
        .map(
            |c| match c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                true => c,
                false => '_',
            },
        )
        .collect();
    folder(state).join(format!("{name}.json"))
}

/// Holds the records' folder's flock while it lives, so of two processes changing a record the
/// second reads what the first wrote.
fn hold(state: &Path) -> Result<crate::lock::Flock> {
    let folder = folder(state);
    fs::create_dir_all(&folder)?;
    Ok(crate::lock::folder(&folder)?)
}

/// Every record, but those that can't be read.
pub fn all(state: &Path) -> Vec<Object> {
    fsx::entries(&folder(state))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fsx::read_object(&p))
        .filter(|r| r.get("id").is_some_and(Value::is_string))
        .collect()
}

pub fn read(state: &Path, id: &str) -> Option<Object> {
    fsx::read_object(&path(state, id))
}

fn write(state: &Path, record: &Object) -> Result<()> {
    let id = str(record, "id");
    eevee_os::fs::write_atomic(
        &path(state, id),
        fsx::pretty(&json!(record)).as_bytes(),
        0o600,
    )?;
    Ok(())
}

fn remove(state: &Path, id: &str) {
    let _ = fs::remove_file(path(state, id));
    let _ = fs::remove_file(keeper_lock(state, id));
}

/// A text field of record, empty when it has none.
pub fn str<'a>(record: &'a Object, key: &str) -> &'a str {
    record.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn int(record: &Object, key: &str) -> i64 {
    record.get(key).and_then(Value::as_i64).unwrap_or_default()
}

/// Whether process pid lives.
fn alive(pid: i64) -> bool {
    // SAFETY: kill with signal 0 only asks whether the process exists.
    pid > 0 && pid <= i32::MAX as i64 && unsafe { libc::kill(pid as i32, 0) } == 0
}

/// The users of record that still live: each `{pid, what, follow_up}`.
pub fn users(record: &Object) -> Vec<Value> {
    record
        .get("users")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|u| u["pid"].as_i64().is_some_and(alive))
        .cloned()
        .collect()
}

/// When record's sandbox is due to go: keep_ms after its last activity.
fn due(record: &Object) -> i64 {
    int(record, "active_at") + int(record, "keep_ms")
}

/// Whether record's sandbox still has more than need of its lifetime left, and isn't going.
pub fn lasts(record: &Object, need: Duration) -> bool {
    record.get("deleting") != Some(&Value::Bool(true))
        && int(record, "expires_at") - now_ms() > (need + LEFT_MARGIN).as_millis() as i64
}

/// Writes record, a sandbox kept from now, and starts its keeper.
pub fn keep(state: &Path, mut record: Object) -> Result<()> {
    record.insert("active_at".into(), json!(now_ms()));
    record.entry("users").or_insert_with(|| json!([]));
    {
        let _held = hold(state)?;
        write(state, &record)?;
    }
    spawn(state, &[str(&record, "id").to_string()]);
    Ok(())
}

/// Marks record id active now.
pub fn touch(state: &Path, id: &str) {
    let Ok(_held) = hold(state) else {
        return;
    };
    if let Some(mut record) = read(state, id) {
        record.insert("active_at".into(), json!(now_ms()));
        let _ = write(state, &record);
    }
}

/// Changes record id under the folder's flock; false when there is none.
pub fn change(state: &Path, id: &str, change: impl FnOnce(&mut Object)) -> bool {
    let Ok(_held) = hold(state) else {
        return false;
    };
    let Some(mut record) = read(state, id) else {
        return false;
    };
    change(&mut record);
    write(state, &record).is_ok()
}

/// A process's use of a kept sandbox, from lease until dropped: while it lives, the keeper
/// deletes nothing; its end counts as activity.
pub struct Lease {
    state: PathBuf,
    pub id: String,
    pub record: Object,
    /// The follow-up the lease was for before this one, and whether this one is another.
    pub last_follow_up: String,
}

impl Lease {
    /// Whooper's state folder, which holds the record.
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// Whether the follow-up before this one was another, or the review itself: the repo's
    /// services then start again (reset).
    pub fn new_follow_up(&self, follow_up: &str) -> bool {
        self.last_follow_up != follow_up
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let me = std::process::id() as i64;
        change(&self.state, &self.id, |record| {
            if let Some(Value::Array(users)) = record.get_mut("users") {
                users.retain(|u| {
                    u["pid"].as_i64() != Some(me) && u["pid"].as_i64().is_some_and(alive)
                });
            }
            record.insert("active_at".into(), json!(now_ms()));
        });
    }
}

/// What a lease asks for: the kind of use (`check` or `ask`), the follow-up it is part of, and
/// whether another live user of the same kind keeps it out.
pub struct Want<'a> {
    pub what: &'a str,
    pub follow_up: &'a str,
    pub alone: bool,
    /// How long it needs the sandbox.
    pub need: Duration,
}

/// The outcome of try_lease.
pub enum Leased {
    Got(Lease),
    /// A sandbox fits, but another user of the same kind holds it.
    Busy,
    None,
}

/// Leases the first kept sandbox that fits pick and still lasts want.need, as this process, for
/// want, and marks it active.
pub fn try_lease(state: &Path, pick: &dyn Fn(&Object) -> bool, want: &Want) -> Result<Leased> {
    let _held = hold(state)?;
    let mut busy = false;
    for mut record in all(state) {
        if !pick(&record) || !lasts(&record, want.need) || str(&record, "id").starts_with(OPENING) {
            continue;
        }
        let users = users(&record);
        if want.alone && users.iter().any(|u| u["what"] == want.what) {
            busy = true;
            continue;
        }
        let last = str(&record, "follow_up").to_string();
        let mut users = users;
        users.push(
            json!({"pid": std::process::id(), "what": want.what, "follow_up": want.follow_up}),
        );
        record.insert("users".into(), json!(users));
        record.insert("active_at".into(), json!(now_ms()));
        record.insert("follow_up".into(), json!(want.follow_up));
        write(state, &record)?;
        return Ok(Leased::Got(Lease {
            state: state.to_path_buf(),
            id: str(&record, "id").to_string(),
            record,
            last_follow_up: last,
        }));
    }
    Ok(match busy {
        true => Leased::Busy,
        false => Leased::None,
    })
}

/// The record of a sandbox being opened, which counts against the cap until its environment is
/// created, by its process ID.
pub const OPENING: &str = "opening-";

/// Writes the record of a check sandbox this process is opening, record, under a placeholder id,
/// once fewer than cap sandboxes and reviews use the provider: counting the reviews running now
/// (running) and the check sandboxes kept, placeholders included. Says once why it waits.
pub fn claim_slot(
    state: &Path,
    mut record: Object,
    cap: usize,
    running: &dyn Fn() -> usize,
    say: &dyn Fn(&str),
) -> Result<String> {
    let id = format!("{OPENING}{}", std::process::id());
    let mut said = false;
    loop {
        {
            let _held = hold(state)?;
            let checks = checks(state);
            let reviews = running();
            if reviews + checks < cap {
                record.insert("id".into(), json!(id));
                record.insert("active_at".into(), json!(now_ms()));
                record.insert(
                    "users".into(),
                    json!([{"pid": std::process::id(), "what": "check"}]),
                );
                write(state, &record)?;
                return Ok(id);
            }
            if !said {
                say(&format!(
                    "waiting for a slot on the provider: {} and {} use [review] provider_parallel = {cap}",
                    fsx::plural(reviews, "review", "reviews"),
                    fsx::plural(checks, "check sandbox", "check sandboxes"),
                ));
                said = true;
            }
        }
        proc::check()?;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Gives the placeholder `from` the id of the environment it opened, keeping its users.
pub fn opened(state: &Path, from: &str, id: &str, expires_at: i64) -> Result<Object> {
    let _held = hold(state)?;
    let mut record = read(state, from).unwrap_or_default();
    record.insert("id".into(), json!(id));
    record.insert("expires_at".into(), json!(expires_at));
    record.insert("active_at".into(), json!(now_ms()));
    write(state, &record)?;
    remove(state, from);
    Ok(record)
}

/// Drops a placeholder whose open failed.
pub fn drop_opening(state: &Path, id: &str) {
    if let Ok(_held) = hold(state) {
        remove(state, id);
    }
}

/// How many check sandboxes are kept or being opened, which count against [review]
/// provider_parallel with the reviews: placeholders whose process is gone don't count.
pub fn checks(state: &Path) -> usize {
    all(state)
        .iter()
        .filter(|r| str(r, "kind") == CHECK)
        .filter(|r| !str(r, "id").starts_with(OPENING) || !users(r).is_empty())
        .filter(|r| r.get("deleting") != Some(&Value::Bool(true)))
        .count()
}

/// The file a review that will keep its sandbox writes while it ends, before its fix agent may
/// run a check (pending).
fn pending_path(state: &Path, repo: &str, pr: i64) -> PathBuf {
    folder(state).join(format!("pending-{}-{pr}", repo.replace('/', "-")))
}

/// Says that the review of repo#pr, this process, keeps its sandbox once it ends: a check for
/// that PR meanwhile waits for it (wait_pending) rather than open a sandbox of its own.
pub fn pending(state: &Path, repo: &str, pr: i64) {
    let _ = fs::create_dir_all(folder(state));
    let _ = fs::write(
        pending_path(state, repo, pr),
        std::process::id().to_string(),
    );
}

pub fn clear_pending(state: &Path, repo: &str, pr: i64) {
    let file = pending_path(state, repo, pr);
    if fsx::read_text(&file).is_some_and(|t| t.trim() == std::process::id().to_string()) {
        let _ = fs::remove_file(file);
    }
}

/// Waits, up to PENDING_WAIT, while the review of repo#pr that keeps its sandbox still ends;
/// says once that it waits.
pub fn wait_pending(state: &Path, repo: &str, pr: i64, say: &dyn Fn(&str)) -> Result<()> {
    let file = pending_path(state, repo, pr);
    let until = Instant::now() + PENDING_WAIT;
    let mut said = false;
    while let Some(pid) = fsx::read_text(&file).and_then(|t| t.trim().parse::<i64>().ok()) {
        if !alive(pid) || Instant::now() >= until {
            let _ = fs::remove_file(&file);
            break;
        }
        if !said {
            say("waiting for the review to hand its sandbox over");
            said = true;
        }
        proc::check()?;
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// The file whose flock a sandbox's keeper holds while it runs.
fn keeper_lock(state: &Path, id: &str) -> PathBuf {
    path(state, id).with_extension("keeper")
}

/// Appends line to the keepers' log, after the time, as a keeper writes its own: for what another
/// command did to a kept sandbox, such as whooper processes deleting one.
pub fn log(state: &Path, line: &str) {
    use std::io::Write;
    let _ = fs::create_dir_all(folder(state));
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder(state).join(LOG))
    {
        let _ = writeln!(file, "{} {line}", fsx::utc_stamp());
    }
}

/// Starts `whooper sandbox-keeper <args>` in a session of its own, which outlives this process,
/// its output going to the records' log.
pub fn spawn(state: &Path, args: &[String]) {
    let Ok(me) = fsx::me() else {
        return;
    };
    let _ = fs::create_dir_all(folder(state));
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >>\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(folder(state).join(LOG))
        .arg(me)
        .arg("sandbox-keeper")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(mut child) = proc::spawn(&mut command) {
        let _ = child.wait();
    }
}

/// Starts a sweep (sweep) in a process of its own when any record is there, so whooper run and
/// its rounds never wait on a provider for it; with list, the sweep also deletes the environments
/// labelled as check sandboxes that no record names, which needs the provider even without records.
pub fn sweep_later(state: &Path, list: bool) {
    let any = !all(state).is_empty();
    let listed = list && crate::config::provider_for("review").is_ok_and(|p| p.is_some());
    if any || listed {
        let mut args = vec!["--sweep".to_string()];
        if list {
            args.push("--list".into());
        }
        spawn(state, &args);
    }
}

/// The labels of a check sandbox of Whooper's with owner, for its checkout's key.
pub fn check_labels(owner: &str, key: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("owner".to_string(), owner.to_string()),
        ("product".to_string(), "whooper".to_string()),
        ("job".to_string(), "check".to_string()),
        ("check".to_string(), key.to_string()),
    ])
}

/// What a check's open does with the environment it creates (KeptHooks::created).
pub type Created = Box<dyn Fn(&EnvironmentId) + Send + Sync>;

/// What a runner of a kept sandbox tells: its labels, a stop, and its log's lines.
pub struct KeptHooks {
    pub labels: BTreeMap<String, String>,
    /// Records an environment the runner creates, as a check's open does.
    pub created: Option<Created>,
    pub command: &'static str,
}

impl Hooks for KeptHooks {
    fn labels(&self, _role: runner::Role) -> runner::Labels {
        self.labels.clone()
    }

    fn stopped(&self) -> bool {
        proc::stopping()
    }

    fn created(&self, id: &EnvironmentId, _role: runner::Role) {
        if let Some(created) = &self.created {
            created(id);
        }
    }

    fn deleted(&self, id: &EnvironmentId, result: std::result::Result<(), &SandboxError>) {
        if let Err(e) = result {
            eprintln!(
                "{}: couldn't delete environment {}: {e}",
                self.command, id.0
            );
        }
    }

    fn say(&self, line: &str) {
        eprintln!("{}: {line}", self.command);
    }
}

/// The runner of record's sandbox, with its repo's environment file, or None when the provider
/// or the file is gone; resources replaces the file's work resources, as a check sandbox's.
pub fn runner_of(provider: Arc<Provider>, record: &Object, hooks: KeptHooks) -> Option<Runner> {
    let repo = str(record, "repo");
    let path = crate::environment_file::path_of(repo).ok()?;
    let environment = crate::environment_file::read(&path).ok()?;
    Some(
        Runner::new(
            provider,
            str(record, "provider").to_string(),
            environment.file,
            eevee::spec::SNAPSHOT_FOLDER,
            Arc::new(hooks),
        )
        .part_size(crate::review::env_place::put_part())
        .start_limit(eevee::spec::DEFAULT_SETUP_TIMEOUT),
    )
}

/// The variables record's sandbox's commands go without: the agent's login secret it holds.
pub fn unset(record: &Object) -> Vec<String> {
    record
        .get("secret")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default()
}

/// Deletes record's sandbox: the repo's teardown command first, unless it is a stop's, then the
/// environment, then the record. Says what it did.
fn delete(state: &Path, record: &Object, provider: &Arc<Provider>, why: &str) {
    let id = str(record, "id").to_string();
    let hooks = KeptHooks {
        labels: BTreeMap::new(),
        created: None,
        command: "whooper-sandbox-keeper",
    };
    match runner_of(Arc::clone(provider), record, hooks) {
        Some(runner) => {
            if !proc::stopping() {
                runner.teardown(
                    &EnvironmentId(id.clone()),
                    &unset(record),
                    crate::review::env_place::TEARDOWN_LIMIT,
                );
            }
            runner.delete(&EnvironmentId(id.clone()));
        }
        None => {
            let _ = provider.delete(&EnvironmentId(id.clone()));
        }
    }
    if let Ok(_held) = hold(state) {
        remove(state, &id);
    }
    eprintln!(
        "{} whooper-sandbox-keeper: deleted the {} sandbox {id} of {}{}: {why}",
        fsx::utc_stamp(),
        str(record, "kind"),
        str(record, "repo"),
        match record.get("pr").and_then(Value::as_i64) {
            Some(pr) => format!("#{pr}"),
            None => String::new(),
        }
    );
}

/// Why record's sandbox should go now, if it should: past its time with no user, or near the end
/// of its lifetime.
fn overdue(record: &Object) -> Option<String> {
    if str(record, "id").starts_with(OPENING) {
        return None;
    }
    if int(record, "expires_at") - now_ms() <= LEFT_MARGIN.as_millis() as i64 {
        return Some("its lifetime on the provider is about to end".into());
    }
    if users(record).is_empty() && now_ms() >= due(record) {
        return Some(format!(
            "no follow-up used it for {}",
            span(int(record, "keep_ms") as f64 / 1000.0)
        ));
    }
    None
}

/// Takes record id for deleting, under the flock, when it is overdue or forced: marks it so no
/// lease takes it meanwhile. Gives the record and why.
fn take_for_delete(state: &Path, id: &str, forced: Option<&str>) -> Option<(Object, String)> {
    let _held = hold(state).ok()?;
    let mut record = read(state, id)?;
    let why = match forced {
        Some(why) => why.to_string(),
        None => overdue(&record)?,
    };
    record.insert("deleting".into(), json!(true));
    write(state, &record).ok()?;
    Some((record, why))
}

/// The provider of record, started.
fn provider_of(record: &Object) -> Option<Arc<Provider>> {
    let spec = crate::config::provider_named(str(record, "provider")).ok()??;
    crate::review::env_place::spawn(&spec).ok().map(Arc::new)
}

/// whooper sandbox-keeper <id> | --sweep [--list] | --run <run-id>: keeps one sandbox until it is
/// due; sweeps every record; or deletes the sandbox a review's run keeps.
pub fn keeper_command(args: &[String]) -> Result<()> {
    let state = crate::config::state_dir()?;
    match args.first().map(String::as_str) {
        Some("--sweep") => sweep(&state, args.iter().any(|a| a == "--list")),
        Some("--run") => {
            let run_id = args.get(1).cloned().unwrap_or_default();
            end_run(&state, &run_id, "its review was removed or marked done");
            Ok(())
        }
        Some(id) if !id.starts_with("--") => keeper(&state, id),
        _ => crate::fail!("usage: whooper sandbox-keeper <id> | --sweep [--list] | --run <run-id>"),
    }
}

/// Keeps sandbox id: holds its keeper lock, so one keeper runs a sandbox, and deletes it once
/// overdue; ends once its record is gone.
fn keeper(state: &Path, id: &str) -> Result<()> {
    proc::ignore_signals();
    let lock = keeper_lock(state, id);
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock)?;
    let Some(_held) = crate::lock::try_exclusive(&lock)? else {
        return Ok(());
    };
    loop {
        let Some(record) = read(state, id) else {
            let _ = fs::remove_file(&lock);
            return Ok(());
        };
        if overdue(&record).is_some()
            && let Some((record, why)) = take_for_delete(state, id, None)
        {
            match provider_of(&record) {
                Some(provider) => delete(state, &record, &provider, &why),
                None => {
                    eprintln!(
                        "whooper-sandbox-keeper: provider {} isn't in eevee's config, so its sandbox {id} ends with its lifetime",
                        str(&record, "provider")
                    );
                    if let Ok(_held) = hold(state) {
                        remove(state, id);
                    }
                }
            }
            return Ok(());
        }
        std::thread::sleep(KEEPER_LOOK);
    }
}

/// Deletes the sandbox the review run_id keeps, if any, for why.
pub fn end_run(state: &Path, run_id: &str, why: &str) {
    for record in all(state) {
        if str(&record, "run_id") != run_id || str(&record, "kind") != REVIEW {
            continue;
        }
        if let Some((record, why)) = take_for_delete(state, str(&record, "id"), Some(why))
            && let Some(provider) = provider_of(&record)
        {
            delete(state, &record, &provider, &why);
        }
    }
}

/// Starts `whooper sandbox-keeper --run <run_id>` when the review run_id keeps a sandbox.
pub fn end_run_later(state: &Path, run_id: &str) {
    if all(state).iter().any(|r| str(r, "run_id") == run_id) {
        spawn(state, &["--run".to_string(), run_id.to_string()]);
    }
}

/// Deletes each overdue sandbox, drops placeholders whose process is gone, and starts a keeper for
/// each record whose keeper is gone; with list, deletes the environments of Whooper's labelled as
/// check sandboxes that no record names.
fn sweep(state: &Path, list: bool) -> Result<()> {
    proc::ignore_signals();
    let records = all(state);
    let mut providers: BTreeMap<String, Option<Arc<Provider>>> = BTreeMap::new();
    for record in &records {
        let id = str(record, "id");
        if id.starts_with(OPENING) {
            if users(record).is_empty()
                && let Ok(_held) = hold(state)
            {
                remove(state, id);
            }
            continue;
        }
        if overdue(record).is_some() {
            if let Some((record, why)) = take_for_delete(state, id, None) {
                let name = str(&record, "provider").to_string();
                let provider = providers
                    .entry(name)
                    .or_insert_with(|| provider_of(&record))
                    .clone();
                if let Some(provider) = provider {
                    delete(state, &record, &provider, &why);
                }
            }
            continue;
        }
        let lock = keeper_lock(state, id);
        let free = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&lock)
            .ok()
            .and_then(|_| crate::lock::try_exclusive(&lock).ok().flatten())
            .is_some();
        if free {
            spawn(state, &[id.to_string()]);
        }
    }
    if list {
        let owner = crate::review::env_place::owner(state);
        let Some(spec) = crate::config::provider_for("review")? else {
            return Ok(());
        };
        let provider = crate::review::env_place::spawn(&spec)?;
        let labels = BTreeMap::from([
            ("owner".to_string(), owner),
            ("product".to_string(), "whooper".to_string()),
            ("job".to_string(), "check".to_string()),
        ]);
        let named: Vec<String> = all(state)
            .iter()
            .map(|r| str(r, "id").to_string())
            .collect();
        for env in provider.list(&labels).unwrap_or_default() {
            if !named.contains(&env.id.0) {
                let _ = provider.delete(&env.id);
                eprintln!(
                    "{} whooper-sandbox-keeper: deleted check sandbox {}, which no record names",
                    fsx::utc_stamp(),
                    env.id.0
                );
            }
        }
    }
    Ok(())
}

/// The ids of the sandboxes kept now, which whooper clean leaves alone.
pub fn kept_ids(state: &Path) -> Vec<String> {
    all(state)
        .iter()
        .filter(|r| overdue(r).is_none())
        .map(|r| str(r, "id").to_string())
        .collect()
}

/// Stops, as root, what follow-ups before this one left running in the sandbox, without its
/// login, in /workspace: every process of each of users.
pub fn stop_users(env: &runner::Env, unset: &[String], users: &[u32]) {
    for &user in users {
        let command = EnvCommand::new(eevee::user::stop_user(user))
            .cwd("/")
            .without(unset);
        let _ = env.printed(
            &command,
            Instant::now() + crate::review::env_step::ASK_LIMIT,
            "stop what an earlier follow-up left running",
        );
    }
}

/// Puts the head and merge base checkouts in /workspace back as the review left them for its
/// follow-ups: what is committed at their HEAD, with what the setup changed in tracked files, and
/// what git didn't track as the sandbox opened, which holds the installed dependencies; what an
/// earlier follow-up added or changed goes. Ignored files, such as build caches, stay.
pub const RESET_CHECKOUTS: &str = r#"g() { git -c safe.directory='*' "$@"; }
for c in head base; do
  [ -e "$c/.git" ] || continue
  g -C "$c" reset -q --hard HEAD || exit 1
  ch="$PWD/.whooper-steps/changed-$c"
  if [ -s "$ch" ]; then g -C "$c" apply --binary "$ch" || exit 1; fi
  list="$PWD/.whooper-steps/untracked-$c"
  set --
  if [ -f "$list" ]; then
    while IFS= read -r p; do p=${p%/}; [ -n "$p" ] && set -- "$@" -e "/$p"; done < "$list"
  fi
  g -C "$c" clean -fdq "$@" || exit 1
done"#;

/// Readies sandbox `record` for the follow-up `follow_up`: stops what the users in `stop` left
/// running; with `checkouts`, puts the checkouts back (RESET_CHECKOUTS); and, when the follow-up
/// before was another (or the review, which held the start command until it ended), runs the
/// repo's teardown command, then its start command, so its services start afresh. Says what
/// failed; a failure leaves the follow-up to run as things are.
pub fn reset(
    runner: &Runner,
    record: &Object,
    lease: &Lease,
    follow_up: &str,
    stop: &[u32],
    checkouts: bool,
    command: &str,
) {
    let id = EnvironmentId(str(record, "id").to_string());
    let env = runner.env(&id, "the kept sandbox");
    let unset = unset(record);
    let fresh = lease.new_follow_up(follow_up);
    let stop: Vec<u32> = match fresh {
        // The first follow-up after the review stops what any of the review's users left.
        true if lease.last_follow_up.is_empty() => {
            let mut all = vec![eevee::user::AGENT_ID];
            all.extend(crate::review::env_step::all_step_users());
            all
        }
        _ => stop.to_vec(),
    };
    stop_users(&env, &unset, &stop);
    if checkouts {
        let command_line = EnvCommand::sh(RESET_CHECKOUTS, Vec::<String>::new()).without(&unset);
        match env.printed(
            &command_line,
            Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
            "put the checkouts back",
        ) {
            Ok((0, _)) => {}
            Ok((code, printed)) => eprintln!(
                "{command}: putting the kept sandbox's checkouts back exited {code}: {}",
                printed.trim()
            ),
            Err(e) => eprintln!("{command}: couldn't put the kept sandbox's checkouts back: {e}"),
        }
    }
    if fresh
        && users(record)
            .iter()
            .all(|u| u["pid"].as_i64() == Some(std::process::id() as i64))
    {
        let file = runner.file();
        if file.teardown.is_some() {
            runner.teardown(&id, &unset, crate::review::env_place::TEARDOWN_LIMIT);
        }
        if let Some(start) = &file.start
            && let Err(e) = env.run_start(start, &unset)
        {
            eprintln!("{command}: {e}");
        }
    }
}

/// Deletes sandbox id now, for why, unless a user other than this process holds it: false then,
/// or when there is no such record.
pub fn delete_now(state: &Path, id: &str, why: &str) -> bool {
    let me = std::process::id() as i64;
    if read(state, id).is_some_and(|r| users(&r).iter().any(|u| u["pid"].as_i64() != Some(me))) {
        return false;
    }
    let Some((record, why)) = take_for_delete(state, id, Some(why)) else {
        return false;
    };
    match provider_of(&record) {
        Some(provider) => delete(state, &record, &provider, &why),
        None => {
            if let Ok(_held) = hold(state) {
                remove(state, id);
            }
        }
    }
    true
}
