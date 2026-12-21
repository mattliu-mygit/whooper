//! The steps of a review on a provider that run the PR's code (test-gaps, mutation, examples), and the
//! connections step, whose language servers load it, each in an environment of its own from the
//! setup's snapshot (src/review/env_place.rs), as on this Mac they run in the review's checkouts.
//!
//! The review starts `whooper step <name>` on this Mac, as for a review here, with VAR holding the
//! StepPlace and TMPDIR a scratch folder of the step's own. The step reads the run directory and the
//! checkouts' committed files on this Mac, which hold what the environment's checkouts hold, and runs
//! every command it would run in a checkout (go, gremlins, a package's test runner) in the
//! environment instead (Remote::run), which it makes from the snapshot when it runs its first command,
//! then runs the repo's start command in. Paths travel both ways: this Mac's checkouts and scratch
//! folder are /workspace/head, /workspace/base, and SCRATCH_AT in a command's arguments, folder, and
//! variables, and in the scratch folder's files, which go in before each command and come back after
//! it, with the environment's paths in their text and in what the command printed read as this Mac's.
//! Which program runs, and whether a test runner or a package is installed, are asked of the
//! environment too. A server spoken to while it runs, such as gopls, starts there with its stdin open
//! (start), and only its folder, arguments, and variables have their paths mapped.
//! Once the step ends (end), the repo's teardown command runs there, and the environment goes. A
//! failure of the provider's is the step's, which the review goes on without, as for any step.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eevee_sandbox::client::{Provider, Running};
use eevee_sandbox::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Resources, Stream,
};
use serde_json::{Value, json};

use super::env_place::{self, BASE_AT, HEAD_AT};
use crate::fsx::Result;
use crate::proc;

/// The variable that holds a step's StepPlace.
pub const VAR: &str = "WHOOPER_STEP_PLACE";
/// Where the step's scratch folder is in its environment.
const SCRATCH_AT: &str = "/tmp/whooper-scratch";
/// How long a step's environment may live: the longest step's limit (mutation's 15 minutes), the
/// time creating it may take, and the margin.
const LIFETIME: Duration = Duration::from_secs(15 * 60 + 10 * 60 + 5 * 60);
/// How long a question asked of the environment, such as where a program is, may take.
const ASK_LIMIT: Duration = Duration::from_secs(60);
/// The repo's start command, run in /workspace as `sh -c START sh <start>`: what it leaves running,
/// such as a database, keeps running, and its output goes to a file, of which the last lines are
/// printed when it fails.
const START: &str = r#"log=$(mktemp) || exit 125
eval "$1" </dev/null >"$log" 2>&1
status=$?
[ "$status" = 0 ] || tail -c 2000 "$log"
rm -f "$log"
exit $status"#;

/// What a step needs of the review's place to make its environment.
#[derive(Clone, Debug)]
pub struct StepPlace {
    /// The provider's name in eevee's config.
    pub provider: String,
    pub image: String,
    /// The environment's CPUs and memory, the environment file's.
    pub resources: Resources,
    pub snapshot: String,
    pub owner: String,
    pub run_id: String,
    /// The review's run directory, whose run.json records the environment.
    pub record: PathBuf,
    /// The hosts the environment reaches, review_network's.
    pub hosts: Vec<String>,
    pub start: Option<String>,
    pub teardown: Option<String>,
    /// This Mac's checkouts of the head and the merge base.
    pub head: PathBuf,
    pub base: PathBuf,
    /// What the environment checks out first when the snapshot is a dependency store's.
    pub checkout: Option<env_place::StoreCheckout>,
}

impl StepPlace {
    /// The place as VAR holds it.
    pub fn to_json(&self) -> String {
        json!({
            "provider": self.provider, "image": self.image, "resources": self.resources,
            "snapshot": self.snapshot,
            "owner": self.owner, "run_id": self.run_id, "record": self.record,
            "hosts": self.hosts, "start": self.start, "teardown": self.teardown,
            "head": self.head, "base": self.base,
            "store_pack": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { pack, .. }) => json!(pack),
                _ => Value::Null,
            },
            "store_head": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { head, .. }) => json!(head),
                _ => Value::Null,
            },
            "store_base": match &self.checkout {
                Some(env_place::StoreCheckout::Checkout { base, .. }) => json!(base),
                _ => Value::Null,
            },
            "store_unpack": matches!(self.checkout, Some(env_place::StoreCheckout::Unpack)),
        })
        .to_string()
    }

    /// The place VAR holds, or None for text that isn't one.
    fn from_json(text: &str) -> Option<StepPlace> {
        let v: Value = serde_json::from_str(text).ok()?;
        let text = |k: &str| v[k].as_str().map(str::to_string);
        Some(StepPlace {
            provider: text("provider")?,
            image: text("image")?,
            // A review an older Whooper started writes no resources: its steps take the default.
            resources: match &v["resources"] {
                Value::Null => crate::environment_file::default_resources(),
                r => serde_json::from_value(r.clone()).ok()?,
            },
            snapshot: text("snapshot")?,
            owner: text("owner")?,
            run_id: text("run_id")?,
            record: text("record")?.into(),
            hosts: v["hosts"]
                .as_array()?
                .iter()
                .filter_map(|h| h.as_str().map(str::to_string))
                .collect(),
            start: text("start"),
            teardown: text("teardown"),
            head: text("head")?.into(),
            base: text("base")?.into(),
            checkout: match (text("store_pack"), text("store_head"), text("store_base")) {
                _ if v["store_unpack"] == true => Some(env_place::StoreCheckout::Unpack),
                (Some(pack), Some(head), Some(base)) => Some(env_place::StoreCheckout::Checkout {
                    pack: pack.into(),
                    head,
                    base,
                }),
                _ => None,
            },
        })
    }
}

/// The step's provider and environment, or why there is none.
type Made = std::result::Result<(Arc<Provider>, EnvironmentId), String>;

/// A step's environment, made at its first command.
pub struct Remote {
    place: StepPlace,
    /// The step's name, the environment's phase label.
    phase: String,
    /// The step's scratch folder on this Mac, TMPDIR.
    scratch: PathBuf,
    made: Mutex<Option<Made>>,
}

static REMOTE: OnceLock<Remote> = OnceLock::new();

/// Runs step phase in an environment of its own when VAR says so.
pub fn init(phase: &str) -> Result<()> {
    let Ok(text) = std::env::var(VAR) else {
        return Ok(());
    };
    let Some(place) = StepPlace::from_json(&text) else {
        crate::fail!("whooper: {VAR} isn't a step's place: {text}")
    };
    let scratch = std::env::temp_dir();
    fs::create_dir_all(&scratch)?;
    let _ = REMOTE.set(Remote {
        place,
        phase: phase.to_string(),
        scratch,
        made: Mutex::new(None),
    });
    Ok(())
}

/// The step's environment, when it runs in one.
pub fn remote() -> Option<&'static Remote> {
    REMOTE.get()
}

/// Ends the step's environment, when it made one: the repo's teardown command, but for a stop, then
/// the delete.
pub fn end() {
    if let Some(remote) = remote() {
        remote.end();
    }
}

/// text without the slash a folder's path may end with.
fn trimmed(path: &Path) -> String {
    let text = path.display().to_string();
    match text.len() > 1 {
        true => text.trim_end_matches('/').to_string(),
        false => text,
    }
}

impl Remote {
    /// This Mac's paths and the environment's, longest of this Mac's first.
    fn pairs(&self) -> Vec<(String, String)> {
        let mut pairs = vec![
            (trimmed(&self.place.head), HEAD_AT.to_string()),
            (trimmed(&self.place.base), BASE_AT.to_string()),
            (trimmed(&self.scratch), SCRATCH_AT.to_string()),
        ];
        pairs.sort_by_key(|(local, _)| std::cmp::Reverse(local.len()));
        pairs
    }

    /// text with this Mac's paths as the environment's.
    pub fn to_remote(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (local, remote) in self.pairs() {
            text = text.replace(&local, &remote);
        }
        text
    }

    /// text with the environment's paths as this Mac's.
    pub fn to_local(&self, text: &str) -> String {
        let mut pairs = self.pairs();
        pairs.sort_by_key(|(_, remote)| std::cmp::Reverse(remote.len()));
        let mut text = text.to_string();
        for (local, remote) in pairs {
            text = text.replace(&remote, &local);
        }
        text
    }

    /// Makes the step's environment, unless it has one or tried. A failure is kept: each command
    /// then exits 127 saying why, and `which` finds nothing.
    pub fn ready(&self) {
        let _ = self.environment();
    }

    /// The step's environment, made from the snapshot, with the repo's start command run, the first
    /// time it is asked for; why there is none.
    fn environment(&self) -> Made {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if made.is_none() {
            *made = Some(self.make());
        }
        made.clone().unwrap_or_else(|| Err("no environment".into()))
    }

    fn make(&self) -> Made {
        let place = &self.place;
        let spec = match crate::config::provider_for("review") {
            Ok(Some(spec)) if spec.name == place.provider => spec,
            Ok(_) => {
                return Err(format!(
                    "eevee's config no longer runs reviews on provider {}",
                    place.provider
                ));
            }
            Err(e) => return Err(e.message),
        };
        let provider = Arc::new(env_place::spawn(&spec).map_err(|e| e.message)?);
        let request = CreateRequest {
            definition: EnvironmentDefinition {
                image: place.image.clone(),
                install: None,
                workdir: eevee::spec::SNAPSHOT_FOLDER.to_string(),
                resources: place.resources.clone(),
                lifetime_seconds: LIFETIME.as_secs(),
                network: env_place::network(&place.hosts),
                secrets: vec![],
                services: None,
            },
            labels: env_place::phase_labels(&place.owner, &place.run_id, &self.phase),
            idempotency_key: format!("{}-{}-{}", place.run_id, self.phase, place.owner),
            from_snapshot: Some(eevee_sandbox::types::SnapshotId(place.snapshot.clone())),
        };
        // Retries stop once a create's own deadline (10 minutes) has passed since the first, so a
        // create that hangs costs the review no more than it did before retries.
        let retry_until = Instant::now() + eevee_sandbox::client::Deadlines::default().create;
        let id = env_place::create_retrying(
            &provider,
            &request,
            &format!("the {} step", self.phase),
            &|| proc::stopping() || Instant::now() >= retry_until,
        )
        .map_err(|e| {
            format!(
                "provider {} couldn't create the step's environment: {e}",
                place.provider
            )
        })?;
        let _ = env_place::add_environment(&place.record, &place.provider, &id.0);
        env_place::note_ran(&place.record, &place.provider, &self.phase, "provider");
        if let Some(checkout) = &place.checkout
            && let Err(failure) = self.check_out(&provider, &id, checkout)
        {
            self.delete(&provider, &id);
            return Err(failure);
        }
        if let Some(start) = &place.start {
            let mut printed = Vec::new();
            let ran = self.exec_in(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    START.into(),
                    "sh".into(),
                    start.clone(),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT,
                &mut |_, data| printed.extend_from_slice(data),
            );
            let failure = match ran {
                Ok(0) => None,
                Ok(code) => Some(format!(
                    "the repo's start command exited {code} in the step's environment: {}",
                    String::from_utf8_lossy(&printed).trim()
                )),
                Err(e) => Some(format!(
                    "the repo's start command didn't end in the step's environment: {e}"
                )),
            };
            if let Some(failure) = failure {
                self.delete(&provider, &id);
                return Err(failure);
            }
        }
        Ok((provider, id))
    }

    /// Checks out the head and the merge base in environment id, made from a dependency store: puts
    /// the pack in parts, then runs env_place::STORE_CHECKOUT.
    fn check_out(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        checkout: &env_place::StoreCheckout,
    ) -> std::result::Result<(), String> {
        let deadline = Instant::now() + eevee::spec::DEFAULT_SETUP_TIMEOUT;
        let pack = match checkout.pack() {
            Some(pack) => fs::read(pack)
                .map_err(|e| format!("couldn't read the store checkout's pack: {e}"))?,
            None => Vec::new(),
        };
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        for (n, part) in pack.chunks(env_place::put_part()).enumerate() {
            let tar = env_place::part_tar(n, part).map_err(|e| e.message)?;
            provider
                .put_within(
                    id,
                    env_place::STORE_PARTS_AT,
                    &tar,
                    deadline.saturating_duration_since(Instant::now()),
                    &stopped,
                )
                .map_err(|e| {
                    format!(
                        "provider {} couldn't put the store checkout's pack: {e}",
                        self.place.provider
                    )
                })?;
        }
        let mut printed = Vec::new();
        let rel = env_place::STORE_PARTS_AT.trim_start_matches("/workspace/");
        let ran = self.exec_in(
            provider,
            id,
            vec![
                "sh".into(),
                "-c".into(),
                env_place::store_checkout(rel, checkout),
            ],
            HEAD_AT,
            BTreeMap::new(),
            deadline,
            &mut |_, data| printed.extend_from_slice(data),
        );
        match ran {
            Ok(0) => Ok(()),
            Ok(code) => Err(format!(
                "the checkout from the dependency store exited {code} in the step's environment: {}",
                String::from_utf8_lossy(&printed).trim()
            )),
            Err(e) => Err(format!(
                "the checkout from the dependency store didn't end in the step's environment: {e}"
            )),
        }
    }

    /// Runs argv in folder of environment id until deadline or a stop.
    #[allow(clippy::too_many_arguments)]
    fn exec_in(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        argv: Vec<String>,
        folder: &str,
        env: BTreeMap<String, String>,
        deadline: Instant,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::result::Result<i32, eevee_sandbox::error::Error> {
        let left = deadline.saturating_duration_since(Instant::now());
        let request = ExecRequest {
            argv,
            cwd: Some(folder.to_string()),
            env,
            timeout_seconds: left.as_secs().max(1),
            stdin: false,
        };
        provider.exec(id, &request, output, &|| {
            proc::stopping() || Instant::now() >= deadline
        })
    }

    /// Runs program with args in folder with env added, in the step's environment, until deadline,
    /// with the scratch folder's files there before and back after; its exit code, output, and error
    /// output, with this Mac's paths, or None once the deadline or a stop came. A failure of the
    /// provider's reads as a command that couldn't start, code 127.
    pub fn run(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
        deadline: Instant,
    ) -> Option<(i32, String, String)> {
        if proc::stopping() || Instant::now() >= deadline {
            return None;
        }
        let (provider, id) = match self.environment() {
            Ok(made) => made,
            Err(why) => return Some((127, String::new(), why)),
        };
        if let Err(e) = self.push(&provider, &id, deadline) {
            return Some((127, String::new(), e));
        }
        let mut argv = vec![self.to_remote(&program.display().to_string())];
        argv.extend(args.iter().map(|a| self.to_remote(a)));
        let env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), self.to_remote(v)))
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let ran = self.exec_in(
            &provider,
            &id,
            argv,
            &self.to_remote(&folder.display().to_string()),
            env,
            deadline,
            &mut |stream, data| match stream {
                Stream::Stdout => out.extend_from_slice(data),
                _ => err.extend_from_slice(data),
            },
        );
        if proc::stopping() || Instant::now() >= deadline {
            return None;
        }
        let code = match ran {
            Ok(code) => code,
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout => return None,
            Err(e) => {
                return Some((
                    127,
                    String::new(),
                    format!("provider {} couldn't run it: {e}", self.place.provider),
                ));
            }
        };
        if let Err(e) = self.pull(&provider, &id) {
            return Some((127, String::new(), e));
        }
        Some((
            code,
            self.to_local(&String::from_utf8_lossy(&out)),
            self.to_local(&String::from_utf8_lossy(&err)),
        ))
    }

    /// Where program name is on the environment's PATH.
    pub fn which(&self, name: &str) -> Option<PathBuf> {
        let (provider, id) = self.environment().ok()?;
        let mut out = Vec::new();
        let code = self
            .exec_in(
                &provider,
                &id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    "command -v \"$1\"".into(),
                    "sh".into(),
                    name.into(),
                ],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + ASK_LIMIT,
                &mut |stream, data| {
                    if stream == Stream::Stdout {
                        out.extend_from_slice(data)
                    }
                },
            )
            .ok()?;
        let found = String::from_utf8_lossy(&out).trim().to_string();
        (code == 0 && found.starts_with('/')).then(|| PathBuf::from(found))
    }

    /// Whether path, this Mac's or the environment's, is an executable file in the environment.
    pub fn is_executable(&self, path: &Path) -> bool {
        self.test("-x", path)
    }

    /// Whether path, this Mac's or the environment's, is a file in the environment, such as a package
    /// the repo's setup command installed.
    pub fn is_file(&self, path: &Path) -> bool {
        self.test("-f", path)
    }

    /// Whether test flag holds of path in the environment. It is asked from path's folder, so a
    /// relative name serves where the folder's path is all that maps.
    fn test(&self, flag: &str, path: &Path) -> bool {
        let Ok((provider, id)) = self.environment() else {
            return false;
        };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        self.exec_in(
            &provider,
            &id,
            vec![
                "test".into(),
                flag.into(),
                name.to_string_lossy().into_owned(),
            ],
            &self.to_remote(&folder.display().to_string()),
            BTreeMap::new(),
            Instant::now() + ASK_LIMIT,
            &mut |_, _| {},
        )
        .is_ok_and(|code| code == 0)
    }

    /// Starts program with args in folder with env added, in the step's environment, with its stdin
    /// open, for a server spoken to while it runs, such as gopls; it ends at deadline at the latest.
    /// Input writes its stdin and Output reads its output; neither maps paths.
    pub fn start(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
        deadline: Instant,
    ) -> std::result::Result<Arc<Running>, String> {
        let (provider, id) = self.environment()?;
        if !provider.capabilities().stdin {
            return Err(format!(
                "provider {} can't keep a command's stdin open",
                self.place.provider
            ));
        }
        let mut argv = vec![self.to_remote(&program.display().to_string())];
        argv.extend(args.iter().map(|a| self.to_remote(a)));
        let request = ExecRequest {
            argv,
            cwd: Some(self.to_remote(&folder.display().to_string())),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), self.to_remote(v)))
                .collect(),
            timeout_seconds: deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1),
            stdin: true,
        };
        provider
            .start_within(&id, &request, ASK_LIMIT, &|| {
                proc::stopping() || Instant::now() >= deadline
            })
            .map(Arc::new)
            .map_err(|e| format!("provider {} couldn't start it: {e}", self.place.provider))
    }

    /// Puts the scratch folder's files and folders at SCRATCH_AT, with the environment's paths in their
    /// text. An empty folder goes too: a step makes one for a command to write in, such as the folder
    /// of go test's -coverprofile.
    fn push(
        &self,
        provider: &Provider,
        id: &EnvironmentId,
        deadline: Instant,
    ) -> std::result::Result<(), String> {
        let mut tar = tar::Builder::new(Vec::new());
        tar.follow_symlinks(false);
        // A folder at at when from is None, else from's file.
        let mut add = |at: &Path, from: Option<&Path>| -> std::io::Result<()> {
            let mut header = tar::Header::new_gnu();
            let bytes = match from {
                None => {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_mode(0o755);
                    Vec::new()
                }
                Some(from) => {
                    header.set_mode(0o644);
                    match String::from_utf8(fs::read(from)?) {
                        Ok(text) => self.to_remote(&text).into_bytes(),
                        Err(e) => e.into_bytes(),
                    }
                }
            };
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, at, bytes.as_slice())
        };
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            for entry in crate::fsx::entries(&self.scratch.join(&folder)) {
                let at = folder.join(entry.file_name().unwrap_or_default());
                match fs::symlink_metadata(&entry) {
                    Ok(m) if m.is_dir() => {
                        add(&at, None).map_err(|e| e.to_string())?;
                        folders.push(at);
                    }
                    Ok(m) if m.is_file() => add(&at, Some(&entry)).map_err(|e| e.to_string())?,
                    _ => {}
                }
            }
        }
        let tar = tar.into_inner().map_err(|e| e.to_string())?;
        provider
            .put_within(
                id,
                SCRATCH_AT,
                &tar,
                deadline.saturating_duration_since(Instant::now()),
                &|| proc::stopping() || Instant::now() >= deadline,
            )
            .map_err(|e| {
                format!(
                    "provider {} couldn't put the step's files: {e}",
                    self.place.provider
                )
            })
    }

    /// Brings SCRATCH_AT's files back into the scratch folder, with this Mac's paths in their text.
    fn pull(&self, provider: &Provider, id: &EnvironmentId) -> std::result::Result<(), String> {
        let tar = provider.get(id, SCRATCH_AT).map_err(|e| {
            format!(
                "provider {} couldn't get the step's files: {e}",
                self.place.provider
            )
        })?;
        let mut archive = tar::Archive::new(tar.as_slice());
        let entries = archive.entries().map_err(|e| e.to_string())?;
        for entry in entries {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let Ok(path) = entry.path().map(|p| p.into_owned()) else {
                continue;
            };
            if path
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            {
                continue;
            }
            let to = self.scratch.join(&path);
            if entry.header().entry_type().is_dir() {
                let _ = fs::create_dir_all(&to);
            } else if entry.header().entry_type().is_file() {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                let bytes = match String::from_utf8(bytes) {
                    Ok(text) => self.to_local(&text).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                if let Some(parent) = to.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&to, bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Deletes environment id, and its record once the delete succeeded.
    fn delete(&self, provider: &Provider, id: &EnvironmentId) {
        match provider.delete(id) {
            Ok(()) => {
                let _ =
                    env_place::remove_environment(&self.place.record, &self.place.provider, &id.0);
            }
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::NotFound => {
                let _ =
                    env_place::remove_environment(&self.place.record, &self.place.provider, &id.0);
            }
            Err(e) => eprintln!(
                "whooper-step: provider {} couldn't delete environment {}, which run.json keeps for whooper clean: {e}",
                self.place.provider, id.0
            ),
        }
    }

    fn end(&self) {
        let made = self.made.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(Ok((provider, id))) = made else {
            return;
        };
        if let Some(teardown) = self.place.teardown.as_ref().filter(|_| !proc::stopping()) {
            match self.exec_in(
                &provider,
                &id,
                vec!["sh".into(), "-c".into(), teardown.clone()],
                eevee::spec::SNAPSHOT_FOLDER,
                BTreeMap::new(),
                Instant::now() + env_place::TEARDOWN_LIMIT,
                &mut |_, _| {},
            ) {
                Ok(0) => {}
                Ok(code) => eprintln!(
                    "whooper-step: the repo's teardown command exited {code} in environment {}",
                    id.0
                ),
                Err(e) => eprintln!(
                    "whooper-step: the repo's teardown command didn't end in environment {}: {e}",
                    id.0
                ),
            }
        }
        self.delete(&provider, &id);
    }
}

/// The stdin of a command start started.
pub struct Input(pub Arc<Running>);

impl Write for Input {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .write(data)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The output of a command start started, its error output dropped; it ends when the command does.
pub struct Output {
    running: Arc<Running>,
    chunk: Vec<u8>,
    at: usize,
}

impl Output {
    pub fn of(running: Arc<Running>) -> Output {
        Output {
            running,
            chunk: Vec::new(),
            at: 0,
        }
    }
}

impl Read for Output {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.running.next() {
                Some((Stream::Stdout, data)) => (self.chunk, self.at) = (data, 0),
                Some(_) => {}
                None => return Ok(0),
            }
        }
        let n = into.len().min(self.chunk.len() - self.at);
        into[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_without_resources_from_an_older_whooper_takes_the_default() {
        let place = StepPlace {
            provider: "p".into(),
            image: "i".into(),
            resources: Resources {
                cpu: "2".into(),
                memory: "3Gi".into(),
            },
            snapshot: "s".into(),
            owner: "o".into(),
            run_id: "r".into(),
            record: "/run".into(),
            hosts: vec![],
            start: None,
            teardown: None,
            head: "/head".into(),
            base: "/base".into(),
            checkout: Some(env_place::StoreCheckout::Checkout {
                pack: "/pack".into(),
                head: "h".into(),
                base: "b".into(),
            }),
        };
        let back = StepPlace::from_json(&place.to_json()).unwrap();
        assert_eq!(back.checkout, place.checkout);
        let unpack = StepPlace {
            checkout: Some(env_place::StoreCheckout::Unpack),
            ..place.clone()
        };
        assert_eq!(
            StepPlace::from_json(&unpack.to_json()).unwrap().checkout,
            Some(env_place::StoreCheckout::Unpack)
        );
        let mut json: Value = serde_json::from_str(&place.to_json()).unwrap();
        assert_eq!(
            StepPlace::from_json(&json.to_string()).unwrap().resources,
            place.resources
        );
        json.as_object_mut().unwrap().remove("resources");
        assert_eq!(
            StepPlace::from_json(&json.to_string()).unwrap().resources,
            crate::environment_file::default_resources()
        );
        json["resources"] = json!({"cpu": 2});
        assert!(StepPlace::from_json(&json.to_string()).is_none());
    }
}
