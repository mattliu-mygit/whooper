//! A review on a provider: where eevee's config names a provider for `[whooper] review`, the review's
//! agent steps run in that provider's environments, made from the repo's environment file
//! (src/environment_file.rs), while the rest of the review (the fetch, the checkouts, GitHub's reads,
//! the steps that read the code, and posting) stays on this Mac.
//!
//! Once a review (prepare), Whooper makes a setup environment from the file's image, with the file's
//! setup_secrets and setup_network and /workspace as its folder; puts in a shallow git repository
//! holding the head and merge-base commits (a git bundle can't hold commits without their history,
//! which Whooper's blob-less clone lacks); checks them out as /workspace/head and /workspace/base;
//! runs the file's setup command in /workspace, its output in the run directory's setup.log, which
//! warns when GOMODCACHE or npm_config_cache points outside /workspace, since a snapshot keeps only
//! that folder; snapshots /workspace; and deletes the environment.
//!
//! Each agent step (Step) is then an eevee provider run from that snapshot, holding only the agent's
//! login secret. Its inputs, a copy of the run directory with its skills, Whooper's schemas, and the
//! agent's gh and ask-read, go in at /whooper (stage); the prompt names /workspace/head,
//! /workspace/base, and /whooper/run (shown). Before the agent, the repo's start command runs in
//! /workspace, as for a database its tests need. The agent's gh and ask-read reach the review's
//! broker on this Mac through an eevee socket bridge at /whooper/github.sock, which takes what comes
//! through it as untrusted (src/agent/broker.rs). What the agent writes in /whooper/run (OUTPUTS)
//! comes back into the run directory once it ends. The step runs at level full whatever review_level
//! says: the environment, which holds no GitHub login and reaches only the agent's service and
//! review_network's hosts, is its sandbox, and auto's sandboxes would keep the agent's writes to
//! eevee's own folder, from which nothing comes back.
//!
//! Every environment carries the labels owner (a hash of Whooper's state folder), product=whooper,
//! run, phase (setup or review), and job=review. run.json's place records the provider and the
//! environments of Whooper's own that live, so whooper clean finds what a killed review left. A stop
//! or the review's time limit ends the setup's command and deletes the environment at once; a step's
//! is eevee's to delete, and the review's end (end) deletes the snapshot and any environment of the
//! run's a provider still lists. The provider runs in a session of its own (whooper provider-serve),
//! so the TERM a round or Prompting Time sends the review's group leaves it to answer those deletes.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eevee_sandbox::client::Provider;
use eevee_sandbox::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Resources, SnapshotId, Stream,
};
use serde_json::{Value, json};

use crate::config::ReviewPlace;
use crate::environment_file::EnvironmentFile;
use crate::fsx::{self, Exit, Result};
use crate::proc;

/// Where the head's and the merge base's checkouts are in an environment.
pub const HEAD_AT: &str = "/workspace/head";
pub const BASE_AT: &str = "/workspace/base";
/// Where Whooper's inputs go in a step's environment, and the run directory among them.
const MOUNT_AT: &str = "/whooper";
pub const RUN_AT: &str = "/whooper/run";
/// The socket the agent's gh and ask-read reach the broker at, beside their folder.
const SOCKET_AT: &str = "/whooper/github.sock";
/// The files the agent writes in its run directory, which come back once it ends.
const OUTPUTS: [&str; 4] = ["findings.json", "overview.json", "log.md", "examples.json"];
/// What a reply check's agent starts its overview.json from, in the copy of the run directory.
const OVERVIEW_START: &str = ".overview-start.json";
/// The files of the run directory a step's copy leaves out: what the agent writes, Whooper's own
/// records, and what the run's agents and steps write as they go.
const LEFT_OUT: [&str; 11] = [
    "tmp",
    crate::status::PROGRESS,
    "transcript.jsonl",
    "transcript.json",
    "stdout.log",
    "stderr.log",
    "github-reads.jsonl",
    "setup.log",
    "failure.txt",
    "failure.json",
    "places.patch",
];
/// Each environment's resources.
const CPU: &str = "4";
const MEMORY: &str = "8Gi";
/// How long past the review's time limit an environment may live, which the provider enforces.
const LIFETIME_MARGIN: Duration = Duration::from_secs(5 * 60);
/// The checkouts' time limit in the setup environment.
const CHECKOUT_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The most of the setup's standard output the prompt shows.
const SETUP_SHOWN: usize = 4096;

/// What eevee's events say when the socket bridges broke while the agent ran.
// TODO(eevee): read eevee's `Outcome.bridges_failed` (ruling W6) once it lands, instead of this text.
pub const BRIDGE_BROKE: &str = "the socket bridges ended before";

/// The setup command's wrapper, run in /workspace as `sh -c SETUP sh <setup>`: runs the setup in
/// this shell, so what it exports is seen, then warns of a cache outside /workspace.
const SETUP: &str = r#"status=0
eval "$1" || status=$?
for name in GOMODCACHE npm_config_cache; do
  eval "value=\${$name-}"
  case "$value" in
    ''|/workspace|/workspace/*) ;;
    *) echo "whooper: $name is $value, outside /workspace: the snapshot keeps only /workspace, so the review's agent won't find what the setup put there; set it under /workspace" >&2 ;;
  esac
done
exit $status"#;

/// The checkouts, run in /workspace as `sh -c CHECKOUTS sh <head> <merge base>`.
const CHECKOUTS: &str = r#"git -C head checkout -q -f --detach "$1" && git clone -q --no-checkout head base && git -C base checkout -q --detach "$2""#;

/// The agent's gh and ask-read in a step's environment: send the arguments, with gh's after
/// `github`, and the pass in WHOOPER_GITHUB_READER, to the broker through the socket beside their
/// folder, and print what the read prints, ending as it ends (src/agent/broker.rs's forward). They
/// use only perl's core modules, as eevee's own relay does, and connect by a path relative to their
/// folder's parent.
const READER: &str = r#"use strict;
use warnings;
use IO::Socket::UNIX;
use Socket qw(SOCK_STREAM);
my @args = @ARGV;
unshift @args, 'github' if $0 =~ m{(^|/)gh$};
my ($pass) = ($ENV{WHOOPER_GITHUB_READER} // '') =~ /^([^@]*)@/;
my $fail = sub { print STDERR "whooper-ask-read: $_[0]\n"; exit 1 };
$fail->("Whooper reads GitHub for its agents, and this program gets no such reads") unless defined $pass;
(my $dir = $0) =~ s{/[^/]*$}{};
$dir = '.' if $dir eq $0;
chdir("$dir/..") or $fail->("can't find Whooper's GitHub reader beside $dir: $!");
my $socket = IO::Socket::UNIX->new(Type => SOCK_STREAM, Peer => 'github.sock')
  or $fail->("Whooper's GitHub reader for this agent is gone ($!): it runs only while the review's agent step runs");
my $quote = sub {
  my $s = shift;
  $s =~ s/(["\\])/\\$1/g;
  $s =~ s/([\x00-\x1f])/sprintf('\\u%04x', ord $1)/ge;
  return "\"$s\"";
};
print $socket '{"pass":' . $quote->($pass) . ',"args":[' . join(',', map { $quote->($_) } @args) . "]}\n";
binmode STDOUT;
binmode STDERR;
my $read = sub {
  my ($n) = @_;
  my $got = '';
  while (length $got < $n) {
    my $r = sysread($socket, $got, $n - length $got, length $got);
    return undef unless $r;
  }
  return $got;
};
while (1) {
  my $head = $read->(5);
  $fail->("Whooper's GitHub reader stopped before the read ended") unless defined $head;
  my ($tag, $length) = unpack('a N', $head);
  my $bytes = $length ? $read->($length) : '';
  $fail->("Whooper's GitHub reader stopped before the read ended") unless defined $bytes;
  if ($tag eq 'o') { syswrite(STDOUT, $bytes) }
  elsif ($tag eq 'e') { syswrite(STDERR, $bytes) }
  elsif ($tag eq 'x' && $length == 4) { exit(unpack('l>', $bytes) & 255) }
}
"#;

/// A review's provider, its environment file, and what the review made there.
pub struct Place {
    /// The provider's name in eevee's config.
    pub name: String,
    provider: Arc<Provider>,
    environment: EnvironmentFile,
    owner: String,
    run_id: String,
    run: PathBuf,
    /// The folder of what goes in at /whooper, in the review's work folder.
    staging: PathBuf,
    snapshot: Option<SnapshotId>,
    /// The image's PATH, as the setup environment had it, behind the agent's gh and ask-read.
    path: String,
    /// The review's time limit, which bounds the setup and each environment's lifetime.
    limit: Duration,
}

/// A failure of the provider's, naming it and what Whooper asked of it.
fn failed(name: &str, doing: &str, e: impl std::fmt::Display) -> Exit {
    Exit::new(
        1,
        format!("whooper-review: provider {name} couldn't {doing}: {e}"),
    )
}

/// The owner label of the environments of Whooper's with state as its state folder.
pub fn owner(state: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(state.display().to_string().as_bytes());
    crate::review::hex(&digest[..8])
}

/// Starts provider in a session of its own (whooper provider-serve).
pub fn spawn(provider: &eevee_sandbox::config::ProviderSpec) -> Result<Provider> {
    let mut command = vec![
        fsx::me()?.display().to_string(),
        "provider-serve".to_string(),
    ];
    command.extend(provider.command.iter().cloned());
    Provider::spawn(&command, &provider.options, &[])
        .map_err(|e| failed(&provider.name, "start", e))
}

impl Place {
    /// Starts the provider place names, in a session of its own, for the review run_id, whose run
    /// directory is run and work folder work, with the review's time limit.
    pub fn start(
        place: ReviewPlace,
        state: &Path,
        run_id: &str,
        run: &Path,
        work: &Path,
        limit: Duration,
    ) -> Result<Place> {
        let name = place.provider.name.clone();
        let provider = spawn(&place.provider)?;
        let capabilities = provider.capabilities();
        let lacks = [
            (!capabilities.snapshots, "snapshots"),
            (!capabilities.stdin, "a command's stdin"),
            (!capabilities.network_allowlist, "a network allowlist"),
        ];
        if let Some((_, what)) = lacks.iter().find(|(lacks, _)| *lacks) {
            return Err(failed(
                &name,
                "run the review",
                format!("it has no {what}, which a review on a provider needs"),
            ));
        }
        if (limit + LIFETIME_MARGIN).as_secs() > capabilities.max_lifetime_seconds {
            return Err(failed(
                &name,
                "run the review",
                format!(
                    "its environments live at most {} seconds, less than [review] timeout_minutes plus 5 minutes",
                    capabilities.max_lifetime_seconds
                ),
            ));
        }
        let staging = work.join("provider");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        let place = Place {
            name,
            provider: Arc::new(provider),
            environment: place.environment,
            owner: owner(state),
            run_id: run_id.to_string(),
            run: run.to_path_buf(),
            staging,
            snapshot: None,
            path: String::new(),
            limit,
        };
        place.record(&[])?;
        Ok(place)
    }

    /// The labels of the review's environments in phase.
    fn labels(&self, phase: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("owner".to_string(), self.owner.clone()),
            ("product".to_string(), "whooper".to_string()),
            ("run".to_string(), self.run_id.clone()),
            ("phase".to_string(), phase.to_string()),
            ("job".to_string(), "review".to_string()),
        ])
    }

    /// Sets run.json's place: the provider, and the environments of the review's own that live.
    fn record(&self, environments: &[&EnvironmentId]) -> Result<()> {
        record_place(&self.run, &self.name, environments, self.snapshot.as_ref())
    }

    /// Prepares the snapshot each agent step starts from, within the review's time limit: the
    /// checkouts of head_sha and merge_base from core, and, unless setup is false, the repo's setup
    /// command, whose output goes in the run directory's setup.log. Returns what the setup printed
    /// on its standard output, for the prompt.
    pub fn prepare(
        &mut self,
        core: &Path,
        head_sha: &str,
        merge_base: &str,
        setup: bool,
    ) -> Result<String> {
        let deadline = Instant::now() + self.limit;
        let repo = self.shallow_repo(core, head_sha, merge_base)?;
        let env = &self.environment;
        let created = self
            .provider
            .create(&CreateRequest {
                definition: EnvironmentDefinition {
                    image: env.image.clone(),
                    install: None,
                    workdir: eevee::spec::SNAPSHOT_FOLDER.to_string(),
                    resources: Resources {
                        cpu: CPU.into(),
                        memory: MEMORY.into(),
                    },
                    lifetime_seconds: (self.limit + LIFETIME_MARGIN).as_secs(),
                    network: env.setup_network.clone(),
                    secrets: env.setup_secrets.clone(),
                    services: None,
                },
                labels: self.labels("setup"),
                idempotency_key: format!("{}-setup-{}", self.run_id, self.owner),
                from_snapshot: None,
            })
            .map_err(|e| failed(&self.name, "create the setup environment", e))?;
        self.record(&[&created])?;
        let result = self.set_up(&created, &repo, head_sha, merge_base, setup, deadline);
        // However the setup ended, its environment, with the setup's secrets, goes now.
        let deleted = self.provider.delete(&created);
        self.record(&[])?;
        let printed = result?;
        if let Err(e) = deleted {
            eprintln!(
                "whooper-review: provider {} couldn't delete the setup environment {}: {e}",
                self.name, created.0
            );
        }
        Ok(printed)
    }

    /// The steps of prepare in the setup environment id.
    fn set_up(
        &mut self,
        id: &EnvironmentId,
        repo: &[u8],
        head_sha: &str,
        merge_base: &str,
        setup: bool,
        deadline: Instant,
    ) -> Result<String> {
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        self.provider
            .put_within(
                id,
                eevee::spec::SNAPSHOT_FOLDER,
                repo,
                deadline.saturating_duration_since(Instant::now()),
                &stopped,
            )
            .map_err(|e| self.ended(e, deadline, "put the repository in the setup environment"))?;
        let mut printed = Vec::new();
        let code = self.exec(
            id,
            vec![
                "sh".into(),
                "-c".into(),
                CHECKOUTS.into(),
                "sh".into(),
                head_sha.into(),
                merge_base.into(),
            ],
            deadline.min(Instant::now() + CHECKOUT_LIMIT),
            &mut |_, data| printed.extend_from_slice(data),
        )?;
        if code != 0 {
            return Err(Exit::new(
                1,
                format!(
                    "whooper-review: the checkouts in the setup environment failed, exiting {code}: {}; the image needs git",
                    String::from_utf8_lossy(&printed).trim()
                ),
            ));
        }
        let mut path = Vec::new();
        self.exec(
            id,
            vec!["sh".into(), "-c".into(), "printf %s \"$PATH\"".into()],
            deadline,
            &mut |stream, data| {
                if stream == Stream::Stdout {
                    path.extend_from_slice(data)
                }
            },
        )?;
        self.path = String::from_utf8_lossy(&path).into_owned();
        let mut shown = String::new();
        if let Some(command) = self.environment.setup.clone().filter(|_| setup) {
            let log_path = self.run.join("setup.log");
            let mut log = fs::File::create(&log_path)?;
            let mut out = Vec::new();
            let code = self.exec(
                id,
                vec!["sh".into(), "-c".into(), SETUP.into(), "sh".into(), command],
                deadline,
                &mut |stream, data| {
                    let _ = log.write_all(data);
                    if stream == Stream::Stdout && out.len() < SETUP_SHOWN {
                        out.extend_from_slice(data);
                    }
                },
            )?;
            if code != 0 {
                return Err(Exit::new(
                    1,
                    format!(
                        "whooper-review: the repo's setup command, in {}, exited {code} in the setup environment",
                        self.environment.path.display()
                    ),
                ));
            }
            shown = String::from_utf8_lossy(&out[..out.len().min(SETUP_SHOWN)])
                .trim()
                .to_string();
        }
        let snapshot = self
            .provider
            .snapshot(id)
            .map_err(|e| failed(&self.name, "snapshot the setup environment", e))?;
        self.snapshot = Some(snapshot);
        Ok(match shown.is_empty() {
            true => "the environment's setup printed nothing".into(),
            false => shown,
        })
    }

    /// Runs argv in /workspace of environment id until deadline, a stop ending it at once.
    fn exec(
        &self,
        id: &EnvironmentId,
        argv: Vec<String>,
        deadline: Instant,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> Result<i32> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(self.ended_by_time());
        }
        let request = ExecRequest {
            argv,
            cwd: Some(eevee::spec::SNAPSHOT_FOLDER.into()),
            env: BTreeMap::new(),
            timeout_seconds: left.as_secs().max(1),
            stdin: false,
        };
        self.provider
            .exec(id, &request, output, &|| {
                proc::stopping() || Instant::now() >= deadline
            })
            .map_err(|e| self.ended(e, deadline, "run a command in the setup environment"))
    }

    /// The error of a provider call that failed while doing: a stop, the time limit, or the
    /// provider's own.
    fn ended(&self, e: eevee_sandbox::error::Error, deadline: Instant, doing: &str) -> Exit {
        if proc::stopping() {
            proc::stopped()
        } else if Instant::now() >= deadline
            || e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout
        {
            self.ended_by_time()
        } else {
            failed(&self.name, doing, e)
        }
    }

    fn ended_by_time(&self) -> Exit {
        Exit::new(
            1,
            format!(
                "whooper-review: the setup environment passed the review's {}-minute limit",
                self.limit.as_secs() / 60
            ),
        )
    }

    /// A tar of a shallow git repository holding head_sha and merge_base, as head/.git, made from
    /// the clone core in the review's work folder.
    fn shallow_repo(&self, core: &Path, head_sha: &str, merge_base: &str) -> Result<Vec<u8>> {
        let repo = self.staging.join("repo");
        let _ = fs::remove_dir_all(&repo);
        let git = |args: &[&str]| -> Result<()> {
            let out = Command::new("git")
                .args(args)
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                crate::fail!(
                    "whooper-review: git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                )
            }
            Ok(())
        };
        let repo_text = repo.display().to_string();
        git(&["init", "--quiet", "--template=", &repo_text])?;
        // Protocol v2 fetches a commit by its ID (src/review.rs's fetch says why).
        git(&[
            "-C",
            &repo_text,
            "-c",
            "protocol.version=2",
            "fetch",
            "--quiet",
            "--no-tags",
            "--depth=1",
            &format!("file://{}", core.display()),
            &format!("{head_sha}:refs/heads/whooper-head"),
            &format!("{merge_base}:refs/heads/whooper-base"),
        ])?;
        git(&[
            "-C",
            &repo_text,
            "symbolic-ref",
            "HEAD",
            "refs/heads/whooper-head",
        ])?;
        let mut tar = tar::Builder::new(Vec::new());
        tar.follow_symlinks(false);
        tar.append_dir_all("head/.git", repo.join(".git"))?;
        let tar = tar.into_inner()?;
        let _ = fs::remove_dir_all(&repo);
        Ok(tar)
    }

    /// An agent step of the review, whose run directory is run, from the snapshot prepare made.
    pub fn step(&self, run: &Path) -> Step {
        let mut env = BTreeMap::from([
            ("WHOOPER_RUN_ID".to_string(), self.run_id.clone()),
            ("WHOOPER_RUN".to_string(), RUN_AT.to_string()),
            ("WHOOPER_HEAD".to_string(), HEAD_AT.to_string()),
            ("WHOOPER_BASE".to_string(), BASE_AT.to_string()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ]);
        let bin = format!("{MOUNT_AT}/bin");
        env.insert(
            "PATH".into(),
            match self.path.is_empty() {
                true => bin,
                false => format!("{bin}:{}", self.path),
            },
        );
        Step {
            provider: self.provider.clone(),
            image: self.environment.image.clone(),
            labels: self.labels("review"),
            snapshot: self.snapshot.as_ref().map(|s| s.0.clone()),
            staging: self.staging.join("whooper"),
            env,
            hosts: self.environment.review_hosts.clone(),
            start: self.environment.start.clone(),
            run: run.to_path_buf(),
        }
    }

    /// Ends the review's use of the provider: deletes the snapshot, and any environment of the run's
    /// the provider still lists, as one whose delete eevee left going when a stop ended its step.
    pub fn end(self) {
        if let Some(snapshot) = &self.snapshot
            && let Err(e) = self.provider.delete_snapshot(snapshot)
        {
            eprintln!(
                "whooper-review: provider {} couldn't delete the snapshot {}: {e}",
                self.name, snapshot.0
            );
        }
        let labels = BTreeMap::from([
            ("owner".to_string(), self.owner.clone()),
            ("product".to_string(), "whooper".to_string()),
            ("run".to_string(), self.run_id.clone()),
        ]);
        match self.provider.list(&labels) {
            Ok(left) => {
                for listed in left {
                    if let Err(e) = self.provider.delete(&listed.id) {
                        eprintln!(
                            "whooper-review: provider {} couldn't delete environment {}: {e}",
                            self.name, listed.id.0
                        );
                    }
                }
            }
            Err(e) => eprintln!(
                "whooper-review: provider {} couldn't list the review's environments: {e}",
                self.name
            ),
        }
        let _ = record_place(&self.run, &self.name, &[], None);
        let _ = fs::remove_dir_all(&self.staging);
    }
}

/// Sets run's run.json place to the provider name, the environments that live, and the snapshot,
/// while one lives.
fn record_place(
    run: &Path,
    name: &str,
    environments: &[&EnvironmentId],
    snapshot: Option<&SnapshotId>,
) -> Result<()> {
    let file = run.join("run.json");
    let mut ran = fsx::read_object(&file).unwrap_or_default();
    let mut place = json!({
        "provider": name,
        "environments": environments.iter().map(|e| e.0.clone()).collect::<Vec<_>>(),
    });
    if let Some(snapshot) = snapshot {
        place["snapshot"] = json!(snapshot.0);
    }
    ran.insert("place".into(), place);
    fsx::write_file(&file, &(fsx::pretty(&Value::Object(ran)) + "\n"), false)?;
    Ok(())
}

/// One agent step's environment, as eevee's provider run takes it (src/agent/once.rs).
pub struct Step {
    pub provider: Arc<Provider>,
    pub image: String,
    pub labels: BTreeMap<String, String>,
    pub snapshot: Option<String>,
    /// The folder that goes in at /whooper.
    pub staging: PathBuf,
    /// The agent's variables, but the broker's.
    pub env: BTreeMap<String, String>,
    /// The hosts it reaches besides the agent's service.
    pub hosts: Vec<String>,
    start: Option<String>,
    /// The run directory, which OUTPUTS come back into.
    run: PathBuf,
}

impl Step {
    /// Fills the folder that goes in at /whooper: a copy of the run directory, links followed, but
    /// for what the agent writes and the run's own records; Whooper's schemas; and the agent's gh,
    /// ask-read, and check-overview. A reply check's overview start goes in beside the copy, which
    /// a before command makes the agent's overview.json.
    pub fn stage(&self) -> Result<()> {
        let _ = fs::remove_dir_all(&self.staging);
        let run = self.staging.join("run");
        fs::create_dir_all(&run)?;
        for entry in fsx::entries(&self.run) {
            let name = fsx::name_of(&entry);
            if LEFT_OUT.contains(&name.as_str()) || OUTPUTS.contains(&name.as_str()) {
                continue;
            }
            copy_followed(&entry, &run.join(&name))?;
        }
        if self.run.join("overview.json").is_file() {
            fs::copy(self.run.join("overview.json"), run.join(OVERVIEW_START))?;
        }
        copy_followed(
            &crate::config::root().join("schemas"),
            &self.staging.join("schemas"),
        )?;
        let bin = self.staging.join("bin");
        fs::create_dir_all(&bin)?;
        let reader = format!(
            "#!/usr/bin/env perl\n# Whooper writes this file: the agent's way to read GitHub through Whooper (src/review/env_place.rs).\n{READER}"
        );
        let check = "#!/bin/sh\necho \"check-overview runs only on Whooper's Mac; Whooper checks overview.json the same way once the review's agent ends.\"\n";
        for (name, text) in [
            ("gh", reader.as_str()),
            ("ask-read", &reader),
            ("check-overview", check),
        ] {
            fs::write(bin.join(name), text)?;
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }

    /// Where /whooper's folder is on this Mac and in the environment.
    pub fn mount(&self) -> eevee::spec::Mount {
        eevee::spec::Mount {
            local: self.staging.clone(),
            at: MOUNT_AT.into(),
            read_only: false,
        }
    }

    /// The paths of OUTPUTS in the environment.
    pub fn outputs(&self) -> Vec<PathBuf> {
        OUTPUTS
            .iter()
            .map(|name| Path::new(RUN_AT).join(name))
            .collect()
    }

    /// Writes what came back of OUTPUTS into the run directory.
    pub fn take_outputs(&self, outputs: &BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
        for (at, bytes) in outputs {
            if let Ok(name) = at.strip_prefix(RUN_AT)
                && OUTPUTS.iter().any(|o| Path::new(o) == name)
            {
                fs::write(self.run.join(name), bytes)?;
            }
        }
        Ok(())
    }

    /// The bridge to the broker listening at local.
    pub fn bridge(&self, local: &Path) -> eevee::spec::SocketBridge {
        eevee::spec::SocketBridge {
            env_path: SOCKET_AT.into(),
            local_path: local.to_path_buf(),
        }
    }

    /// The value of the broker's variable there, for the broker's pass.
    pub fn reader(pass: &str) -> String {
        format!("{pass}@{SOCKET_AT}")
    }

    /// The commands run before the agent: the reply check's overview start, then the repo's start
    /// command, in /workspace. eevee runs them in its run's own folder, /tmp/eevee-run-<random>/work,
    /// so ../../.. is the environment's /, which holds on a provider and in a fake one whose / is a
    /// folder.
    pub fn before(&self) -> Vec<String> {
        let mut before = Vec::new();
        if self.staging.join("run").join(OVERVIEW_START).is_file() {
            before.push(format!(
                "cd ../../.. && cp whooper/run/{OVERVIEW_START} whooper/run/overview.json"
            ));
        }
        if let Some(start) = &self.start {
            before.push(format!("cd ../../../workspace || exit 1\n{start}"));
        }
        before
    }
}

/// Copies from to to, following links, skipping what is neither a file nor a folder.
fn copy_followed(from: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(meta) = fs::metadata(from) else {
        return Ok(());
    };
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_followed(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if meta.is_file() {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// The prompt's text with this Mac's paths of the run directory, the worktrees, and Whooper's
/// schemas and check-overview replaced by the environment's.
pub fn shown(text: &str, run: &Path, head: &Path, base: &Path) -> String {
    let mut pairs: Vec<(String, String)> = vec![
        (run.display().to_string(), RUN_AT.into()),
        (head.display().to_string(), HEAD_AT.into()),
        (base.display().to_string(), BASE_AT.into()),
        (
            crate::config::root().join("schemas").display().to_string(),
            format!("{MOUNT_AT}/schemas"),
        ),
    ];
    if let Ok(me) = fsx::me() {
        pairs.push((
            format!("{} check-overview", me.display()),
            "check-overview".into(),
        ));
    }
    // Longest first, so a path inside another is replaced as itself.
    pairs.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    let mut text = text.to_string();
    for (from, to) in pairs {
        text = text.replace(&from, &to);
    }
    text
}
