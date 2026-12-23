//! A review on a provider: where eevee's config names a provider for `[whooper] review`, the review's
//! agent steps run in that provider's environments, made from the repo's environment file
//! (src/environment_file.rs), while the rest of the review (the fetch, the checkouts, GitHub's reads,
//! and posting) stays on this Mac.
//!
//! The environments themselves are eevee-env's Runner's (its runner module): the setup environment
//! from its create to its delete, the sandbox's create, checkout, held start command, and teardown,
//! the puts in parts, the retries, and the secrets' check. Whooper gives it what to put and run, and
//! hears from it through Records, its Hooks: run.json's records, the labels, the stop, room among
//! its snapshots for a quota, the times in `seconds`, and the log's lines, which Place words for the
//! review (Place::exit).
//!
//! Once a review (prepare), Whooper makes a setup environment from the file's image, with /workspace as
//! its folder; puts in a shallow git repository holding the head and merge-base commits (a git bundle
//! can't hold commits without their history, which Whooper's blob-less clone lacks), as a tar in parts
//! of at most 64 MiB, one put's most, which the checkouts join and unpack; checks them out
//! as /workspace/head and /workspace/base; runs the file's setup in /workspace (setup_script: a
//! command as it is, or eevee-env's script of its steps, which install the projects the PR changes),
//! with the file's provider setup_secrets (given to that environment only when a setup runs there)
//! and setup_network with its dead proxy, through eevee-env's prepare::SETUP_RUN, which gets the
//! secrets Whooper made on this Mac just before it (mint, eevee-env's Minter) and the setup itself on
//! its input, never in an argument; checks that no secret's value is left under /workspace
//! (prepare::SECRETS_LEFT); snapshots /workspace; runs the file's teardown command; and deletes the
//! environment. The setup's output stays in a file there until SETUP_RUN replaced each secret's value
//! with `[setup secret NAME]`; only that comes back, to the run directory's setup.log and the prompt.
//! The setup also warns when Go's or npm's cache is outside /workspace, since a snapshot keeps only
//! that folder.
//!
//! As soon as that snapshot (or a dependency store's) is known, the review opens its sandbox
//! (open_sandbox): one environment from it, on a thread of its own, with the store's checkout and
//! the start command run there once, side by side, which the agent step and every step that runs
//! the PR's code then share, so the review restores its snapshot once. A repo with a store asks for
//! it from its newest store as the review starts (ask_sandbox_early), and the review deletes that
//! one when it starts from anything else. Each agent step (Step) is then an eevee
//! provider run from that snapshot, in the sandbox (eevee's ProviderPlacement::environment) or, when
//! it didn't open, in an environment of the run's own, holding only the agent's login secret, at the
//! review_level its CLI's table says (check_level refuses what eevee can't run
//! there): it starts in /workspace/head and may write there and in /whooper/run, where it writes its
//! findings. Its inputs, a copy of the run directory with the skills the review loads, Whooper's
//! schemas, and the agent's gh and ask-read, go in at /whooper (stage); the prompt names
//! /workspace/head, /workspace/base, and /whooper/run (shown). Before an agent in an environment of
//! its own, the repo's start command runs in /workspace, as an eevee service, so what it leaves
//! running, such as a database its tests need, keeps running while the agent does. The agent's gh and ask-read reach the
//! review's broker on this Mac through an eevee socket bridge at /whooper/github.sock, which takes what
//! comes through it as untrusted (src/agent/broker.rs). What the agent writes in /whooper/run (OUTPUTS)
//! comes back into the run directory once it ends. The steps that run the PR's code (test-gaps,
//! mutation, examples), and the connections step, whose gopls and TypeScript load it, run in the
//! sandbox, each in copies of the checkouts of its own (src/review/env_step.rs). A sandbox the
//! provider stops meanwhile (gone), which the step that ran into it notes (LOST_FILE) or a command
//! there finds once the agent ended without findings, is replaced once a review (Place::recover);
//! so is one stopped as it opened, which a command run there first finds before any step or the
//! agent uses it (Place::sandbox).
//!
//! Every environment carries the labels owner (a hash of Whooper's state folder), product=whooper,
//! run, phase (setup, sandbox, review, or the step's name), and job=review. run.json's place records the
//! provider, the environments that may still live and the snapshot until their deletes succeed, so
//! whooper clean finds what a killed review left, and what ran where (ran). A stop or the review's time
//! limit ends the setup's command and deletes the environment at once; a step's is eevee's to delete,
//! and the review's end (end) deletes any environment of the run's a provider still lists, and the
//! review's own snapshot, unless an ask or a swarm agent uses it then, whose last deletes it as it
//! ends (swarm_place::end_review). An ask or a swarm agent about the review later sets up again,
//! and its snapshot stays, with the image's PATH, when it was made, and its size (keep_snapshot),
//! for the run's later asks (src/ask_place.rs, src/swarm_place.rs), until Remove, whooper clean
//! (src/clean.rs), or eevee's [stores] budget_gb's eviction (src/stores.rs) deletes it. A snapshot the
//! provider has no room for (`quota`) has Whooper delete its least recently used snapshots that
//! nothing uses and try once more (stores::make_room). A stop gives the review 4 seconds before a SIGKILL ends it with its provider, so the stop
//! also starts whooper clean --run <id> in a session of its own, which outlives the review and deletes
//! the run's environments and snapshot within 30 seconds (spawn_reaper).
//!
//! A review that a dependency store fits (src/stores.rs) makes no setup environment and no snapshot:
//! use_store has every environment of the job start from the store's snapshot and first check out
//! the head and the merge base over the store's checkout (store_layout's checkout), from a pack of the objects
//! they hold that the store's commit lacks: an agent step's goes in at STORE_PACK_AT with its other
//! mounts and is checked out by its first before command, a PR-code step's goes in parts at
//! STORE_PARTS_AT (src/review/env_step.rs). run.json's place records the store as `store`, never as
//! `snapshot`, so Remove and whooper clean never delete it. eevee builds the stores (eevee-env's
//! shared module); a store it built has its archives and settings file given Whooper's names before
//! the checkout (adopt_store).
//!
//! The setup, from its create to its snapshot, has a budget of its own within the review's time limit
//! (SETUP_LIMIT), so one that hangs ends there, naming what it was doing.
//!
//! A create the provider answers `no_response`, as CoreWeave does when a sandbox didn't reach running
//! in time, is tried twice more, with the same idempotency key (eevee-env's Runner::create), for the setup's
//! environment and each step's; eevee retries an agent step's create itself. A provider with no room
//! for an environment, which answers `quota` to the setup's create or, past eevee's retries, to an
//! agent step's, ends the review with QUOTA's exit: no failure, the review waits for a later round
//! (src/review.rs, src/round.rs).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eevee_sandbox::client::Provider;
use eevee_sandbox::types::{CreateRequest, EnvironmentId, Resources, SnapshotId};
use serde_json::{Value, json};

use eevee_env::Minted;
use eevee_env::runner::{
    self, Asked, Checkout, Command as EnvCommand, Failure, Hooks, Labels, Prepare, Prepared, Put,
    Role, Runner, Stage,
};
use eevee_sandbox::error::Error as SandboxError;

use crate::config::{ReviewLevel, ReviewPlace};
use crate::environment_file::EnvironmentFile;
use crate::fsx::{self, Exit, Object, Result};
use crate::proc;

/// Where the head's and the merge base's checkouts are in an environment.
pub const HEAD_AT: &str = "/workspace/head";
pub const BASE_AT: &str = "/workspace/base";
/// Where Whooper's inputs go in a step's environment, and the run directory among them.
const MOUNT_AT: &str = "/whooper";
pub const RUN_AT: &str = "/whooper/run";
/// Where Whooper's schemas are in a step's environment.
pub const SCHEMAS_AT: &str = "/whooper/schemas";
/// The socket the agent's gh and ask-read reach the broker at, beside their folder.
const SOCKET_AT: &str = "/whooper/github.sock";
/// The files the agent writes in its run directory, which come back once it ends: the examples step
/// runs the test it writes.
const OUTPUTS: [&str; 5] = [
    "findings.json",
    "overview.json",
    "log.md",
    "examples.json",
    "whooper_examples_test.go",
];
/// What a reply check's agent starts its overview.json from, in the copy of the run directory.
const OVERVIEW_START: &str = ".overview-start.json";
/// What a swarm's own setup printed, in the run directory, beside the review's setup.log.
pub const SWARM_SETUP_LOG: &str = "swarm-setup.log";
/// What whooper clean --run, started by a stop, printed, in the run directory.
pub const REAPER_LOG: &str = "provider-cleanup.log";
/// The files of the run directory a step's copy leaves out: what the agent writes, Whooper's own
/// records, what the run's agents and steps write as they go, and the skills, of which only those the
/// review loads go in.
const LEFT_OUT: [&str; 13] = [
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
    REAPER_LOG,
    crate::skill_source::FOLDER,
];
/// How long past what a review or step may take an environment may live, which the provider enforces.
pub const LIFETIME_MARGIN: Duration = Duration::from_secs(5 * 60);
/// How long the steps that run after the agent, examples and mutation, may take past the review's
/// deadline, each to its own limit, which the review's sandbox lives for too.
const AFTER_AGENT: Duration =
    Duration::from_secs((crate::examples::SECONDS + crate::gaps::MUTATION_SECONDS) as u64);
/// The checkouts' time limit in the setup environment.
pub(crate) const CHECKOUT_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The setup's budget: how long the setup environment, from its create to its snapshot, may take
/// within the review's time limit, so a setup that hangs, as when a provider's command never
/// returns, ends there, naming what it was doing, and leaves the agent most of the review's time.
/// The slowest setup seen took about 2 minutes (example-org/example-app's); raise it when a repo's setup
/// needs longer.
pub const SETUP_LIMIT: Duration = Duration::from_secs(20 * 60);
/// eevee-env's PUT_PART, or the size WHOOPER_PUT_PART_BYTES gives when smaller: the black-box tests set it, so a
/// test of a repository in parts puts megabytes, not 65 MiB.
pub(crate) fn put_part() -> usize {
    std::env::var("WHOOPER_PUT_PART_BYTES")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0 && n < runner::PUT_PART)
        .unwrap_or(runner::PUT_PART)
}
/// Where the repository's tar goes, in parts, before the checkouts unpack it: in /workspace, the only
/// folder every provider's commands and puts agree on, and removed before anything snapshots it.
pub(crate) const PARTS_AT: &str = "/workspace/.whooper-repo";
/// The file a setup's steps write the settings later steps need to (eevee-env's
/// Context::settings_file), and a setup command may write too: each `NAME=value` line, such as
/// `GOPROXY=file:///workspace/.cache/go-mod/cache/download`. The review image's go and bun read it
/// (sandbox/review-work.Dockerfile), and the agent gets the steps' settings as variables.
pub const SETUP_ENV: &str = "/workspace/.whooper-setup-env";

/// Where a store's archives and checkouts are in /workspace (eevee-env's prepare::Layout): the
/// archives in .whooper-store, the store's checkout at head, the merge base's worktree at base.
pub fn store_layout() -> eevee_env::prepare::Layout {
    eevee_env::prepare::Layout::new(".whooper-store", "head", "base", "whooper")
        .expect("plain names")
}

/// Run in /workspace before a checkout over a dependency store: a store eevee built keeps its
/// archives in .eevee-store and its setup steps' settings in .eevee-setup-env (eevee-env's
/// stores::ARCHIVES and SETTINGS_FILE, which the index records with it), and this gives them
/// Whooper's names, .whooper-store and SETUP_ENV (as a link), so one layout serves the stores eevee
/// builds and those Whooper built before it, and the review image's go and bun read the settings.
/// It leaves a name already there, as in a store Whooper built.
fn adopt_store() -> String {
    let archives = eevee_env::stores::ARCHIVES;
    let settings = eevee_env::stores::SETTINGS_FILE.trim_start_matches("/workspace/");
    let ours = SETUP_ENV.trim_start_matches("/workspace/");
    format!(
        "if [ -d {archives} ] && [ ! -e .whooper-store ]; then mv {archives} .whooper-store || exit 1; fi\n\
         if [ -e {settings} ] && [ ! -e {ours} ]; then ln -s {settings} {ours} || exit 1; fi\n"
    )
}
/// Prints the review's sandbox's peak memory in bytes, from the cgroup folder $1: cgroup v2's
/// memory.peak, else v1's memory.max_usage_in_bytes, else `-`; then its out-of-memory kills as
/// `oom_kill <n>`, which v2's memory.events and v1's memory.oom_control both list.
const PEAK_MEMORY: &str = r#"cat "$1/memory.peak" 2>/dev/null || cat "$1/memory/memory.max_usage_in_bytes" 2>/dev/null || echo -
grep -h '^oom_kill ' "$1/memory.events" "$1/memory/memory.oom_control" 2>/dev/null
exit 0"#;

/// The sandbox's cgroup folder: /sys/fs/cgroup, or WHOOPER_CGROUP's folder, which the black-box
/// tests set, since the fake provider's commands run on this Mac.
fn cgroup() -> String {
    std::env::var("WHOOPER_CGROUP").unwrap_or_else(|_| "/sys/fs/cgroup".into())
}

/// What PEAK_MEMORY printed: the peak in bytes and the out-of-memory kills, each None when unread.
fn read_peak(printed: &str) -> (Option<u64>, Option<u64>) {
    let mut lines = printed.lines();
    let peak = lines.next().and_then(|l| l.trim().parse().ok());
    let kills = lines.find_map(|l| l.strip_prefix("oom_kill ")?.trim().parse().ok());
    (peak, kills)
}

/// The teardown's summary for a sandbox of memory, a Kubernetes quantity, that peaked at peak bytes
/// with kills out-of-memory kills: "sandbox peak 21.3 GiB of 32 GiB, 1 out-of-memory kill".
fn peak_summary(peak: u64, kills: Option<u64>, memory: &str) -> String {
    let gib = |bytes: f64| {
        let n = bytes / 1024f64.powi(3);
        if n.fract() == 0.0 {
            format!("{n} GiB")
        } else {
            format!("{n:.1} GiB")
        }
    };
    let of = match crate::review::go_lock::bytes(memory) {
        Some(bytes) => gib(bytes),
        None => memory.to_string(),
    };
    let mut summary = format!("sandbox peak {} of {of}", gib(peak as f64));
    match kills {
        Some(1) => summary.push_str(", 1 out-of-memory kill"),
        Some(n) if n > 1 => summary.push_str(&format!(", {n} out-of-memory kills")),
        _ => {}
    }
    summary
}
/// The teardown command's time limit in each environment.
pub const TEARDOWN_LIMIT: Duration = runner::TEARDOWN_LIMIT;
/// How long whooper clean --run may take, which a stop starts: the 30 seconds a stopped review's
/// environments may outlive it.
pub const REAP_LIMIT: Duration = Duration::from_secs(28);

/// The checkouts in a setup environment from the image (eevee-env's Layout::first_checkout), run
/// in /workspace as `sh -c <it> sh <head> <merge base>`: unpacks the repository's tar, which came in parts
/// under PARTS_AT, and checks out the head at head and the merge base at base.
fn checkouts() -> String {
    store_layout()
        .first_checkout(PARTS_AT.trim_start_matches("/workspace/"))
        .expect("a plain name")
}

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

/// Whose environments a Place makes: a review's, a swarm agent's (src/swarm_place.rs), ask n of the
/// run, which takes an angle, or any other ask's on a provider, ask n (src/ask_place.rs).
#[derive(Clone, Debug)]
pub enum Job {
    Review,
    Swarm { angle: String, ask: u64 },
    Ask { ask: u64 },
}

/// What an environment made from a dependency store does first (store_layout's checkout).
#[derive(Clone, Debug, PartialEq)]
pub enum StoreCheckout {
    /// From the store's snapshot: checks out the head and the merge base from the pack of the
    /// objects the store lacks, on this Mac, then unpacks the store's archives.
    Checkout {
        pack: PathBuf,
        head: String,
        base: String,
    },
    /// From a near miss's snapshot, which holds the checkouts: only unpacks the archives.
    Unpack,
}

impl StoreCheckout {
    /// The pack to put in the environment, if any.
    pub fn pack(&self) -> Option<&Path> {
        match self {
            StoreCheckout::Checkout { pack, .. } => Some(pack),
            StoreCheckout::Unpack => None,
        }
    }

    /// The store checkout's arguments, with the pack at pack_at, relative to /workspace: empty ones
    /// only unpack.
    fn args(&self, pack_at: &str) -> [String; 3] {
        match self {
            StoreCheckout::Checkout { head, base, .. } => {
                [pack_at.to_string(), head.clone(), base.clone()]
            }
            StoreCheckout::Unpack => Default::default(),
        }
    }
}

/// Where a near miss's setup environment starts (prepare_near): the store's snapshot and the pack
/// of its checkouts, and how long the setup command took on top.
struct NearStart {
    snapshot: String,
    commit: String,
    pack: Vec<u8>,
    took: Duration,
}

/// Where an agent step's environment gets the store checkout's pack.
const STORE_PACK_AT: &str = "/whooper-store/checkout.pack";
/// Where a step's environment that runs the PR's code gets it, in parts (src/review/env_step.rs).
pub const STORE_PARTS_AT: &str = "/workspace/.whooper-store-pack";

/// A review's or a swarm agent's provider, its environment file, and what it made there.
pub struct Place {
    /// The provider's name in eevee's config.
    pub name: String,
    job: Job,
    /// The AI whose CLI the job's agent runs, which each environment checks it has (cli_check).
    agent: String,
    provider: Arc<Provider>,
    /// The provider's environments for the job (eevee-env's Runner), which tells records of them.
    runner: Arc<Runner>,
    records: Arc<Records>,
    environment: EnvironmentFile,
    owner: String,
    /// Whooper's state folder, whose stores and runs' snapshots a quota error makes room among
    /// (stores::make_room).
    state: PathBuf,
    run_id: String,
    run: PathBuf,
    /// The folder of what goes in at /whooper, in the review's work folder.
    staging: PathBuf,
    snapshot: Option<SnapshotId>,
    /// The image's PATH, as the setup environment had it, behind the agent's gh and ask-read.
    path: String,
    /// The review's time limit, and when it passes: the setup and the agent's steps share it.
    limit: Duration,
    deadline: Instant,
    /// When the setup's budget (SETUP_LIMIT) ends, once prepare started.
    setup_deadline: Option<Instant>,
    /// A review's test-gaps limit ([review] test_gaps_minutes): the step runs beside the agent, its
    /// limit starting once the review's sandbox is ready, which may be just before the deadline, so
    /// the review's sandbox lives that much longer.
    test_gaps: Duration,
    /// Set once the review's use of the provider ended, which ends the thread that watches for a stop.
    ended: Arc<AtomicBool>,
    /// What each environment from a dependency store checks out first (use_store).
    checkout: Option<StoreCheckout>,
    /// A near miss's start, while prepare_near runs.
    near: Option<NearStart>,
    /// Whether a stop started whooper clean --run for the run (spawn_reaper).
    reaped: Arc<AtomicBool>,
    /// The review's sandbox (open_sandbox), once it is asked for, and the agent's login secret,
    /// which the steps' commands there go without.
    sandbox: Mutex<Option<Sandbox>>,
    secret: Option<String>,
    /// The sandbox once it opened, with the start command held running until the review ends.
    held: Mutex<Option<runner::Sandbox>>,
    /// The sandbox ask_sandbox_early asked for, until open_sandbox uses or discards it, and the
    /// threads deleting those discarded, which end waits for.
    early: Option<Asked>,
    discards: Vec<std::thread::JoinHandle<()>>,
    /// How many times the provider stopped the review's sandbox (recover, sandbox): the first
    /// opens a new one, the second leaves the steps after it to environments of their own.
    losses: AtomicU32,
    /// When the place was made, near the review's start, which `seconds` counts from too.
    started: Instant,
    /// What the review keeps its sandbox for once it ends (set_keep): its follow-ups' record.
    keep: Option<Keep>,
    /// When the review's sandbox's lifetime on the provider ends, in Unix milliseconds, as its
    /// request asked.
    sandbox_until: Mutex<Option<i64>>,
    /// The kept sandbox (src/kept.rs) an ask's agent runs in (use_kept).
    kept: Option<String>,
}

/// What a review keeps its sandbox for, for its follow-ups (src/kept.rs): how long it waits for
/// one, and the PR it is about.
#[derive(Clone, Debug)]
pub struct Keep {
    pub minutes: f64,
    pub repo: String,
    pub pr: Option<i64>,
    pub head: String,
}

/// The review's sandbox: opening, on a thread of its own, which gives what came of it, then
/// open, with its id, or not.
enum Sandbox {
    Opening(std::thread::JoinHandle<Opened>),
    Open(Option<String>),
}

/// What came of opening the review's sandbox: open, and a command there ran; open, but the
/// provider stopped it before anything used it (gone), with its error; or why it didn't open.
enum Opened {
    Open(runner::Sandbox),
    Lost(runner::Sandbox, String),
    Not(String),
}

/// What a place's runner (eevee-env's Runner) tells Whooper, through its Hooks: run.json's
/// records of the environments, the snapshot, and the times, which whooper clean and the review's
/// log read; the job's labels; Whooper's stop; room among Whooper's snapshots for a quota; and
/// the log's lines.
struct Records {
    name: String,
    job: Job,
    owner: String,
    run_id: String,
    run: PathBuf,
    state: PathBuf,
    /// The environment file's path, which a failed teardown names.
    environment: PathBuf,
    /// When the place was made, which `seconds` counts a step's start from.
    started: Instant,
}

impl Records {
    /// The labels of the job's environments in phase: a swarm agent's say job swarm, its angle, and
    /// its ask.
    fn labels(&self, phase: &str) -> BTreeMap<String, String> {
        let mut labels = phase_labels(&self.owner, &self.run_id, phase);
        match &self.job {
            Job::Review => {}
            Job::Swarm { angle, ask } => {
                labels.insert("job".into(), "swarm".into());
                labels.insert("angle".into(), angle.clone());
                labels.insert("ask".into(), ask.to_string());
            }
            Job::Ask { ask } => {
                labels.insert("job".into(), "ask".into());
                labels.insert("ask".into(), ask.to_string());
            }
        }
        labels
    }

    /// Records in run.json's place that step ran at where, such as "provider" or "this Mac"; a swarm's
    /// own setup as "swarm setup", and so on, beside the review's.
    fn note_ran(&self, step: &str, at: &str) {
        match self.job {
            Job::Review => note_ran(&self.run, &self.name, step, at),
            Job::Swarm { .. } => note_ran(&self.run, &self.name, &format!("swarm {step}"), at),
            // An ask makes no setup of its own, so it notes nothing.
            Job::Ask { .. } => {}
        }
    }
}

impl Hooks for Records {
    fn labels(&self, role: Role) -> Labels {
        Records::labels(
            self,
            match role {
                Role::Setup => "setup",
                Role::Work => "sandbox",
            },
        )
    }

    fn stopped(&self) -> bool {
        proc::stopping()
    }

    fn created(&self, id: &EnvironmentId, role: Role) {
        let _ = add_environment(&self.run, &self.name, &id.0);
        if role == Role::Setup {
            self.note_ran("checkouts", "provider");
        }
    }

    /// A failed delete stays recorded for whooper clean.
    fn deleted(&self, id: &EnvironmentId, result: std::result::Result<(), &SandboxError>) {
        match result {
            Ok(()) => {
                let _ = remove_environment(&self.run, &self.name, &id.0);
            }
            Err(e) => eprintln!(
                "whooper-review: provider {} couldn't delete environment {}, which run.json keeps for whooper clean: {e}",
                self.name, id.0
            ),
        }
    }

    fn snapshotted(&self, made: &Prepared) {
        let bytes = made.bytes.filter(|&b| b > 0);
        if let Err(e) = keep_snapshot(&self.run, &self.name, &made.snapshot, &made.path, bytes) {
            eprintln!(
                "whooper-review: couldn't record snapshot {} in run.json: {}",
                made.snapshot.0, e.message
            );
        }
    }

    /// Whooper's least recently used snapshots that nothing uses go (stores::make_room).
    fn make_room(&self, e: &SandboxError, needed: Option<u64>) {
        eprintln!(
            "whooper-review: provider {} has no room for the setup's snapshot ({e}), so Whooper deletes its least recently used snapshots that nothing uses and tries once more",
            self.name
        );
        for line in crate::stores::make_room(&self.state, &self.name, needed, &self.run) {
            eprintln!("whooper-review: {line}");
        }
    }

    fn tore_down(&self, id: &EnvironmentId, result: std::result::Result<i32, &Failure>) {
        match result {
            Ok(0) => self.note_ran("teardown", "provider"),
            Ok(code) => eprintln!(
                "whooper-review: the repo's teardown command, in {}, exited {code} in environment {}",
                self.environment.display(),
                id.0
            ),
            Err(e) => eprintln!(
                "whooper-review: the repo's teardown command, in {}, didn't end in environment {}: {e}",
                self.environment.display(),
                id.0,
            ),
        }
    }

    fn say(&self, line: &str) {
        eprintln!("whooper-review: {line}");
    }

    fn began(&self, step: &str) {
        note_seconds(&self.run, &self.name, step, self.started);
    }

    fn took(&self, step: &str, since: Instant) {
        note_seconds(&self.run, &self.name, step, since);
        if step == "setup_command" {
            self.note_ran("setup", "provider");
        }
    }
}

/// The file in the staging folder that says, once the sandbox opened or didn't, its id, or
/// `none` and why, which a step started meanwhile waits for (src/review/env_step.rs).
pub const SANDBOX_FILE: &str = "sandbox";

/// The file beside SANDBOX_FILE a step writes when the provider's error says the review's sandbox
/// is gone (gone): the sandbox's id, the step's name, then the error, which the review reads once
/// the step ends (Place::recover).
pub const LOST_FILE: &str = "sandbox-lost";

/// What a step that ran in the review's sandbox says when the provider stopped that sandbox.
pub const STOPPED: &str = "the provider's sandbox stopped during this step";

/// Whether a provider's error, of kind with message, says the environment it ran in is gone, as
/// when the provider stopped the review's sandbox, most often for running out of memory:
/// `not_found`, the contract's kind for an environment that doesn't exist or whose lifetime ended,
/// or CoreWeave's words for a sandbox whose container stopped, which it gives as `provider`.
pub fn gone(kind: eevee_sandbox::error::ErrorKind, message: &str) -> bool {
    const WORDS: [&str; 3] = [
        "Sandbox not running, impossible to enter the container",
        "Could not find the container",
        "containers list: Container does not exist",
    ];
    use eevee_sandbox::error::ErrorKind;
    kind == ErrorKind::NotFound
        || (kind == ErrorKind::Provider && WORDS.iter().any(|w| message.contains(w)))
}

/// Why a review failed whose sandbox the provider stopped during step, when it couldn't go on in
/// a new one.
pub fn stopped_during(step: &str) -> String {
    format!(
        "the provider's sandbox stopped during the {step} step (the provider gives no reason; it is often out of memory: raise work_resources in the repo's environment file)"
    )
}

/// What whooper-review exits with when its provider had no room for an environment it asked for (a
/// `quota` error, after eevee's own retries for an agent step's): the review is no failure, and goes
/// back on the queue for a later round (src/review.rs, src/round.rs). EX_TEMPFAIL, "try again later".
pub const QUOTA: i32 = 75;

/// A failure of the provider's, naming it and what Whooper asked of it.
pub fn failed(name: &str, doing: &str, e: impl std::fmt::Display) -> Exit {
    Exit::new(
        1,
        format!("whooper-review: provider {name} couldn't {doing}: {e}"),
    )
}

/// A provider call's error while doing: failed's, with QUOTA's exit for a `quota` error.
fn call_failed(name: &str, doing: &str, e: eevee_sandbox::error::Error) -> Exit {
    let quota = e.kind == eevee_sandbox::error::ErrorKind::Quota;
    let mut exit = failed(name, doing, e);
    if quota {
        exit.code = QUOTA;
    }
    exit
}

/// The CLI of the agent named agent, which eevee runs on a provider.
fn cli_of(agent: &str) -> Option<eevee::registry::Cli> {
    match agent {
        "claude" => Some(eevee::registry::Cli::Claude),
        "codex" => Some(eevee::registry::Cli::Codex),
        "devin" => Some(eevee::registry::Cli::Devin),
        "cursor" => Some(eevee::registry::Cli::Cursor),
        _ => None,
    }
}

/// The exit of the check for the agent's CLI (cli_check) when the environment's PATH lacks it.
pub const CLI_MISSING: i32 = 86;

/// Why job's agent, agent, can't run in an environment of image: its CLI isn't there, as in a
/// review image built with Devin alone. Says what to do: run the job on Devin, or on another AI
/// when it is Devin that is missing, or add the CLI to the image.
pub fn cli_missing(agent: &str, image: &str, job: &Job) -> String {
    let label = crate::agent::Agent::from_name(agent).map_or(agent, |a| a.label());
    let jobs = match job {
        Job::Review => "reviews",
        Job::Swarm { .. } => "swarms",
        Job::Ask { .. } => "asks",
    };
    let binary = cli_of(agent).map_or(agent, |cli| cli.binary());
    let instead = match agent {
        "devin" => format!("use an AI whose CLI the image holds for {jobs} on a provider"),
        _ => format!("use Devin for {jobs} on a provider"),
    };
    format!(
        "{label} isn't in the review image `{image}` (no `{binary}` on its PATH); {instead}, or add {label} to the image"
    )
}

/// A line of sh that exits CLI_MISSING, printing cli_missing's words, when the agent's CLI isn't
/// on the environment's PATH, and does nothing when it is: the setup environment runs it before
/// the checkouts and the setup, so a review whose image lacks the CLI ends at once rather than
/// after the setup, and each agent step before its CLI, for a job that starts from a snapshot
/// with no setup of its own. Nothing for an agent eevee has no CLI for.
fn cli_check(agent: &str, image: &str, job: &Job) -> Option<String> {
    let cli = cli_of(agent)?;
    Some(format!(
        "command -v {} >/dev/null 2>&1 || {{ echo {}; exit {CLI_MISSING}; }}\n",
        cli.binary(),
        crate::gaps::quote(&cli_missing(agent, image, job))
    ))
}

/// The owner label of the environments of Whooper's with state as its state folder: a hash of the
/// folder's canonical path, so every path to it, such as through a link, gives one owner.
pub fn owner(state: &Path) -> String {
    use sha2::{Digest, Sha256};
    let state = fs::canonicalize(state).unwrap_or_else(|_| state.to_path_buf());
    let digest = Sha256::digest(state.display().to_string().as_bytes());
    crate::review::hex(&digest[..8])
}

/// The labels every environment of the review run_id of owner's carries, which list them all.
pub fn run_labels(owner: &str, run_id: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("owner".to_string(), owner.to_string()),
        ("product".to_string(), "whooper".to_string()),
        ("run".to_string(), run_id.to_string()),
    ])
}

/// The labels of the review run_id's environments in phase.
pub fn phase_labels(owner: &str, run_id: &str, phase: &str) -> BTreeMap<String, String> {
    let mut labels = run_labels(owner, run_id);
    labels.insert("phase".into(), phase.into());
    labels.insert("job".into(), "review".into());
    labels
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

/// Refuses, before anything is made, a review on provider name by agent at level, or a swarm's agent
/// with job "swarm", that eevee can't run there as Whooper needs, naming the CLI, the level, and what
/// to set: level ask, whose approvals nobody in an environment can answer; and Devin below full,
/// which eevee gives no folder but the one it starts in, the head's checkout, so it couldn't write a
/// review's findings in /whooper/run, or a swarm agent's answer beside it. At full it warns, once per
/// process and job, that the agent runs every command with its model login in the environment: as the
/// run starts rather than as the config loads, so the page's frequent status reads print nothing.
pub fn check_level(agent: &str, level: ReviewLevel, name: &str, job: &str) -> Result<()> {
    let config = crate::config::config_path().display().to_string();
    let (command, jobs, what) = match job {
        "swarm" => (
            "whooper-swarm",
            "swarms",
            "its answer anywhere but the PR's checkout",
        ),
        _ => ("whooper-review", "reviews", "its findings in /whooper/run"),
    };
    match (agent, level) {
        (_, ReviewLevel::Ask) => crate::fail!(
            "{command}: {jobs} run on provider {name}, where [agents.{agent}] review_level ask can't run: eevee runs level ask only on this Mac, where you answer the agent's approvals; set [agents.{agent}] review_level to auto (the default) or full in {config}, or run {jobs} locally with [whooper] {job} = \"local\" in eevee's config"
        ),
        ("devin", ReviewLevel::Auto) => crate::fail!(
            "{command}: {jobs} run on provider {name}, where Devin can't run at [agents.devin] review_level auto: at auto Devin writes only in the folder it starts in, the head's checkout under /workspace, and eevee gives Devin no other folder, so it couldn't write {what}; set [agents.devin] review_level = \"full\" in {config} to let Devin run every command in the provider's environment, or run {jobs} locally with [whooper] {job} = \"local\" in eevee's config"
        ),
        (_, ReviewLevel::Full) => {
            static REVIEWS: std::sync::Once = std::sync::Once::new();
            static SWARMS: std::sync::Once = std::sync::Once::new();
            let once = if job == "swarm" { &SWARMS } else { &REVIEWS };
            once.call_once(|| eprintln!("whooper: warning: {jobs} run on provider {name} at [agents.{agent}] review_level full: the agent runs every command it asks for in the provider's environment, which holds its model login, so a prompt injection in the PR could send that login to any host the repo's environment file's work_network allows, which could receive the model login; set review_level = \"auto\" to keep the agent to its CLI's sandbox there"));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Starts whooper clean --run run_id in a session of its own, whose parent is gone once it starts, so
/// stop_tree, which finds what to stop through parent process IDs, never reaches it: it deletes the
/// run's environments and snapshot within REAP_LIMIT, after this review, which pid is, ends; with
/// ask, only that ask's environments. What it prints goes to run's REAPER_LOG.
pub fn spawn_reaper(run_id: &str, run: &Path, ask: Option<u64>) {
    let mut args = vec!["--after".to_string(), std::process::id().to_string()];
    args.extend(
        ask.iter()
            .flat_map(|n| ["--ask".to_string(), n.to_string()]),
    );
    spawn_clean(run_id, run, &args);
}

/// Starts whooper clean --run run_id with args, as spawn_reaper says.
fn spawn_clean(run_id: &str, run: &Path, args: &[String]) {
    let Ok(me) = fsx::me() else {
        return;
    };
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "log=$1; shift; \"$@\" </dev/null >>\"$log\" 2>&1 &",
            "sh",
        ])
        .arg(run.join(REAPER_LOG))
        .arg(me)
        .args(["clean", "--run", run_id])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match proc::spawn(&mut command) {
        Ok(mut child) => {
            let _ = child.wait();
        }
        Err(e) => eprintln!(
            "whooper-review: couldn't start whooper clean --run {run_id} to delete what the review made on its provider: {e}"
        ),
    }
}

/// Starts whooper clean --run run_id --snapshot, as spawn_reaper starts its clean, when the run
/// whose run directory is run keeps a setup snapshot on a provider, as Remove has it do: the snapshot
/// goes, and a later ask about the review sets up again. An ask that runs there meanwhile keeps its
/// environment, which it deletes as it ends.
pub fn delete_snapshot_later(run_id: &str, run: &Path) {
    let kept =
        fsx::read_json(&run.join("run.json")).is_some_and(|ran| ran["place"][SNAPSHOT].is_string());
    if kept {
        spawn_clean(run_id, run, &["--snapshot".to_string()]);
    }
}

impl Place {
    /// Starts the provider place names, in a session of its own, for job of the run run_id, whose
    /// agent runs on the AI agent, whose run directory is run and work folder work, with the job's
    /// time limit, which runs from now.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        place: ReviewPlace,
        job: Job,
        agent: &str,
        state: &Path,
        run_id: &str,
        run: &Path,
        work: &Path,
        limit: Duration,
    ) -> Result<Place> {
        let deadline = Instant::now() + limit;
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
        // The agent's environment lives its setup's time, eevee's at most, and its CLI's.
        let longest = limit + eevee::spec::DEFAULT_SETUP_TIMEOUT + LIFETIME_MARGIN;
        if longest.as_secs() > capabilities.max_lifetime_seconds {
            return Err(failed(
                &name,
                "run the review",
                format!(
                    "its environments live at most {} seconds, less than {} plus 15 minutes",
                    capabilities.max_lifetime_seconds,
                    match job {
                        Job::Review => "[review] timeout_minutes",
                        Job::Swarm { .. } => "the swarm agent's time limit",
                        Job::Ask { .. } => "[ask] timeout_minutes",
                    }
                ),
            ));
        }
        let staging = work.join("provider");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        let started = Instant::now();
        let records = Arc::new(Records {
            name: name.clone(),
            job: job.clone(),
            owner: owner(state),
            run_id: run_id.to_string(),
            run: run.to_path_buf(),
            state: state.to_path_buf(),
            environment: place.environment.path.clone(),
            started,
        });
        let provider = Arc::new(provider);
        let runner = Runner::new(
            Arc::clone(&provider),
            name.clone(),
            place.environment.file.clone(),
            eevee::spec::SNAPSHOT_FOLDER,
            records.clone(),
        )
        .part_size(put_part())
        .start_limit(eevee::spec::DEFAULT_SETUP_TIMEOUT);
        let place = Place {
            name,
            job,
            agent: agent.to_string(),
            provider,
            runner: Arc::new(runner),
            records,
            environment: place.environment,
            owner: owner(state),
            state: state.to_path_buf(),
            run_id: run_id.to_string(),
            run: run.to_path_buf(),
            staging,
            snapshot: None,
            path: String::new(),
            limit,
            deadline,
            setup_deadline: None,
            test_gaps: Duration::ZERO,
            ended: Arc::new(AtomicBool::new(false)),
            checkout: None,
            near: None,
            reaped: Arc::new(AtomicBool::new(false)),
            sandbox: Mutex::new(None),
            secret: None,
            held: Mutex::new(None),
            early: None,
            discards: Vec::new(),
            losses: AtomicU32::new(0),
            started,
            keep: None,
            sandbox_until: Mutex::new(None),
            kept: None,
        };
        update_place(run, &place.name, |_| {})?;
        place.watch_stop();
        Ok(place)
    }

    /// Starts the thread that starts whooper clean --run once a stop comes, until the review's use
    /// of the provider ends.
    fn watch_stop(&self) {
        let (ended, reaped) = (self.ended.clone(), self.reaped.clone());
        let (run_id, run, ask) = (self.run_id.clone(), self.run.clone(), self.ask());
        std::thread::spawn(move || {
            while !ended.load(Ordering::SeqCst) {
                if proc::stopping() {
                    if !reaped.swap(true, Ordering::SeqCst) {
                        spawn_reaper(&run_id, &run, ask);
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    /// The repo's environment file, whose size and network the review's prompt names.
    pub fn environment(&self) -> &EnvironmentFile {
        &self.environment
    }

    /// Has the review's sandbox live limit longer, the test-gaps step's limit, before it is asked
    /// for (ask_sandbox_early, open_sandbox).
    pub fn set_test_gaps(&mut self, limit: Duration) {
        self.test_gaps = limit;
    }

    /// Has the review keep its sandbox for its follow-ups once it ends (keep_sandbox), before the
    /// sandbox is asked for, so it is asked to live that much longer.
    pub fn set_keep(&mut self, keep: Keep) {
        if matches!(self.job, Job::Review) && keep.minutes > 0.0 {
            self.keep = Some(keep);
        }
    }

    /// Whether the review keeps its sandbox for its follow-ups once it ends, while it is open.
    pub fn keeps_sandbox(&self) -> bool {
        self.keep.is_some() && self.sandbox_opened() && !proc::stopping()
    }

    /// When the review's time limit passes, which the setup and the agent's steps share.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The file in the run directory that keeps what the setup printed: a swarm's own setup's goes
    /// beside the review's.
    fn setup_log(&self) -> &'static str {
        match self.job {
            Job::Review => "setup.log",
            Job::Swarm { .. } | Job::Ask { .. } => SWARM_SETUP_LOG,
        }
    }

    /// The ask, for a swarm agent's or an ask's place.
    fn ask(&self) -> Option<u64> {
        match self.job {
            Job::Review => None,
            Job::Swarm { ask, .. } | Job::Ask { ask } => Some(ask),
        }
    }

    /// The labels of the job's environments in phase: a swarm agent's say job swarm, its angle, and
    /// its ask.
    fn labels(&self, phase: &str) -> BTreeMap<String, String> {
        self.records.labels(phase)
    }

    /// Records in run.json's place that step ran at where, such as "provider" or "this Mac"; a swarm's
    /// own setup as "swarm setup", and so on, beside the review's.
    pub fn note_ran(&self, step: &str, at: &str) {
        self.records.note_ran(step, at)
    }

    /// Prepares the snapshot each agent step starts from, within the review's time limit: the
    /// checkouts of head_sha and merge_base from core, and, unless setup is false, the repo's setup
    /// command, whose output, its secrets replaced, goes in the run directory's setup.log, and whose
    /// newest line goes to noted about every second while it prints, "" for a line it can't show.
    /// Returns what the setup printed on its standard output, for the prompt.
    pub fn prepare(
        &mut self,
        core: &Path,
        head_sha: &str,
        merge_base: &str,
        setup: bool,
        noted: &dyn Fn(&str),
    ) -> Result<String> {
        self.prepare_in(core, head_sha, Some(merge_base), setup, noted)
    }

    /// The setup's budget.
    fn setup_limit(&self) -> Duration {
        SETUP_LIMIT
    }

    /// Starts each environment of the job from store's snapshot, with the image's PATH its build saw,
    /// checking out head and merge base first from pack, the objects they hold that the store's commit
    /// lacks, which goes in the staging folder.
    pub fn use_store(
        &mut self,
        snapshot: &str,
        path: &str,
        pack: &[u8],
        head: &str,
        merge_base: &str,
    ) -> Result<()> {
        let file = self.staging.join("store-checkout.pack");
        fs::write(&file, pack)?;
        self.snapshot = Some(SnapshotId(snapshot.to_string()));
        self.path = path.to_string();
        self.checkout = Some(StoreCheckout::Checkout {
            pack: file,
            head: head.to_string(),
            base: merge_base.to_string(),
        });
        Ok(())
    }

    /// The request for the review's sandbox for the agent `agent`, from snapshot, with the
    /// idempotency key's word key: None, saying why, when the agent has none or its hosts can't be
    /// read.
    fn sandbox_request(
        &self,
        agent: &str,
        snapshot: SnapshotId,
        key: &str,
    ) -> Option<(eevee::registry::Cli, CreateRequest)> {
        let cli = cli_of(agent)?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let hosts = match cli.hosts(&home) {
            Ok(hosts) => hosts,
            Err(e) => {
                eprintln!(
                    "whooper-review: no sandbox for the review, so each step makes an environment of its own: {}",
                    e.message
                );
                return None;
            }
        };
        let request = self.runner.work_request(runner::Work {
            from: Some(snapshot),
            hosts,
            secrets: vec![cli.secret().to_string()],
            // The test-gaps step, beside the agent, which may start just before the review's
            // deadline, and the steps after both, examples and mutation, may run past it, each to
            // its own limit; the provider's longest lifetime at most.
            // A review that keeps its sandbox for its follow-ups has it live KEEP_LIFETIME more at
            // most; its keeper deletes it once no follow-up uses it (src/kept.rs).
            lifetime: self.deadline.saturating_duration_since(Instant::now())
                + self.test_gaps
                + AFTER_AGENT
                + LIFETIME_MARGIN
                + match self.keep {
                    Some(_) => crate::kept::KEEP_LIFETIME,
                    None => Duration::ZERO,
                },
            key: format!("{}-{key}-{}", self.run_id, self.owner),
        });
        if key != "sandbox-early" || self.keep.is_some() {
            *self.sandbox_until.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(crate::kept::now_ms() + request.definition.lifetime_seconds as i64 * 1000);
        }
        Some((cli, request))
    }

    /// Asks for the review's sandbox at the review's start, before the fetch and GitHub's reads,
    /// from the snapshot of the newest dependency store of the repo's recipe (stores::newest), on a
    /// thread of its own, since creating it takes about half a minute: most reviews start from
    /// that store (55 of 58 on one repository). open_sandbox then uses it when the review starts
    /// from that store, and deletes it otherwise, a near miss's or a miss's review, or one from an
    /// older store, which then asks for its own as before.
    pub fn ask_sandbox_early(&mut self, repo: &str, agent: &str) {
        if !matches!(self.job, Job::Review) || self.early.is_some() {
            return;
        }
        let Some(store) = crate::stores::newest(&self.state, &self.name, repo, &self.environment)
        else {
            return;
        };
        let snapshot = SnapshotId(store.snapshot.clone());
        let Some((_, request)) = self.sandbox_request(agent, snapshot, "sandbox-early") else {
            return;
        };
        self.early = Some(
            self.runner
                .ask(request, "the review's sandbox", self.deadline),
        );
    }

    /// Deletes the sandbox ask_sandbox_early asked for unless it is of snapshot, the store the
    /// review starts from: at once for a near miss or a miss, whose setup takes minutes.
    pub fn keep_early_only(&mut self, snapshot: Option<&str>) {
        if let Some(early) = self.early.take() {
            match early.from.as_ref().map(|s| s.0.as_str()) == snapshot {
                true => self.early = Some(early),
                false => self.discard_early(early),
            }
        }
    }

    /// Deletes the sandbox ask_sandbox_early asked for, which the review doesn't use, once its
    /// create ends, on a thread end waits for.
    fn discard_early(&mut self, early: Asked) {
        self.discards.push(early.discard(&self.runner));
    }

    /// Opens the review's sandbox, on a thread of its own, as soon as the snapshot the review's
    /// environments start from is known (a dependency store's, with its checkout, or the review's
    /// own): one environment from it (eevee-env's Runner::open), which the agent `agent` and every
    /// step that runs the PR's code then use (eevee's ProviderPlacement::environment,
    /// src/review/env_step.rs), each step in copies of the checkouts of its own, so the review
    /// restores the snapshot once, ahead of the agent, rather than once per step. It reaches the
    /// agent's hosts and work_network's, holds the agent's login secret, which eevee gives the
    /// agent and the steps' commands go without, and has work_resources' CPUs and memory; the
    /// checkout from the store and the repo's start command run there once, side by side, the
    /// start command held running until the review ends, and what git doesn't track is noted
    /// with the checkout. The start command gets /workspace as the snapshot left it, so it can't
    /// count on the checkouts or the store's unpacked folders, and what it writes in a checkout
    /// may be missing from a step's copy (README's `start`); a database's own files, which the
    /// setup left there, are all a start command like `make db` needs. The environment
    /// ask_sandbox_early asked for is used when it is of the same snapshot. One that doesn't open
    /// leaves each step to make its own, as before.
    pub fn open_sandbox(&mut self, agent: &str) {
        let Some(snapshot) = self.snapshot.clone() else {
            if let Some(early) = self.early.take() {
                self.discard_early(early);
            }
            return;
        };
        let early = match self.early.take() {
            Some(early) if early.from.as_ref() == Some(&snapshot) => Some(early),
            Some(early) => {
                self.discard_early(early);
                None
            }
            None => None,
        };
        self.secret = cli_of(agent).map(|cli| cli.secret().to_string());
        if let Err(Some(early)) = self.open_from(agent, snapshot, "sandbox", early) {
            self.discard_early(early);
        }
    }

    /// Starts opening the review's sandbox for agent from snapshot (open_sandbox), with the
    /// idempotency key's word key, using early when given; gives early back when it doesn't start.
    fn open_from(
        &self,
        agent: &str,
        snapshot: SnapshotId,
        key: &str,
        early: Option<Asked>,
    ) -> std::result::Result<(), Option<Asked>> {
        let handle = self.opening(agent, snapshot, key, early)?;
        *self.sandbox.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sandbox::Opening(handle));
        Ok(())
    }

    /// open_from's thread opening the sandbox. Once it opened, a command runs there first, so a
    /// sandbox the provider stopped as it opened (gone), which every step and the agent would run
    /// into only after their minutes there, is found before any of them uses it: the file a step
    /// waits for then stays unwritten, and sandbox opens a new one in its place.
    fn opening(
        &self,
        agent: &str,
        snapshot: SnapshotId,
        key: &str,
        early: Option<Asked>,
    ) -> std::result::Result<std::thread::JoinHandle<Opened>, Option<Asked>> {
        let Some((cli, request)) = self.sandbox_request(agent, snapshot, key) else {
            return Err(early);
        };
        let (puts, checkout, limit) = match &self.checkout {
            Some(checkout) => {
                let pack = match checkout.pack().map(fs::read).transpose() {
                    Ok(pack) => pack.unwrap_or_default(),
                    Err(e) => {
                        eprintln!(
                            "whooper-review: the review's sandbox didn't open, so each step makes an environment of its own: couldn't read the store checkout's pack: {e}"
                        );
                        return Err(early);
                    }
                };
                let (puts, command) = store_ready(
                    checkout,
                    pack,
                    Some(&self.environment.file.work_resources.memory),
                );
                (
                    puts,
                    (
                        command,
                        "the checkout from the dependency store".to_string(),
                    ),
                    eevee::spec::DEFAULT_SETUP_TIMEOUT,
                )
            }
            None => (
                Vec::new(),
                (
                    EnvCommand::sh(
                        crate::review::env_step::NOTE_UNTRACKED,
                        Vec::<String>::new(),
                    ),
                    "listing what git doesn't track".to_string(),
                ),
                crate::review::env_step::ASK_LIMIT,
            ),
        };
        // One heavy go command at a time in the sandbox, which the agent and the steps share.
        let memory = &self.environment.file.work_resources.memory;
        let checkout = (
            crate::review::go_lock::first(checkout.0, memory),
            checkout.1,
        );
        let open = runner::Open {
            request,
            puts,
            checkout: Some(checkout),
            checkout_limit: limit,
            start: true,
            hold: true,
            unset: vec![cli.secret().to_string()],
            deadline: self.deadline,
            what: "the review's sandbox".into(),
        };
        let file = self.staging.join(SANDBOX_FILE);
        let _ = fs::remove_file(&file);
        let opening = self.runner.open(open, early);
        let provider = self.provider.clone();
        // The file a step started meanwhile waits for says the sandbox's id, or why there is none.
        Ok(std::thread::spawn(move || {
            let opened = match opening.wait() {
                Ok(sandbox) => match crate::review::env_step::exec_at(
                    &provider,
                    &sandbox.id,
                    vec!["true".into()],
                    "/",
                    Instant::now() + crate::review::env_step::ASK_LIMIT,
                    &mut |_, _| {},
                ) {
                    Err(e) if gone(e.kind, &e.message) => {
                        return Opened::Lost(sandbox, e.to_string());
                    }
                    _ => Opened::Open(sandbox),
                },
                Err(why) => Opened::Not(why),
            };
            let _ = fsx::write_file(
                &file,
                &match &opened {
                    Opened::Open(sandbox) => sandbox.id.0.clone(),
                    Opened::Lost(..) => unreachable!("a lost sandbox returned above"),
                    Opened::Not(why) => format!("none {why}"),
                },
                false,
            );
            opened
        }))
    }

    /// Once step ran in the review's sandbox, whether the provider stopped it: when a step said so
    /// (LOST_FILE, naming the sandbox), or, with probe, when a command there fails as gone says.
    /// The first time, the stopped sandbox goes and a new one opens from the same snapshot, as
    /// open_sandbox opened the first, with the start command run there, for the steps after it
    /// (true); after that, the steps after it make environments of their own (false); with the
    /// step that said so. None while the sandbox lives, or when there is none.
    pub fn recover(&self, agent: &str, probe: bool) -> Option<(bool, Option<String>)> {
        let id = self.sandbox().filter(|_| !proc::stopping())?;
        let lost = self.staging.join(LOST_FILE);
        let said = fs::read_to_string(&lost).ok().and_then(|text| {
            let mut lines = text.lines();
            (lines.next() == Some(id.as_str()))
                .then(|| lines.next().unwrap_or_default().to_string())
        });
        let probed = || {
            matches!(
                crate::review::env_step::exec_at(
                    &self.provider,
                    &EnvironmentId(id.clone()),
                    vec!["true".into()],
                    "/",
                    Instant::now() + crate::review::env_step::ASK_LIMIT,
                    &mut |_, _| {},
                ),
                Err(e) if gone(e.kind, &e.message)
            )
        };
        if said.is_none() && !(probe && probed()) {
            return None;
        }
        let losses = self.losses.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(mut sandbox) = self.held.lock().unwrap_or_else(|e| e.into_inner()).take() {
            sandbox.release();
        }
        self.runner.delete(&EnvironmentId(id));
        let _ = fs::remove_file(&lost);
        let snapshot = self.snapshot.clone().filter(|_| losses == 1);
        let opened = snapshot.is_some_and(|snapshot| {
            self.open_from(agent, snapshot, "sandbox-again", None)
                .is_ok()
        });
        if !opened {
            let _ = fsx::write_file(
                &self.staging.join(SANDBOX_FILE),
                &format!("none {STOPPED}"),
                false,
            );
            *self.sandbox.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sandbox::Open(None));
        }
        Some((opened, said))
    }

    /// Notes in run.json's `seconds` how long since the place was made key came.
    pub fn note_since_start(&self, key: &str) {
        note_seconds(&self.run, &self.name, key, self.started);
    }

    /// Whether open_sandbox started opening the review's sandbox.
    fn sandbox_opened(&self) -> bool {
        self.sandbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// The review's sandbox's id once it opened, waiting for it, or None when there is none. One
    /// the provider stopped as it opened (opening) is deleted and, as recover does, the first
    /// time replaced by a new one from the same snapshot, which this then waits for; after that,
    /// each step makes an environment of its own.
    pub fn sandbox(&self) -> Option<String> {
        let mut slot = self.sandbox.lock().unwrap_or_else(|e| e.into_inner());
        let id = loop {
            match slot.take() {
                Some(Sandbox::Opening(handle)) => match handle.join() {
                    Ok(Opened::Open(sandbox)) => {
                        let id = sandbox.id.0.clone();
                        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = Some(sandbox);
                        break Some(id);
                    }
                    Ok(Opened::Lost(mut sandbox, why)) => {
                        let losses = self.losses.fetch_add(1, Ordering::SeqCst) + 1;
                        sandbox.release();
                        self.runner.delete(&sandbox.id);
                        let again = (self.snapshot.clone())
                            .filter(|_| losses == 1 && !proc::stopping())
                            .and_then(|snapshot| {
                                self.opening(&self.agent, snapshot, "sandbox-again", None)
                                    .ok()
                            });
                        eprintln!(
                            "whooper-review: the provider's sandbox stopped as it opened; {}: {why}",
                            match again {
                                Some(_) => "starting a new one",
                                None => "each step makes an environment of its own",
                            }
                        );
                        match again {
                            Some(handle) => *slot = Some(Sandbox::Opening(handle)),
                            None => {
                                let _ = fsx::write_file(
                                    &self.staging.join(SANDBOX_FILE),
                                    &format!("none {STOPPED}"),
                                    false,
                                );
                                break None;
                            }
                        }
                    }
                    Ok(Opened::Not(why)) => {
                        eprintln!(
                            "whooper-review: the review's sandbox didn't open, so each step makes an environment of its own: {why}"
                        );
                        break None;
                    }
                    Err(_) => break None,
                },
                Some(Sandbox::Open(id)) => break id,
                None => return None,
            }
        };
        *slot = Some(Sandbox::Open(id.clone()));
        id
    }

    /// What puts a file into the agent's copy of the run directory in the review's sandbox while the
    /// agent runs, waiting for the sandbox to open; None when it didn't open, as the agent then runs
    /// in an environment of its own.
    pub fn run_put(&self) -> Option<RunPut> {
        let id = self.sandbox()?;
        Some(RunPut {
            provider: self.provider.clone(),
            sandbox: EnvironmentId(id),
            name: self.name.clone(),
        })
    }

    /// Whether the setup's budget, which a top-up and a setup from the image after it share, has
    /// time left.
    pub fn setup_time_left(&self) -> bool {
        self.setup_deadline
            .is_none_or(|deadline| Instant::now() < deadline)
    }

    /// A near miss (src/stores.rs): prepares the review's own snapshot as prepare does, but makes the
    /// setup environment from the store's snapshot, checks out
    /// the head and the merge base over it from pack (the objects they hold that the store's commit
    /// lacks), unpacks the store's archives, and runs the repo's setup on top, so installs fetch
    /// only the difference and migrations apply only new ones; then keeps the archived folders as
    /// archives again (store_layout's rearchive) before the snapshot, which each environment from it unpacks.
    /// The store itself is never written: only this setup environment's copy changes. The setup gets
    /// the store's commit as WHOOPER_STORE_COMMIT, so it can tell what changed since, such as which
    /// migrations the store's databases lack. Returns what the setup printed and how long the setup
    /// command took.
    pub fn prepare_near(
        &mut self,
        core: &Path,
        head_sha: &str,
        merge_base: &str,
        store: &crate::stores::Store,
        pack: &[u8],
        noted: &dyn Fn(&str),
    ) -> Result<(String, Duration)> {
        self.near = Some(NearStart {
            snapshot: store.snapshot.clone(),
            commit: store.commit.clone(),
            pack: pack.to_vec(),
            took: Duration::ZERO,
        });
        let printed = self.prepare_in(core, head_sha, Some(merge_base), true, noted);
        let took = self.near.take().map(|n| n.took).unwrap_or_default();
        let printed = printed?;
        self.checkout = Some(StoreCheckout::Unpack);
        update_place(&self.run, &self.name, |place| {
            place.insert(SNAPSHOT_ARCHIVES.into(), json!(true));
        })?;
        Ok((printed, took))
    }

    /// The job's check for its agent's CLI in an environment of the image (cli_check).
    fn cli_check(&self) -> Option<String> {
        cli_check(&self.agent, &self.environment.file.image, &self.job)
    }

    fn prepare_in(
        &mut self,
        core: &Path,
        head_sha: &str,
        merge_base: Option<&str>,
        setup: bool,
        noted: &dyn Fn(&str),
    ) -> Result<String> {
        // A setup from the image after a failed top-up gets what is left of the same budget.
        let deadline = match self.setup_deadline {
            Some(earlier) => earlier,
            None => self.deadline.min(Instant::now() + self.setup_limit()),
        };
        self.setup_deadline = Some(deadline);
        let command = match self.environment.file.setup.as_ref().filter(|_| setup) {
            Some(steps) => Some(self.setup_script(steps, core, head_sha, merge_base)?),
            None => None,
        };
        let base = merge_base.unwrap_or("");
        // The image's lack of the agent's CLI ends the setup before its checkouts (cli_check).
        let check = self.cli_check().unwrap_or_default();
        // A near miss's checkouts go over the store's, from the pack of what it lacks, which also
        // unpacks the store's archives; else a shallow repository of the head and the merge base
        // goes in, in parts (one put carries at most 64 MiB, and example-org/example-monorepo's is 109 MB), which
        // checkouts() joins, unpacks, and checks out.
        let (put, checkout) = match &self.near {
            Some(near) => (
                Put {
                    at: STORE_PARTS_AT.into(),
                    bytes: near.pack.clone(),
                    doing: "put the store checkout's pack".into(),
                },
                Checkout {
                    command: EnvCommand::sh(
                        &(check.clone() + &adopt_store() + &store_layout().checkout()),
                        [
                            match near.pack.is_empty() {
                                true => "",
                                false => STORE_PARTS_AT.trim_start_matches("/workspace/"),
                            },
                            head_sha,
                            base,
                        ],
                    ),
                    doing: "check out the head and the merge base over the store".into(),
                    limit: CHECKOUT_LIMIT,
                },
            ),
            None => (
                Put {
                    at: PARTS_AT.into(),
                    bytes: self.shallow_repo(core, head_sha, merge_base)?,
                    doing: "put the repository".into(),
                },
                Checkout {
                    command: EnvCommand::sh(&(check + &checkouts()), [head_sha, base]),
                    doing: "check out the head and the merge base".into(),
                    limit: CHECKOUT_LIMIT,
                },
            ),
        };
        // A near miss's archived folders become archives again before the check for the setup's
        // secrets, which then reads them in the tars, as grep -r follows no link into memory.
        let mut after = Vec::new();
        if self.near.is_some() {
            after.push((
                EnvCommand::sh(&store_layout().rearchive(), Vec::<String>::new()),
                "archive the topped-up folders again".to_string(),
                true,
            ));
        }
        let mint = || self.mint();
        let log = self.run.join(self.setup_log());
        let logged = |text: &str| {
            if let Err(e) = fs::write(&log, text) {
                eprintln!("whooper-review: couldn't write {}: {e}", log.display());
            }
        };
        let made = self.runner.prepare(Prepare {
            from: self.near.as_ref().map(|n| SnapshotId(n.snapshot.clone())),
            key: match self.job {
                // A near miss's top-up has a key of its own, so a setup from the image after a
                // failed one never gets its environment back.
                Job::Review if self.near.is_some() => {
                    format!("{}-setup-near-{}", self.run_id, self.owner)
                }
                Job::Review => format!("{}-setup-{}", self.run_id, self.owner),
                Job::Swarm { ask, .. } | Job::Ask { ask } => format!(
                    "{}-swarm-{ask}-{}-setup{}-{}",
                    self.run_id,
                    std::process::id(),
                    if self.near.is_some() { "-near" } else { "" },
                    self.owner
                ),
            },
            lifetime: self.limit + LIFETIME_MARGIN,
            deadline,
            puts: vec![put],
            checkout: Some(checkout),
            setup: command.map(|c| (c, &mint as &dyn Fn() -> Minted)),
            after,
            // A store's size, and that of the snapshot an ask or a swarm agent keeps for the run's
            // later asks, count against eevee's [stores] budget_gb (eevee's eviction, src/stores.rs); a review's own
            // goes as it ends.
            measure: !matches!(self.job, Job::Review),
            noted,
            logged: &logged,
        });
        let made = made.map_err(|f| self.exit(f))?;
        if let Some(near) = &mut self.near {
            near.took = made.setup_took.unwrap_or_default();
        }
        self.snapshot = Some(made.snapshot);
        self.path = made.path;
        Ok(match made.shown.is_empty() {
            true => "the environment's setup printed nothing".into(),
            false => made.shown,
        })
    }

    /// The exit of a failure of the runner's: Whooper's words for it, with QUOTA's exit for a
    /// provider with no room.
    pub(crate) fn exit(&self, failure: Failure) -> Exit {
        let path = self.environment.path.display();
        match failure {
            Failure::Stopped => proc::stopped(),
            Failure::Time { doing, deadline } => self.ended_by_time(deadline, &doing),
            Failure::Provider { doing, error } => call_failed(&self.name, &doing, error),
            Failure::Exited {
                stage: Stage::Checkout,
                code: CLI_MISSING,
                ..
            } => Exit::new(
                1,
                format!(
                    "whooper-review: {}",
                    cli_missing(&self.agent, &self.environment.file.image, &self.job)
                ),
            ),
            Failure::Exited {
                stage: Stage::Checkout,
                code,
                printed,
            } => Exit::new(
                1,
                match self.near {
                    Some(_) => format!(
                        "whooper-review: the checkouts over the store in the setup environment failed, exiting {code}: {}",
                        printed.trim()
                    ),
                    None => format!(
                        "whooper-review: the checkouts in the setup environment failed, exiting {code}: {}; the image needs git and tar",
                        printed.trim()
                    ),
                },
            ),
            Failure::Exited {
                stage: Stage::Setup,
                code,
                ..
            } => Exit::new(
                1,
                format!(
                    "whooper-review: the repo's setup command, in {path}, exited {code} in the setup environment"
                ),
            ),
            Failure::Exited {
                stage: Stage::After(doing),
                code,
                printed,
            } => Exit::new(
                1,
                format!(
                    "whooper-review: couldn't {doing}, exiting {code}: {}",
                    printed.trim()
                ),
            ),
            Failure::SecretsLeft(found) => {
                let found: Vec<String> = found
                    .iter()
                    .map(|(name, file)| {
                        format!(
                            "{}/{file} holds the value of {name}",
                            eevee::spec::SNAPSHOT_FOLDER
                        )
                    })
                    .collect();
                Exit::new(
                    1,
                    format!(
                        "whooper-review: the repo's setup command, in {path}, left a setup secret's value in /workspace, which the snapshot would give the review's agent: {}; have the setup keep secrets outside /workspace, such as in a file under /tmp or in its own environment variables",
                        fsx::listed(&found, 5)
                    ),
                )
            }
            Failure::Local(why) => Exit::new(1, format!("whooper-review: {why}")),
        }
    }

    /// The script the setup environment runs (eevee-env's Setup::script): a command as it is, or the
    /// steps' script, which installs the projects the PR changes (head against merge_base, from the
    /// clone core), or every project in a store's build, with each install seeing only its own token
    /// and the settings later steps need written to SETUP_ENV. A store's build exports STORE_VARIABLE
    /// first, and a near miss's top-up WHOOPER_STORE_COMMIT, the store's commit.
    fn setup_script(
        &self,
        setup: &eevee_env::Setup,
        core: &Path,
        head_sha: &str,
        merge_base: Option<&str>,
    ) -> Result<String> {
        let changes = match merge_base {
            None => eevee_env::Changes::Everything,
            Some(base) => match crate::stores::git(core).changed_between(base, head_sha) {
                Ok(files) => eevee_env::Changes::Files(files),
                Err(why) => {
                    eprintln!(
                        "whooper-review: couldn't list the PR's changed files ({why}), so the setup's steps install every project"
                    );
                    eevee_env::Changes::Everything
                }
            },
        };
        let context = eevee_env::Context::new("head", eevee::spec::SNAPSHOT_FOLDER)
            .and_then(|c| c.settings_file(SETUP_ENV))
            .map_err(|e| Exit::new(1, format!("whooper-review: {e}")))?
            .changes(changes)
            .secrets(self.environment.file.secret_names());
        let script = setup.script(&context);
        Ok(match &self.near {
            Some(near) => format!(
                "WHOOPER_STORE_COMMIT={}; export WHOOPER_STORE_COMMIT\n{script}",
                near.commit
            ),
            None => script,
        })
    }

    /// The setup secrets Whooper makes on this Mac (eevee-env's Minter): each from its source, a
    /// command, the Keychain, a variable, or a file. One that fails is left out, which the review's
    /// log says, with how to mend it, so the setup runs without it, as it would without a provider's
    /// secret.
    pub(crate) fn mint(&self) -> Minted {
        let minting = eevee_env::Minter::default().mint(&self.environment.file.setup_secrets);
        for failure in &minting.failures {
            eprintln!(
                "whooper-review: couldn't mint setup secret {} from {}: {}, so the setup runs without it; {}",
                failure.name,
                failure.source,
                failure.why,
                match &failure.fix {
                    Some(fix) => fix.clone(),
                    None => format!(
                        "check that its source, in setup_secrets of {}, works on this Mac",
                        self.environment.path.display()
                    ),
                }
            );
        }
        minting.minted
    }

    /// The error of a setup that didn't get doing done by deadline: the job's own time limit, the
    /// setup's budget (SETUP_LIMIT), or a limit of the command's own, such as the checkouts'.
    fn ended_by_time(&self, deadline: Instant, doing: &str) -> Exit {
        let message = if deadline != self.deadline && Some(deadline) == self.setup_deadline {
            format!(
                "whooper-review: the setup environment on provider {} didn't {doing} within the setup's {}-minute budget, so the review stopped",
                self.name,
                self.setup_limit().as_secs() / 60
            )
        } else if deadline != self.deadline {
            format!(
                "whooper-review: the setup environment on provider {} didn't {doing} within that command's time limit",
                self.name
            )
        } else {
            match self.job {
                Job::Review => format!(
                    "whooper-review: the setup environment passed the review's {} limit before it could {doing}",
                    fsx::limit_text(self.limit.as_secs_f64())
                ),
                // A swarm agent's or an ask's limit runs from its ask's start, which may be well
                // before this.
                Job::Swarm { .. } => format!(
                    "whooper-review: the setup environment passed the swarm agent's time limit before it could {doing}"
                ),
                Job::Ask { .. } => format!(
                    "whooper-review: the setup environment passed the ask's time limit before it could {doing}"
                ),
            }
        };
        Exit::new(1, message)
    }

    /// A tar of a shallow git repository holding head_sha and merge_base, as head/.git, made from
    /// the clone core in the review's work folder (eevee-env's Git::shallow).
    fn shallow_repo(
        &self,
        core: &Path,
        head_sha: &str,
        merge_base: Option<&str>,
    ) -> Result<Vec<u8>> {
        let mut commits = vec![head_sha];
        commits.extend(merge_base);
        crate::stores::git(core)
            .shallow(&commits, &self.staging, store_layout().checkout_name())
            .map_err(|why| Exit::new(1, format!("whooper-review: {why}")))
    }

    /// An agent step of the review, whose run directory is run, from the snapshot prepare made, with
    /// skills, the skills the review loads, of the run directory's.
    pub fn step(&self, run: &Path, skills: &[String]) -> Step {
        self.step_of(StepKind::Review, run, skills, "review")
    }

    /// The swarm agent's step, from the swarm's snapshot (use_snapshot or prepare), with skills, the
    /// skills the review loaded, of the run directory's, carrying its conversation's state (Carry).
    pub fn swarm_step(&self, skills: &[String], carry: Carry) -> Step {
        let mut step = self.step_of(StepKind::Swarm, &self.run, skills, "swarm");
        step.carry = Some(carry);
        step
    }

    /// An ask's step (src/ask_place.rs), from the review's snapshot (use_snapshot), with skills, the
    /// skills the review loaded, carrying its conversation's state.
    pub fn ask_step(&self, skills: &[String], carry: Carry) -> Step {
        let mut step = self.step_of(StepKind::Ask, &self.run, skills, "ask");
        // A session in a kept sandbox never pauses, so it carries nothing (use_kept).
        if self.kept.is_none() {
            step.carry = Some(carry);
        }
        step
    }

    fn step_of(&self, kind: StepKind, run: &Path, skills: &[String], phase: &str) -> Step {
        let mut env = BTreeMap::from([
            ("WHOOPER_RUN_ID".to_string(), self.run_id.clone()),
            ("WHOOPER_RUN".to_string(), RUN_AT.to_string()),
            ("WHOOPER_HEAD".to_string(), HEAD_AT.to_string()),
            ("WHOOPER_BASE".to_string(), BASE_AT.to_string()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ]);
        // What a setup's steps installed, the review's own or its store's, the agent's commands
        // find without a network: the caches under /workspace and the tools' offline settings,
        // as the steps wrote them to SETUP_ENV.
        let file = &self.environment.file;
        for setup in [file.setup.as_ref(), file.store_setup()]
            .into_iter()
            .flatten()
        {
            for (name, value) in setup.settings(eevee::spec::SNAPSHOT_FOLDER) {
                env.entry(name).or_insert(value);
            }
        }
        let bin = format!("{MOUNT_AT}/bin");
        env.insert(
            "PATH".into(),
            match self.path.is_empty() {
                true => bin,
                false => format!("{bin}:{}", self.path),
            },
        );
        Step {
            kind,
            provider: self.provider.clone(),
            name: self.name.clone(),
            image: self.environment.file.image.clone(),
            resources: self.environment.file.resources.clone(),
            labels: self.labels(phase),
            snapshot: self.snapshot.as_ref().map(|s| s.0.clone()),
            staging: self.staging.join("whooper"),
            env,
            hosts: self.environment.file.work_hosts.clone(),
            start: self.environment.file.start.clone(),
            run: run.to_path_buf(),
            record: self.run.clone(),
            skills: skills.to_vec(),
            seen: Mutex::new(Vec::new()),
            carry: None,
            checkout: self.checkout.clone(),
            sandbox: match kind {
                StepKind::Review => self.sandbox(),
                StepKind::Ask => self.kept.clone(),
                StepKind::Swarm => None,
            },
            cli_check: self.cli_check().map(|check| {
                (
                    check,
                    cli_missing(&self.agent, &self.environment.file.image, &self.job),
                )
            }),
        }
    }

    /// The variable that runs a step of the review that runs the PR's code in an environment of its
    /// own from the snapshot (src/review/env_step.rs), as its name and value.
    pub fn step_variable(&self, head: &Path, base: &Path) -> (String, String) {
        let place = crate::review::env_step::StepPlace {
            provider: self.name.clone(),
            image: self.environment.file.image.clone(),
            resources: self.environment.file.resources.clone(),
            snapshot: self
                .snapshot
                .as_ref()
                .map(|s| s.0.clone())
                .unwrap_or_default(),
            owner: self.owner.clone(),
            run_id: self.run_id.clone(),
            record: self.run.clone(),
            hosts: self.environment.file.work_hosts.clone(),
            start: self.environment.file.start.clone(),
            teardown: self.environment.file.teardown.clone(),
            head: head.to_path_buf(),
            base: base.to_path_buf(),
            checkout: self.checkout.clone(),
            sandbox: self
                .sandbox_opened()
                .then(|| self.staging.join(SANDBOX_FILE)),
            unset: self.secret.iter().cloned().collect(),
        };
        (crate::review::env_step::VAR.to_string(), place.to_json())
    }

    /// Ends the review's use of the provider: deletes any environment of the run's the provider still
    /// lists, as one whose delete eevee left going when a stop ended its step, and the review's own
    /// snapshot, unless an ask or a swarm agent uses it now, the last of which then deletes it
    /// (swarm_place::end_review). run.json keeps each environment a delete failed for, for whooper
    /// clean. A stop that came before this and found no thread to see it starts whooper clean --run
    /// too, which deletes the snapshot as well. Returns the review's sandbox's peak memory as the
    /// teardown's summary (note_peak).
    pub fn end(mut self) -> Option<String> {
        // A sandbox asked for early that nothing used, and those being deleted, end first, so
        // none is created after the list below.
        if let Some(early) = self.early.take() {
            self.discard_early(early);
        }
        for discard in std::mem::take(&mut self.discards) {
            let _ = discard.join();
        }
        // The review's sandbox gets the repo's teardown command first, as each environment the
        // review made for a step did, but for a stop, or when the review keeps it for its
        // follow-ups, whose keeper runs it before the delete (src/kept.rs).
        // The sandbox's teardown goes without the agent's login, as the steps' commands there do.
        let mut peak = None;
        let mut kept = None;
        if let Some(id) = self.sandbox()
            && !proc::stopping()
        {
            peak = self.note_peak(&id);
            match self.keep.is_some() {
                true => kept = Some(id),
                false => {
                    let unset: Vec<String> = self.secret.iter().cloned().collect();
                    self.runner
                        .teardown(&EnvironmentId(id.clone()), &unset, TEARDOWN_LIMIT);
                }
            }
        }
        if let Some(mut sandbox) = self.held.lock().unwrap_or_else(|e| e.into_inner()).take() {
            sandbox.release();
        }
        self.ended.store(true, Ordering::SeqCst);
        let swept = self
            .provider
            .list(&run_labels(&self.owner, &self.run_id))
            .map(|listed| {
                for env in listed
                    .into_iter()
                    .filter(|e| Some(&e.id.0) != kept.as_ref())
                {
                    self.runner.delete(&env.id);
                }
            });
        if let Err(e) = swept {
            eprintln!(
                "whooper-review: provider {} couldn't list the review's environments: {e}",
                self.name
            );
        }
        if let Some(id) = kept {
            self.keep_sandbox(&id);
        }
        if let Some(keep) = &self.keep
            && let Some(pr) = keep.pr
        {
            crate::kept::clear_pending(&self.state, &keep.repo, pr);
        }
        // The review's own snapshot, a near miss's or a miss's, goes with it, or once the asks and
        // swarm agents that use it now end; a later ask sets up again (src/swarm_place.rs). A
        // stop's clean deletes it instead.
        if matches!(self.job, Job::Review)
            && !proc::stopping()
            && let Some(line) = crate::swarm_place::end_review(&self.run, &self.provider)
        {
            eprintln!("whooper-review: {line}");
        }
        let _ = fs::remove_dir_all(&self.staging);
        peak
    }

    /// Hands the review's sandbox id to its follow-ups (src/kept.rs): records it as kept, with what
    /// a follow-up needs of it, takes it out of run.json's environments, whose cleanup would
    /// otherwise delete it, and starts its keeper. Says so in the review's log.
    fn keep_sandbox(&self, id: &str) {
        let Some(keep) = &self.keep else {
            return;
        };
        // The commits whose objects the sandbox's head checkout holds, which a check's pack
        // leaves out (src/sandbox_check.rs): the store's, the head, and the merge base.
        let ran = fsx::read_json(&self.run.join("run.json")).unwrap_or_default();
        let store = ran["place"]["store"]["commit"]
            .as_str()
            .filter(|_| matches!(self.checkout, Some(StoreCheckout::Checkout { .. })));
        let have: Vec<String> = store
            .into_iter()
            .chain([keep.head.as_str()])
            .chain(ran["merge_base"].as_str())
            .map(str::to_string)
            .collect();
        let expires_at = self
            .sandbox_until
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unwrap_or_else(crate::kept::now_ms);
        let mut record = Object::new();
        for (key, value) in [
            ("id", json!(id)),
            ("kind", json!(crate::kept::REVIEW)),
            ("provider", json!(self.name)),
            ("repo", json!(keep.repo)),
            ("pr", json!(keep.pr)),
            ("run_id", json!(self.run_id)),
            ("agent", json!(self.agent)),
            ("secret", json!(self.secret)),
            (
                "snapshot",
                json!(self.snapshot.as_ref().map(|s| s.0.clone())),
            ),
            ("path", json!(self.path)),
            ("have", json!(have)),
            ("head", json!(keep.head)),
            ("expires_at", json!(expires_at)),
            ("keep_ms", json!((keep.minutes * 60_000.0) as i64)),
            ("follow_up", json!("")),
        ] {
            record.insert(key.into(), value);
        }
        if let Err(e) = crate::kept::keep(&self.state, record) {
            eprintln!(
                "whooper-review: couldn't keep the review's sandbox for its follow-ups, so it goes: {}",
                e.message
            );
            self.runner.delete(&EnvironmentId(id.to_string()));
            return;
        }
        let _ = remove_environment(&self.run, &self.name, id);
        eprintln!(
            "whooper-review: the review's sandbox stays for its follow-ups until {} pass without one",
            crate::kept::span(keep.minutes * 60.0)
        );
    }

    /// Has an ask's agent run in the kept sandbox id of its review (src/kept.rs), from snapshot,
    /// as eevee records it, with the image's PATH path: no environment of its own, no session
    /// carried, since a session there never pauses.
    pub fn use_kept(&mut self, id: &str, snapshot: &str, path: &str) {
        self.snapshot = Some(SnapshotId(snapshot.to_string()));
        self.path = path.to_string();
        self.checkout = None;
        self.kept = Some(id.to_string());
    }

    /// Notes in run.json's place the peak memory of the review's sandbox id and its out-of-memory
    /// kills, as its cgroup counts them (PEAK_MEMORY), which say what work_resources' memory the
    /// repo's reviews need: the teardown's summary, or None when the provider couldn't say.
    fn note_peak(&self, id: &str) -> Option<String> {
        let mut printed = Vec::new();
        crate::review::env_step::exec_at(
            &self.provider,
            &EnvironmentId(id.to_string()),
            vec![
                "sh".into(),
                "-c".into(),
                PEAK_MEMORY.into(),
                "sh".into(),
                cgroup(),
            ],
            "/",
            Instant::now() + crate::review::env_step::ASK_LIMIT,
            &mut |_, data| printed.extend_from_slice(data),
        )
        .ok()?;
        let (peak, kills) = read_peak(&String::from_utf8_lossy(&printed));
        let peak = peak?;
        let _ = update_place(&self.run, &self.name, |place| {
            place.insert("peak_memory_bytes".into(), json!(peak));
            if let Some(kills) = kills {
                place.insert("oom_kills".into(), json!(kills));
            }
        });
        Some(peak_summary(
            peak,
            kills,
            &self.environment.file.work_resources.memory,
        ))
    }

    /// Starts whooper clean --run for the review, once, when a stop came: for a stop the thread that
    /// watches for one may not have seen before the review's cleanup cleared it.
    pub fn reap_if_stopping(&self) {
        if proc::stopping() && !self.reaped.swap(true, Ordering::SeqCst) {
            spawn_reaper(&self.run_id, &self.run, self.ask());
        }
    }

    /// Leaves whooper clean --run, which a stop starts, to the end of the place's use
    /// (reap_if_stopping) rather than the stop itself: for a conversation's host, whose session saves
    /// in its environment before it deletes it (src/ask_host.rs), which the clean would cut short.
    pub fn reap_at_end(&self) {
        self.ended.store(true, Ordering::SeqCst);
    }

    /// The provider, for a swarm agent's lease on the swarm's snapshot (src/swarm_place.rs).
    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    /// The provider, shared, for a runner of a kept sandbox (src/kept.rs).
    pub fn provider_arc(&self) -> Arc<Provider> {
        Arc::clone(&self.provider)
    }

    /// Starts the swarm agent's steps from snapshot, which another agent or the review made.
    pub fn use_snapshot(&mut self, snapshot: SnapshotId, path: String, archived: bool) {
        self.snapshot = Some(snapshot);
        self.path = path;
        if archived {
            self.checkout = Some(StoreCheckout::Unpack);
        }
    }

    /// Ends a swarm agent's or an ask's use of the provider: deletes what of its own the provider
    /// still lists, as an environment eevee's delete left going when a stop ended it. The snapshot
    /// stays (swarm_place::release).
    pub fn end_agent(&self) {
        self.ended.store(true, Ordering::SeqCst);
        let mut labels = run_labels(&self.owner, &self.run_id);
        if let Some(ask) = self.ask() {
            labels.insert("ask".into(), ask.to_string());
        }
        if let Err(e) = self.runner.sweep(&labels) {
            eprintln!(
                "whooper-ask: provider {} couldn't list the ask's environments: {e}",
                self.name
            );
        }
        let _ = fs::remove_dir_all(&self.staging);
    }
}

/// Changes run's run.json place, for provider name, with change, holding a lock on run's folder so
/// the review, its steps, and whooper clean --run never write it at once.
pub fn update_place(run: &Path, name: &str, change: impl FnOnce(&mut Object)) -> Result<()> {
    use std::os::fd::AsRawFd;
    let folder = fs::File::open(run)?;
    // SAFETY: flock takes the folder's open descriptor, which lives until the end of this call.
    unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX) };
    let file = run.join("run.json");
    let mut ran = fsx::read_object(&file).unwrap_or_default();
    let mut place = ran
        .get("place")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    place.insert("provider".into(), json!(name));
    place.entry("environments").or_insert_with(|| json!([]));
    change(&mut place);
    ran.insert("place".into(), Value::Object(place));
    fsx::write_file(&file, &(fsx::pretty(&Value::Object(ran)) + "\n"), false)?;
    Ok(())
}

/// Records environment id in run's place.
pub fn add_environment(run: &Path, name: &str, id: &str) -> Result<()> {
    update_place(run, name, |place| {
        if let Some(list) = place["environments"].as_array_mut()
            && !list.iter().any(|e| e == id)
        {
            list.push(json!(id));
        }
    })
}

/// Notes in run's place, of provider name, under `seconds`, how long key took, since since: the
/// setup's parts and the sandbox's opening, which say where a review's start went.
pub fn note_seconds(run: &Path, name: &str, key: &str, since: Instant) {
    let seconds = (since.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let _ = update_place(run, name, |place| {
        let all = place.entry("seconds").or_insert_with(|| json!({}));
        all[key] = json!(seconds);
    });
}

/// Notes in run's place, of provider name, where step ran: `at`, "provider" or "this Mac".
pub fn note_ran(run: &Path, name: &str, step: &str, at: &str) {
    let _ = update_place(run, name, |place| {
        let ran = place
            .entry("ran")
            .or_insert_with(|| json!({}))
            .as_object_mut();
        if let Some(ran) = ran {
            ran.insert(step.into(), json!(at));
        }
    });
}

/// Drops environment id from run's place.
pub fn remove_environment(run: &Path, name: &str, id: &str) -> Result<()> {
    update_place(run, name, |place| {
        if let Some(list) = place["environments"].as_array_mut() {
            list.retain(|e| e != id);
        }
    })
}

/// The keys of run.json's place that say which snapshot the run keeps, the image's PATH its setup
/// saw, which the environments made from it get, and when it was made, in Unix seconds, from which
/// whooper clean tells an old one ([ask] provider_snapshot_days).
pub const SNAPSHOT: &str = "snapshot";
pub const SNAPSHOT_PATH: &str = "snapshot_path";
pub const SNAPSHOT_AT: &str = "snapshot_at";
/// The key of run.json's place that says the run's snapshot keeps folders as archives, which each
/// environment from it unpacks first (a near miss's, prepare_near).
pub const SNAPSHOT_ARCHIVES: &str = "snapshot_archives";

/// The keys of run.json's place that say how many bytes /workspace took when the snapshot was
/// made, when measured (an ask's or a swarm agent's), and when an ask or a swarm agent last started
/// from it, in Unix seconds, which eevee's [stores] budget_gb's eviction reads (eevee's eviction, src/stores.rs).
pub const SNAPSHOT_BYTES: &str = "snapshot_bytes";
pub const SNAPSHOT_USED_AT: &str = "snapshot_used_at";

/// Records snapshot, made now by a setup that saw path as the image's PATH, with /workspace's size
/// when measured, in run's place.
pub fn keep_snapshot(
    run: &Path,
    name: &str,
    snapshot: &SnapshotId,
    path: &str,
    bytes: Option<u64>,
) -> Result<()> {
    update_place(run, name, |place| {
        place.insert(SNAPSHOT.into(), json!(snapshot.0));
        place.insert(SNAPSHOT_PATH.into(), json!(path));
        place.insert(
            SNAPSHOT_AT.into(),
            json!(jiff::Timestamp::now().as_second()),
        );
        match bytes {
            Some(bytes) => place.insert(SNAPSHOT_BYTES.into(), json!(bytes)),
            None => place.remove(SNAPSHOT_BYTES),
        };
    })
}

/// Drops the snapshot from run's place, once it is deleted.
pub fn drop_snapshot(run: &Path, name: &str) -> Result<()> {
    update_place(run, name, |place| {
        for key in [
            SNAPSHOT,
            SNAPSHOT_PATH,
            SNAPSHOT_AT,
            SNAPSHOT_ARCHIVES,
            SNAPSHOT_BYTES,
            SNAPSHOT_USED_AT,
            crate::swarm_place::ENDED_REVIEWS,
        ] {
            place.remove(key);
        }
    })
}

/// What an agent step runs: a review's agent, which writes its findings in the run directory, a
/// swarm agent, which answers with its last message (src/swarm_place.rs), or any other ask, which
/// does too (src/ask_place.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Review,
    Swarm,
    Ask,
}

/// What a conversation's session on a provider carries across a pause, when eevee deletes its
/// environment (src/ask_host.rs): the CLI's session, as an archive eevee saves at each checkpoint,
/// pause, and stop and restores when the session resumes (eevee's SessionCarry), and what the agent
/// changed in the checkouts, as head.patch and base.patch, which AFTER_ASK writes before each save,
/// eevee brings back into `saved`, and BEFORE_ASK applies when the next environment starts.
#[derive(Clone, Debug)]
pub struct Carry {
    /// The session archive.
    pub state: PathBuf,
    /// Whether the session resumes from the archive, which then goes in.
    pub restore: bool,
    /// The folder each save writes ASK_OUTPUTS into, which goes in at ASK_IN.
    pub saved: PathBuf,
}

/// Where the last save's patches go in.
const ASK_IN: &str = "/whooper-ask";
/// Where AFTER_ASK leaves the patches, beside the trees BEFORE_ASK records: in the snapshot's folder,
/// which eevee gives the agent's user, as whom AFTER_ASK runs.
const ASK_OUT: &str = "/workspace/.whooper-ask/out";
/// The files a save brings back from ASK_OUT: the checkouts' patches, the note that the last
/// save's patches no longer applied when the environment started, and why the edits can't carry.
pub const ASK_OUTPUTS: [&str; 4] = ["head.patch", "base.patch", "stale", "lost"];

/// A conversation's before command, in the head's checkout, as each of its environments starts:
/// records the tree of each checkout as the snapshot left it, untracked files included and ignored
/// files left out, through an index of its own, then applies the patches the last save brought back,
/// both or, when either no longer applies, neither, leaving `stale`, a mark of this environment's own,
/// for AFTER_ASK to bring back.
/// Paths go through `../..`, the environment's /, since the test provider's / is a folder on this
/// Mac.
const BEFORE_ASK: &str = r#"set -e
top=$(cd ../.. && pwd); top=${top%/}
work="$top/workspace/.whooper-ask"; rm -rf "$work"; mkdir -p "$work/out"
for c in head base; do
  [ -d "../$c" ] || continue
  idx="$work/$c.index"; rm -f "$idx"
  (cd "../$c" && GIT_INDEX_FILE="$idx" git add -A && GIT_INDEX_FILE="$idx" git write-tree) > "$work/$c.tree"
done
patches="$top/whooper-ask"
ok=1
for c in head base; do
  if [ -s "$patches/$c.patch" ]; then (cd "../$c" && git apply --check --binary "$patches/$c.patch") >/dev/null 2>&1 || ok=0; fi
done
if [ "$ok" = 1 ]; then
  for c in head base; do
    if [ -s "$patches/$c.patch" ]; then (cd "../$c" && git apply --binary "$patches/$c.patch"); fi
  done
else
  echo "$$-$(date +%s)" > "$work/stale"
fi"#;

/// A conversation's after command, which eevee runs as the agent's user before each save, in the
/// head's checkout: writes each checkout's changes since BEFORE_ASK recorded its tree as a binary
/// patch, so the patches hold every change of the conversation so far, new files included, against
/// the snapshot's checkouts, and brings back BEFORE_ASK's `stale`. It never fails, which would
/// fail the save: when git can't diff a checkout, as when the agent left a git repository with no
/// commit in it, or the patches pass 32 MiB, which leaves the rest of eevee's 64 MiB put for the next
/// environment's other files, it empties them and says why in `lost`.
const AFTER_ASK: &str = r#"top=$(cd ../.. && pwd); top=${top%/}
work="$top/workspace/.whooper-ask"; out="$work/out"; mkdir -p "$out" || exit 0
rm -f "$out/stale" "$out/lost"
if [ -f "$work/stale" ]; then cp "$work/stale" "$out/stale"; fi
lost=""
for c in head base; do
  : > "$out/$c.patch"
  [ -s "$work/$c.tree" ] || continue
  idx="$work/$c.after-index"; rm -f "$idx"
  if ! (cd "../$c" && GIT_INDEX_FILE="$idx" git add -A && after=$(GIT_INDEX_FILE="$idx" git write-tree) && git diff --binary --no-color --no-ext-diff --no-renames --src-prefix=a/ --dst-prefix=b/ "$(cat "$work/$c.tree")" "$after") > "$out/$c.patch" 2> "$work/$c.err"; then
    lost="git couldn't record the edits in the $c checkout: $(tail -c 300 "$work/$c.err" | tr '\n' ' ')"
  fi
done
size=$(cat "$out/head.patch" "$out/base.patch" | wc -c | tr -d ' ')
if [ -z "$lost" ] && [ "$size" -gt 33554432 ]; then
  lost="they came to $size bytes of patches, over the 32 MiB Whooper carries"
fi
if [ -n "$lost" ]; then
  : > "$out/head.patch"; : > "$out/base.patch"
  printf '%s\n' "$lost" > "$out/lost"
fi
exit 0"#;

/// Gives the review's sandbox's /workspace, where it runs as root, back to the users it was made
/// for, after eevee gave it all to its agent's user (uid 10001) for the agent's session
/// (src/agent/session.rs): with `$1` = all, once the session ended, which stopped every process of
/// that user, root takes /workspace (Linux clears a setuid or setgid bit as the owner changes, so
/// none becomes root's), so root's commands there, such as git in STEP_COPY, which refuses a
/// repository another user owns, run as when the agent ran as root; with any other `$1`, as the
/// session starts, before its prompt, root takes only the steps' folder, and the agent's user `$3`
/// (`uid:gid`) gets the run directory `$2`, if any (a review's, RUN_AT, relative to /workspace): it
/// is in Whooper's mount, which eevee leaves root's, as a mount at a folder root's steps run
/// programs from would otherwise become the agent's, so the agent could write none of its files
/// there (Whooper's own bin and schemas, beside it, stay root's); root notes the time in
/// `.put/agent-started` beside it, a folder of root's, for GATHER_FINDINGS. Then, for each pair of a step's
/// name and its user (`uid:gid`) after `$3` (env_step::step_owners), that step's user gets back its
/// copies of the checkouts, git's folders of them that STEP_COPY noted in `.admin`, and its scratch
/// folder, each folder after what is in it, as STEP_COPY gave them, for a step that runs beside the
/// agent, as the connections and test-gaps steps do. The owners come from Whooper, never from a
/// file the agent's user could have written. Never follows a link.
const GIVE_BACK: &str = r#"if [ "$1" = all ]; then chown -R -h 0:0 . || exit 1; fi
if [ "$1" != all ] && [ -n "$2" ] && [ -d "$2" ] && [ ! -L "$2" ]; then
  chown -R -h "$3" "$2" || exit 1
  m=${2%/*}/.put
  mkdir -p "$m" && chmod 700 "$m" && : > "$m/agent-started" || exit 1
fi
shift 3
s=.whooper-steps
[ -d "$s" ] || exit 0
chown -R -h 0:0 "$s" || exit 1
while [ $# -ge 2 ]; do
  p=$s/$1 owner=$2
  shift 2
  [ -f "$p/.admin" ] || continue
  for c in "$p/head" "$p/base" "$p.scratch"; do
    if [ -d "$c" ] && [ ! -L "$c" ]; then find "$c" -depth -exec chown -h "$owner" {} + || exit 1; fi
  done
  while IFS= read -r a; do
    if [ -d "$a" ] && [ ! -L "$a" ]; then find "$a" -depth -exec chown -h "$owner" {} + || exit 1; fi
  done < "$p/.admin"
done
exit 0"#;
/// How long GIVE_BACK may take, whose walk of /workspace takes about 5 s per 100,000 files.
const GIVE_BACK_LIMIT: Duration = Duration::from_secs(5 * 60);

/// One agent step's environment, as eevee's provider run takes it (src/agent/once.rs).
pub struct Step {
    pub kind: StepKind,
    pub provider: Arc<Provider>,
    /// The provider's name in eevee's config.
    pub name: String,
    pub image: String,
    /// The environment's CPUs and memory, the environment file's.
    pub resources: Resources,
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
    /// The review's run directory, whose run.json records the environments.
    record: PathBuf,
    /// The skills of the run directory's the review loads.
    skills: Vec<String>,
    /// The environments of the step's that run.json records, as listed.
    seen: Mutex<Vec<String>>,
    /// What a conversation's session carries across a pause.
    pub carry: Option<Carry>,
    /// What the environment checks out first when it starts from a dependency store.
    checkout: Option<StoreCheckout>,
    /// The review's sandbox (Place::open_sandbox), ready with the checkouts and the start command
    /// run, which the agent uses instead of an environment of its own.
    pub sandbox: Option<String>,
    /// The check that the environment holds the agent's CLI (cli_check), the first before command,
    /// and the words for when it doesn't (cli_missing).
    cli_check: Option<(String, String)>,
}

impl Step {
    /// The command whose messages say what went wrong with the step: whooper-review, or
    /// whooper-ask for a swarm agent's, which an ask runs.
    pub fn command(&self) -> &'static str {
        match self.kind {
            StepKind::Review => "whooper-review",
            StepKind::Swarm | StepKind::Ask => "whooper-ask",
        }
    }

    /// What runs the step, for messages: "review", or "swarm".
    pub fn what(&self) -> &'static str {
        match self.kind {
            StepKind::Review => "review",
            StepKind::Swarm => "swarm",
            StepKind::Ask => "ask",
        }
    }

    /// Fills the folder that goes in at /whooper: a copy of the run directory, links followed, but
    /// for what the agent writes and the run's own records, with only the skills the review loads;
    /// Whooper's schemas; and the agent's gh, ask-read, and check-overview. A reply check's overview
    /// start goes in beside the copy, which a before command makes the agent's overview.json. A swarm
    /// agent's copy holds only the record's files an ask's prompt names (prompt::ask_record_files)
    /// and the answered asks' records.
    pub fn stage(&self) -> Result<()> {
        let _ = fs::remove_dir_all(&self.staging);
        let run = self.staging.join("run");
        fs::create_dir_all(&run)?;
        match self.kind {
            StepKind::Review => {
                for entry in fsx::entries(&self.run) {
                    let name = fsx::name_of(&entry);
                    if LEFT_OUT.contains(&name.as_str()) || OUTPUTS.contains(&name.as_str()) {
                        continue;
                    }
                    copy_followed(&entry, &run.join(&name))?;
                }
            }
            StepKind::Swarm | StepKind::Ask => {
                for name in crate::prompt::ask_record_files().chain([SWARM_SETUP_LOG]) {
                    copy_followed(&self.run.join(name), &run.join(name))?;
                }
                for asked in crate::ask::ask_files(&self.run) {
                    if crate::ask::read_ask(&asked).is_some_and(|a| a["status"] == "answered") {
                        copy_followed(&asked, &run.join("asks").join(fsx::name_of(&asked)))?;
                    }
                }
            }
        }
        let skills = self.run.join(crate::skill_source::FOLDER);
        for skill in &self.skills {
            let from = skills.join(skill);
            if fs::symlink_metadata(&from).is_ok() {
                copy_followed(&from, &run.join(crate::skill_source::FOLDER).join(skill))?;
            }
        }
        if self.kind == StepKind::Review && self.run.join("overview.json").is_file() {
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

    /// Where the agent starts, and the before commands run: the head's checkout.
    pub fn start_in(&self) -> PathBuf {
        PathBuf::from(HEAD_AT)
    }

    /// The folders besides the one it starts in the agent may write: a review's run directory, where
    /// it writes its findings; none for a swarm agent, which answers with its last message.
    pub fn folders(&self) -> Vec<PathBuf> {
        match self.kind {
            StepKind::Review => vec![PathBuf::from(RUN_AT)],
            StepKind::Swarm | StepKind::Ask => Vec::new(),
        }
    }

    /// Where /whooper's folder is on this Mac and in the environment, and a conversation's folder
    /// of the last save's patches, at ASK_IN.
    pub fn mounts(&self) -> Vec<eevee::spec::Mount> {
        let mut mounts = vec![eevee::spec::Mount {
            local: self.staging.clone(),
            at: MOUNT_AT.into(),
            read_only: false,
        }];
        mounts.extend(self.carry.iter().map(|carry| eevee::spec::Mount {
            local: carry.saved.clone(),
            at: ASK_IN.into(),
            read_only: true,
        }));
        // In the review's sandbox the checkout from the store is done.
        let checkout = self.checkout.as_ref().filter(|_| self.sandbox.is_none());
        mounts.extend(checkout.into_iter().filter_map(|c| c.pack()).map(|pack| {
            eevee::spec::Mount {
                local: pack.to_path_buf(),
                at: STORE_PACK_AT.into(),
                read_only: true,
            }
        }));
        mounts
    }

    /// The paths of OUTPUTS in the environment, a review's; a conversation's patches (ASK_OUTPUTS),
    /// which come back at each save of its session.
    pub fn outputs(&self) -> Vec<PathBuf> {
        if self.carry.is_some() {
            return ASK_OUTPUTS
                .iter()
                .map(|name| Path::new(ASK_OUT).join(name))
                .collect();
        }
        if self.kind != StepKind::Review {
            return Vec::new();
        }
        OUTPUTS
            .iter()
            .map(|name| Path::new(RUN_AT).join(name))
            .collect()
    }

    /// Writes what came back of OUTPUTS into the run directory.
    pub fn take_outputs(&self, outputs: &BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
        if self.kind != StepKind::Review {
            return Ok(());
        }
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

    /// The commands run before the agent, in the head's checkout, where it starts: the check that
    /// the environment holds the agent's CLI (cli_check), first, and the reply check's overview
    /// start. eevee stops what a before command leaves running, so the repo's start command
    /// is a service (services). The test provider's / is a folder on the machine that runs the tests,
    /// so paths go relative to the head's checkout: an absolute one could name that machine's own
    /// folder, as /workspace does where the tests run in a review's environment.
    pub fn before(&self) -> Vec<String> {
        let mut before: Vec<String> = self.cli_check.iter().map(|(c, _)| c.clone()).collect();
        if let Some(c) = self.checkout.as_ref().filter(|_| self.sandbox.is_none()) {
            before.push(store_checkout(&format!("..{STORE_PACK_AT}"), c, None));
        }
        if self.carry.is_some() {
            before.push(BEFORE_ASK.to_string());
        }
        if self.staging.join("run").join(OVERVIEW_START).is_file() {
            before.push(format!(
                "cp ../..{RUN_AT}/{OVERVIEW_START} ../..{RUN_AT}/overview.json"
            ));
        }
        before
    }

    /// Why the step's agent didn't start, when e, eevee's error, is its first before command's
    /// failure for the environment's lack of the agent's CLI (cli_check), in the step's command's
    /// words: the CLI would otherwise have failed with no more than `exec: claude: not found`.
    pub fn missing_cli(&self, e: &eevee::error::Error) -> Option<String> {
        let (_, why) = self.cli_check.as_ref()?;
        let failed = format!(
            "before command 1 of {} exited {CLI_MISSING}",
            self.before().len()
        );
        e.message
            .contains(&failed)
            .then(|| format!("{}: {why}", self.command()))
    }

    /// The commands eevee runs before each save of a conversation's session, in the head's checkout:
    /// AFTER_ASK, which writes its patches.
    pub fn after(&self) -> Vec<String> {
        self.carry.iter().map(|_| AFTER_ASK.to_string()).collect()
    }

    /// Runs GIVE_BACK in the review's sandbox, if the step runs there, of all /workspace with all,
    /// saying on the error output when it fails, which leaves later steps there to fail.
    pub fn give_back(&self, all: bool) {
        let Some(id) = &self.sandbox else {
            return;
        };
        let mut argv: Vec<String> = vec![
            "sh".into(),
            "-c".into(),
            GIVE_BACK.into(),
            "sh".into(),
            if all { "all" } else { "steps" }.into(),
            match self.kind {
                StepKind::Review => format!("..{RUN_AT}"),
                StepKind::Swarm | StepKind::Ask => String::new(),
            },
            format!("{0}:{0}", eevee::user::AGENT_ID),
        ];
        argv.extend(crate::review::env_step::step_owners());
        let request = eevee_sandbox::types::ExecRequest {
            argv,
            cwd: Some(eevee::spec::SNAPSHOT_FOLDER.into()),
            env: BTreeMap::new(),
            timeout_seconds: GIVE_BACK_LIMIT.as_secs(),
            stdin: false,
        };
        let mut printed = Vec::new();
        let given = self.provider.exec(
            &EnvironmentId(id.clone()),
            &request,
            &mut |_, data| printed.extend_from_slice(data),
            &|| false,
        );
        match given {
            Ok(0) => {}
            Ok(code) => eprintln!(
                "{}: giving the review's sandbox back from the agent's user exited {code}, so later steps there may fail: {}",
                self.command(),
                String::from_utf8_lossy(&printed).trim()
            ),
            Err(e) => eprintln!(
                "{}: couldn't give the review's sandbox back from the agent's user, so later steps there may fail: {e}",
                self.command()
            ),
        }
    }

    /// Runs sh with script and args as root from `/` in the review's sandbox, if the step runs there,
    /// within a minute: its exit code and what it printed, or why the provider failed.
    fn in_sandbox(
        &self,
        script: &str,
        args: &[String],
    ) -> Option<std::result::Result<(i32, String), String>> {
        let id = self.sandbox.as_ref()?;
        let mut argv: Vec<String> = ["sh", "-c", script, "sh"].map(String::from).to_vec();
        argv.extend(args.iter().cloned());
        let request = eevee_sandbox::types::ExecRequest {
            argv,
            cwd: Some("/".into()),
            env: BTreeMap::new(),
            timeout_seconds: 60,
            stdin: false,
        };
        let mut printed = Vec::new();
        let ran = self.provider.exec(
            &EnvironmentId(id.clone()),
            &request,
            &mut |_, data| printed.extend_from_slice(data),
            &|| false,
        );
        Some(
            ran.map(|code| (code, String::from_utf8_lossy(&printed).trim().to_string()))
                .map_err(|e| e.to_string()),
        )
    }

    /// Whether the agent's run directory in the review's sandbox holds findings.json: None when the
    /// step doesn't run there or the provider couldn't say.
    pub fn findings_there(&self) -> Option<bool> {
        match self.in_sandbox(HAS_FINDINGS, &[])? {
            Ok((0, _)) => Some(true),
            Ok((1, _)) => Some(false),
            _ => None,
        }
    }

    /// The findings.json in the agent's run directory in the review's sandbox, as the agent wrote it,
    /// to check against the schema before the session ends: None when the step doesn't run there,
    /// the file isn't there or is a link, or the provider couldn't say.
    pub fn read_findings(&self) -> Option<String> {
        match self.in_sandbox(READ_FINDINGS, &[])? {
            Ok((0, text)) => Some(text),
            _ => None,
        }
    }

    /// Moves a findings.json the agent wrote somewhere else of the review's sandbox, in a folder of
    /// its run directory or in `.whooper-run` of the head's checkout, into its run directory, where
    /// it comes back from as the session finishes: where it was, if it found one.
    pub fn gather_findings(&self) -> Option<String> {
        let head = HEAD_AT.trim_start_matches('/');
        let run = RUN_AT.trim_start_matches('/');
        let places = [
            format!("{run}/*/findings.json"),
            format!("{head}/.whooper-run/findings.json"),
            format!("{head}/.whooper-run/*/findings.json"),
            format!("{head}/findings.json"),
        ];
        match self.in_sandbox(GATHER_FINDINGS, &places)? {
            Ok((0, at)) => Some(at),
            _ => None,
        }
    }

    /// The session eevee carries for a conversation's step.
    pub fn session(&self) -> Option<eevee::spec::SessionCarry> {
        self.carry.as_ref().map(|c| eevee::spec::SessionCarry {
            restore: c.restore.then(|| c.state.clone()),
            save: c.state.clone(),
            outputs: Some(c.saved.clone()),
        })
    }

    /// The services eevee starts after the before commands and keeps running while the agent runs:
    /// the repo's start command, in /workspace, the parent of the head's checkout where it starts
    /// (relative, as before says why), which returns once what it starts, such as a database its
    /// tests need, is up in the background.
    pub fn services(&self) -> Vec<String> {
        // In the review's sandbox the start command ran once, when it opened.
        if self.sandbox.is_some() {
            return Vec::new();
        }
        self.start
            .iter()
            .map(|start| format!("cd .. || exit 1\n{start}"))
            .collect()
    }

    /// Records in run.json each environment of the step's that the provider lists now, and drops
    /// those it recorded that the provider no longer lists.
    pub fn record_listed(&self) {
        let Ok(listed) = self.provider.list(&self.labels) else {
            return;
        };
        let now: Vec<String> = listed.into_iter().map(|l| l.id.0).collect();
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        for id in now.iter().filter(|id| !seen.contains(id)) {
            let _ = add_environment(&self.record, &self.name, id);
        }
        for id in seen.iter().filter(|id| !now.contains(id)) {
            let _ = remove_environment(&self.record, &self.name, id);
        }
        *seen = now;
    }
}

/// The command RunPut runs in the review's sandbox as root from `/`, with the file's name as $1 and
/// its bytes on its stdin: it exits 3 while the agent's run directory isn't there, and otherwise
/// writes the file beside the agent's own, readable by the agent, as one rename, so the agent
/// never reads half of it. The agent's user owns the run directory during its session
/// (GIVE_BACK), so the file is written first in a folder of root's beside it, in Whooper's mount,
/// where the agent can't put a link for root to write through. Paths go relative to `/`, as the
/// test provider's `/` is a folder of its own.
const RUN_PUT: &str = "cd whooper 2>/dev/null && [ -d run ] && [ ! -L run ] || exit 3\numask 022\nmkdir -p .put && chmod 700 .put || exit 1\nt=\".put/$1.$$\"\ncat > \"$t\" && mv -f \"$t\" \"run/$1\"";

/// The command Step::findings_there runs in the review's sandbox as root from `/`: exits 0 when the
/// agent's run directory holds a findings.json that isn't empty, 1 when it doesn't, and 3 when the
/// run directory isn't there. Paths go relative to `/`, as RUN_PUT's do.
const HAS_FINDINGS: &str = "[ -d whooper/run ] || exit 3\n[ -s whooper/run/findings.json ]";

/// The command Step::read_findings runs in the review's sandbox as root from `/`: prints the agent's
/// findings.json in its run directory, at most 4 MB of it, when it is a file and not a link, and
/// exits 1 when it isn't, and 3 when the run directory isn't there.
const READ_FINDINGS: &str = "[ -d whooper/run ] && [ ! -L whooper/run ] || exit 3\nf=whooper/run/findings.json\n[ -f \"$f\" ] && [ ! -L \"$f\" ] || exit 1\nhead -c 4000000 \"$f\"";

/// The command Step::gather_findings runs in the review's sandbox as root from `/`, with patterns
/// of the places an agent wrote its findings in instead of its run directory as its arguments,
/// relative to `/`, which the shell expands:
/// moves the first findings.json found there that is a file, not empty, and no older than the
/// agent's start (GIVE_BACK's `.put/agent-started`; a shell's test may compare whole seconds), so
/// never one the PR committed, which was checked out before, into the run directory,
/// through a folder of root's, as RUN_PUT does, and prints where it was; exits 4 when none is
/// there, and 3 when the run directory isn't.
const GATHER_FINDINGS: &str = r#"cd whooper 2>/dev/null && [ -d run ] && [ ! -L run ] || exit 3
[ -f .put/agent-started ] || exit 4
cd ..
umask 022
for p; do for f in $p; do
  if [ -f "$f" ] && [ ! -L "$f" ] && [ -s "$f" ] && [ ! "$f" -ot whooper/.put/agent-started ]; then
    mkdir -p whooper/.put && chmod 700 whooper/.put && cp "$f" whooper/.put/findings.json && mv -f whooper/.put/findings.json whooper/run/findings.json || exit 1
    echo "/$f"
    exit 0
  fi
done; done
exit 4"#;

/// Puts a file the review made after its agent started, such as test_gaps.json from the test-gaps
/// step that runs beside the agent, in the agent's copy of the run directory, RUN_AT, in the review's
/// sandbox (Place::run_put). eevee puts that copy in as the agent's step starts and removes it as the
/// step ends, so a put before the one or after the other finds no folder and puts nothing.
pub struct RunPut {
    provider: Arc<Provider>,
    sandbox: EnvironmentId,
    /// The provider's name in eevee's config, for messages.
    name: String,
}

impl RunPut {
    /// Puts bytes as name in the agent's run directory, within a minute: true once it is there,
    /// false while the run directory isn't, or why the provider failed.
    pub fn put(&self, name: &str, bytes: &[u8]) -> std::result::Result<bool, String> {
        let limit = crate::review::env_step::ASK_LIMIT;
        let deadline = Instant::now() + limit;
        let request = eevee_sandbox::types::ExecRequest {
            argv: ["sh", "-c", RUN_PUT, "sh", name].map(String::from).to_vec(),
            cwd: Some("/".into()),
            env: BTreeMap::new(),
            timeout_seconds: limit.as_secs(),
            stdin: true,
        };
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        let failed = |e: SandboxError| {
            format!(
                "provider {} couldn't put {name} in the agent's run directory: {e}",
                self.name
            )
        };
        let running = self
            .provider
            .start_within(&self.sandbox, &request, limit, &stopped)
            .map_err(failed)?;
        let written = running.write_stdin(bytes, true, &stopped);
        if written.is_err() {
            let _ = running.cancel();
        }
        let mut said = Vec::new();
        while let Some((_, data)) = running.next() {
            said.extend_from_slice(&data);
        }
        let code = running.ended().map_err(failed)?;
        written.map_err(failed)?;
        match code {
            0 => Ok(true),
            3 => Ok(false),
            code => Err(format!(
                "putting {name} in the agent's run directory exited {code}: {}",
                String::from_utf8_lossy(&said).trim()
            )),
        }
    }
}

/// The command that runs the store checkout (store_layout) for checkout in /workspace, from the head's checkout, where
/// before commands start, with the pack, if any, at pack_at, relative to /workspace. An environment
/// that lives minutes, a step's own or an ask's, puts the store's archives and the merge base in
/// memory, as no snapshot is taken of it, which is quicker. The review's sandbox, with sandbox, the
/// memory its environment file gives it, lives the whole review, and its memory goes to the agent's
/// and the steps' builds, one heavy Go build at a time (src/review/go_lock.rs), whose GOMEMLIMIT is
/// a quarter of it. It puts them in memory too when the archives, unpacked (ARCHIVES_KIB), take at most a quarter of it:
/// opening the sandbox waits for the unpack, and the test-gaps step and the agent wait for the
/// sandbox, and on CoreWeave a work repo's 4.7 GB of archives took 88 to 237 seconds on its disk.
/// Larger archives unpack in a folder of their own in SANDBOX_DISK, on the sandbox's disk, linked
/// from where they were (eevee-env's checkout reads EEVEE_SHM), or in place when it isn't there,
/// and the merge base stays in /workspace. Then it runs NOTE_UNTRACKED, in the same command, which
/// saves a command's round trip.
pub fn store_checkout(pack_at: &str, checkout: &StoreCheckout, sandbox: Option<&str>) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let [pack, head, base] = checkout.args(pack_at);
    let (disk, memory, note) = match sandbox {
        Some(size) => {
            // KiB, as ARCHIVES_KIB gives the archives' unpacked size; with no size known, on disk.
            let room = crate::review::go_lock::bytes(size).map_or(0, |b| (b / 4.0 / 1024.0) as u64);
            (
                format!(
                    "{ARCHIVES_KIB}memory=\nif [ \"$need\" -le {room} ] 2>/dev/null; then memory=memory\nelse EEVEE_SHM=${{FAKE_PROVIDER_ROOT-}}{SANDBOX_DISK}; fi\n"
                ),
                " $memory",
                format!("\n{}", crate::review::env_step::NOTE_UNTRACKED),
            )
        }
        None => (String::new(), " memory", String::new()),
    };
    format!(
        "cd .. || exit 1\n{}{disk}set -- {} {} {}{memory}\n{}{note}",
        adopt_store(),
        quote(&pack),
        quote(&head),
        quote(&base),
        store_layout().checkout()
    )
}

/// Sets need to the KiB the store's archives in .whooper-store take unpacked, as eevee-env's
/// checkout counts them: each group's `<n>.kib`, which eevee writes beside its compressed
/// `<n>.tar.zst` or `<n>.tar.gz`, else the size of a plain `<n>.tar` from a store archived before
/// archives were compressed. The compressed size alone would be a third of the room a checkout
/// needs. With no archives' folder, need is empty, so the checkout goes on disk.
const ARCHIVES_KIB: &str = r#"need=
if [ -d .whooper-store ]; then
  need=0
  for f in .whooper-store/*.path; do
    [ -f "$f" ] || continue
    n=${f%.path}
    if [ -f "$n.kib" ]; then k=$(cat "$n.kib"); else k=$(du -sk "$n.tar" 2>/dev/null | cut -f1); fi
    need=$((need + ${k:-0}))
  done
fi
"#;

/// Where the review's sandbox unpacks the store's archives (store_checkout): /var/tmp, which is on
/// the root's disk, never in memory as /dev/shm is and /tmp may be, below the root the fake
/// provider's commands get (FAKE_PROVIDER_ROOT), which a real sandbox doesn't set.
const SANDBOX_DISK: &str = "/var/tmp";

/// What an environment from a dependency store puts in and runs first, as eevee-env's runner
/// readies it (Env::ready): the pack in parts at STORE_PARTS_AT, and store_checkout, from the head's
/// checkout, with sandbox as store_checkout says.
pub fn store_ready(
    checkout: &StoreCheckout,
    pack: Vec<u8>,
    sandbox: Option<&str>,
) -> (Vec<Put>, EnvCommand) {
    let rel = STORE_PARTS_AT.trim_start_matches("/workspace/");
    let puts = vec![Put {
        at: STORE_PARTS_AT.into(),
        bytes: pack,
        doing: "put the store checkout's pack".into(),
    }];
    let command = EnvCommand::sh(
        &store_checkout(rel, checkout, sandbox),
        Vec::<String>::new(),
    )
    .cwd(HEAD_AT);
    (puts, command)
}

/// Copies from to to, following links, skipping what is neither a file nor a folder, or what is gone
/// by the time it is copied, as the temporary file of connections.json, which the connections step
/// writes beside the review, and refusing a link that leads back to a folder it is copying, which would never end.
fn copy_followed(from: &Path, to: &Path) -> Result<()> {
    copy_within(from, to, &mut Vec::new())
}

fn copy_within(from: &Path, to: &Path, above: &mut Vec<PathBuf>) -> Result<()> {
    let Ok(meta) = fs::metadata(from) else {
        return Ok(());
    };
    if meta.is_dir() {
        let real = fs::canonicalize(from)?;
        if above.contains(&real) {
            crate::fail!(
                "whooper-review: {} leads back to {}, a folder that holds it, so Whooper can't copy it to the provider",
                from.display(),
                real.display()
            )
        }
        above.push(real);
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_within(&entry.path(), &to.join(entry.file_name()), above)?;
        }
        above.pop();
    } else if meta.is_file() {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::copy(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && fs::metadata(from).is_err() => {}
            copied => {
                copied?;
            }
        }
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
            SCHEMAS_AT.into(),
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

/// log.md's section on what of the review in run ran on its provider and what on this Mac, from
/// run.json's place, or None for a review on this Mac.
pub fn ran_where(run: &Path) -> Option<String> {
    let ran = fsx::read_object(&run.join("run.json"))?;
    let place = ran.get("place")?;
    let provider = place["provider"].as_str()?;
    let steps = place["ran"].as_object()?;
    let words = |step: &str| match step {
        "checkouts" => "the checkouts".to_string(),
        "setup" => "the repo's setup command".to_string(),
        "agent" => "the review's agent".to_string(),
        "teardown" => "the repo's teardown command".to_string(),
        other => format!("the {other} step"),
    };
    let at = |where_: &str| -> Vec<String> {
        steps
            .iter()
            .filter(|(_, v)| *v == where_)
            .map(|(k, _)| words(k))
            .collect()
    };
    let (there, here) = (at("provider"), at("this Mac"));
    let store = &place["store"];
    let store = match store["hit"].as_bool() {
        Some(true) => format!(
            " The repo's setup didn't run for this review: its environments started from a dependency store of the default branch at {}, built by the store's setup, with the head and the merge base checked out over it.",
            store["commit"]
                .as_str()
                .map_or("", |c| &c[..c.len().min(12)])
        ),
        Some(false) if store["near"] == true && store["top_up_failed"].is_string() => format!(
            " No dependency store matched this review ({}), and the repo's setup failed on top of the newest ({}), so it ran from the image.",
            store["why"].as_str().unwrap_or(""),
            store["top_up_failed"].as_str().unwrap_or("")
        ),
        Some(false) if store["near"] == true => format!(
            " No dependency store matched this review ({}), so the repo's setup ran on top of the newest, of the default branch at {}, installing only the difference{}.",
            store["why"].as_str().unwrap_or(""),
            store["commit"]
                .as_str()
                .map_or("", |c| &c[..c.len().min(12)]),
            store["topped_up_seconds"]
                .as_u64()
                .map(|s| format!(" in {s} s"))
                .unwrap_or_default()
        ),
        Some(false) => format!(
            " No dependency store fit this review, so the repo's setup ran: {}.",
            store["why"].as_str().unwrap_or("")
        ),
        None => String::new(),
    };
    let joined = |list: Vec<String>| {
        let list: Vec<&str> = list.iter().map(String::as_str).collect();
        match list.is_empty() {
            true => "nothing".to_string(),
            false => fsx::joined(&list, "and"),
        }
    };
    Some(format!(
        "\n## Where this review ran\n\nWhooper wrote this section. On provider {provider}, in environments made from the repo's environment file: {}. On this Mac: {}.{store}\n",
        joined(there),
        joined(here)
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sandboxs_peak_memory_reads_from_cgroup_v2_or_v1_and_shows_in_gib_of_its_size() {
        // cgroup v2: memory.peak, then memory.events' oom_kill.
        let (peak, kills) = super::read_peak("22870700032\noom_kill 2\n");
        assert_eq!((peak, kills), (Some(22_870_700_032), Some(2)));
        assert_eq!(
            super::peak_summary(peak.unwrap(), kills, "32Gi"),
            "sandbox peak 21.3 GiB of 32 GiB, 2 out-of-memory kills"
        );
        // cgroup v1 without oom_kill, and a size that isn't a quantity.
        assert_eq!(super::read_peak("1073741824\n"), (Some(1 << 30), None));
        assert_eq!(
            super::peak_summary(1 << 30, Some(0), "lots"),
            "sandbox peak 1 GiB of lots"
        );
        assert_eq!(
            super::peak_summary(1 << 30, Some(1), "6Gi"),
            "sandbox peak 1 GiB of 6 GiB, 1 out-of-memory kill"
        );
        // Neither file.
        assert_eq!(super::read_peak("-\n"), (None, None));
        assert_eq!(super::read_peak(""), (None, None));
        // PEAK_MEMORY reads cgroup v1's files, and prints `-` without any.
        let dir = tempfile::tempdir().unwrap();
        let printed = |dir: &std::path::Path| {
            let out = std::process::Command::new("sh")
                .args(["-c", super::PEAK_MEMORY, "sh"])
                .arg(dir)
                .output_locked()
                .unwrap();
            assert!(out.status.success());
            super::read_peak(&String::from_utf8_lossy(&out.stdout))
        };
        assert_eq!(printed(dir.path()), (None, None));
        std::fs::create_dir(dir.path().join("memory")).unwrap();
        std::fs::write(
            dir.path().join("memory/memory.max_usage_in_bytes"),
            "2048\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("memory/memory.oom_control"),
            "oom_kill_disable 0\nunder_oom 0\noom_kill 3\n",
        )
        .unwrap();
        assert_eq!(printed(dir.path()), (Some(2048), Some(3)));
    }

    use super::*;
    use eevee_sandbox::spawn::Spawn;

    #[test]
    fn a_sandbox_is_gone_when_the_provider_says_its_container_stopped_or_it_doesnt_exist() {
        use eevee_sandbox::error::ErrorKind;
        // CoreWeave's words, as three reviews of one PR got them once their sandbox stopped.
        let exited = r#"Internal error occurred: error executing command in container: failed to exec in container: failed to start exec "2a0c6b62": cannot enter container e10b572d, with err Could not find the container "e10b572d" from the sandbox "7566601a" containers list: Container does not exist"#;
        let stopped = r#"Internal error occurred: error executing command in container: failed to exec in container: failed to start exec "dfc118f1": cannot enter container 14affb8f, with err Sandbox not running, impossible to enter the container"#;
        assert!(gone(ErrorKind::Provider, exited));
        assert!(gone(ErrorKind::Provider, stopped));
        assert!(gone(ErrorKind::NotFound, "no environment env-1"));
        // Another failure of the provider's, or those words in a command's own error, isn't.
        assert!(!gone(
            ErrorKind::Provider,
            "Internal error occurred: connection reset"
        ));
        assert!(!gone(ErrorKind::Invalid, stopped));
        assert!(!gone(ErrorKind::CommandTimeout, exited));
    }

    /// Runs script with args in dir, with EEVEE_SHM at shm, failing the test when it fails;
    /// returns its standard output.
    fn run_sh(dir: &Path, shm: &Path, script: &str, args: &[&str]) -> String {
        // chown stands in for root's, which this test's user hasn't: it gives nothing away.
        let bin = shm.join(".bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("chown"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(bin.join("chown"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .arg("sh")
            .args(args)
            .current_dir(dir)
            .env("EEVEE_SHM", shm)
            .env("FAKE_PROVIDER_ROOT", shm.join("root"))
            .env("PATH", path)
            .output_locked()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn give_back_gives_each_steps_copies_to_that_steps_own_user() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        let shm = dir.path().join("shm");
        for step in ["connections", "test-gaps"] {
            let copy = work.join(".whooper-steps").join(step);
            fs::create_dir_all(copy.join("head/sub")).unwrap();
            fs::create_dir_all(work.join(format!(".whooper-steps/{step}.scratch"))).unwrap();
            let admin = work.join(format!("head/.git/worktrees/{step}"));
            fs::create_dir_all(&admin).unwrap();
            fs::write(copy.join(".admin"), format!("{}\n", admin.display())).unwrap();
        }
        // chown, which this test's user can't run as root's, logs each folder and its owner.
        let log = dir.path().join("chowned");
        let bin = shm.join(".bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            bin.join("chown"),
            format!(
                "#!/bin/sh\n[ \"$1\" = -h ] && shift\n[ \"$1\" = -R ] && shift\n[ \"$1\" = -h ] && shift\nowner=$1; shift\nfor a; do echo \"$owner $a\"; done >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(bin.join("chown"), fs::Permissions::from_mode(0o755)).unwrap();
        // The run directory, in Whooper's mount, goes to the agent's user.
        fs::create_dir_all(dir.path().join("whooper/run")).unwrap();
        let mut args = vec![
            "steps".to_string(),
            format!("..{RUN_AT}"),
            "10001:10001".to_string(),
        ];
        args.extend(crate::review::env_step::step_owners());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = Command::new("sh")
            .args(["-c", GIVE_BACK, "sh"])
            .args(&args)
            .current_dir(&work)
            .env("PATH", path)
            .output_locked()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let chowned = fs::read_to_string(&log).unwrap();
        let owner = |path: &str| -> Vec<&str> {
            chowned
                .lines()
                .filter(|l| l.ends_with(path))
                .map(|l| l.split(' ').next().unwrap())
                .collect()
        };
        assert_eq!(owner("connections/head/sub"), ["10002:10002"], "{chowned}");
        assert_eq!(owner("test-gaps/head/sub"), ["10003:10003"], "{chowned}");
        assert_eq!(owner("test-gaps.scratch"), ["10003:10003"], "{chowned}");
        assert_eq!(owner("worktrees/test-gaps"), ["10003:10003"], "{chowned}");
        assert_eq!(owner("worktrees/connections"), ["10002:10002"], "{chowned}");
        assert_eq!(owner("whooper/run"), ["10001:10001"], "{chowned}");
        assert!(dir.path().join("whooper/.put/agent-started").is_file());
    }

    #[test]
    fn a_checkout_from_a_store_in_the_reviews_sandbox_stays_on_disk_and_notes_what_git_doesnt_track()
     {
        let (work, shm, _dirs) = sandbox_checkout("16Ki", PLAIN_TAR);
        let (work, shm) = (work.as_path(), shm.as_path());
        // The head in place, the merge base a worktree named base beside it, and the archive
        // unpacked in a folder of its own on the sandbox's disk, linked from where it was: the
        // sandbox lives the whole review, and its memory, of which the archive would take more
        // than a quarter, goes to the agent's and the steps' builds.
        assert_eq!(fs::read_to_string(work.join("head/a")).unwrap(), "head\n");
        assert!(fs::symlink_metadata(work.join("base")).unwrap().is_dir());
        assert_eq!(fs::read_to_string(work.join("base/a")).unwrap(), "base\n");
        let link = fs::read_link(work.join("head/node_modules")).unwrap();
        assert!(link.starts_with(shm.join("root/var/tmp")), "{link:?}");
        assert_eq!(
            fs::read_to_string(work.join("head/node_modules/p")).unwrap(),
            "pad\n"
        );
        let in_memory: Vec<_> = fs::read_dir(shm)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != ".bin" && n != "root")
            .collect();
        assert!(in_memory.is_empty(), "{in_memory:?}");
        assert!(work.join("head/.git/worktrees/base").is_dir());
        assert_eq!(
            run_sh(work, shm, "git -C head config core.checkStat", &[]),
            "minimal"
        );
        // Noted with the checkout: the dependency folder, and no change to tracked files.
        let untracked = fs::read_to_string(work.join(".whooper-steps/untracked-head")).unwrap();
        assert_eq!(untracked, "node_modules\n");
        assert!(work.join(".whooper-steps/untracked-base").is_file());
        // A step's copy of the merge base holds its commit.
        run_sh(
            work,
            shm,
            crate::review::env_step::STEP_COPY,
            &[
                ".whooper-steps/x",
                "10002:10002",
                "step-home",
                ".whooper-steps/x.scratch",
            ],
        );
        assert_eq!(
            fs::read_to_string(work.join(".whooper-steps/x/base/a")).unwrap(),
            "base\n"
        );
    }

    #[test]
    fn a_checkout_from_a_store_whose_archives_take_a_quarter_of_the_sandboxs_memory_goes_in_memory()
    {
        // A step's own environment, which lives minutes, keeps the merge base in memory always.
        let checkout = StoreCheckout::Checkout {
            pack: PathBuf::from("none"),
            head: "h".into(),
            base: "b".into(),
        };
        assert!(store_checkout("none", &checkout, None).contains(" memory\n"));
        // The review's sandbox does when the archive, a few KiB, takes at most a quarter of its
        // memory, and the archive goes there too, so the sandbox opens in seconds.
        // A store archived before eevee compressed its archives, a plain tar, and one archived now.
        for archive in [PLAIN_TAR, &compressed(None)] {
            let (work, shm, _dirs) = sandbox_checkout("1Gi", archive);
            assert_eq!(fs::read_to_string(work.join("base/a")).unwrap(), "base\n");
            for linked in ["base", "head/node_modules"] {
                let link = fs::read_link(work.join(linked)).unwrap();
                assert!(
                    link.starts_with(&shm) && !link.starts_with(shm.join("root")),
                    "{link:?}"
                );
            }
            assert_eq!(
                fs::read_to_string(work.join("head/node_modules/p")).unwrap(),
                "pad\n"
            );
            assert!(work.join(".whooper-steps/untracked-head").is_file());
        }
    }

    #[test]
    fn a_compressed_store_goes_in_memory_by_the_size_its_folders_take_unpacked() {
        // The archive takes a few KiB, but its folders would take 1,000,000 KiB unpacked, as its
        // deps.kib says, more than a quarter of 1 GiB, so they unpack on the sandbox's disk.
        let (work, shm, _dirs) = sandbox_checkout("1Gi", &compressed(Some(1_000_000)));
        let link = fs::read_link(work.join("head/node_modules")).unwrap();
        assert!(link.starts_with(shm.join("root/var/tmp")), "{link:?}");
        assert!(
            !fs::symlink_metadata(work.join("base"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(work.join("head/node_modules/p")).unwrap(),
            "pad\n"
        );
    }

    /// Archives head/node_modules, from /workspace, as a store archived before eevee compressed
    /// its archives: a plain tar of the folder from its parent.
    const PLAIN_TAR: &str = "mkdir .whooper-store && tar -cf .whooper-store/1.tar -C head node_modules && \
         rm -r head/node_modules && echo head/node_modules > .whooper-store/1.path";

    /// Archives head/node_modules, from /workspace, as eevee-env does now (Layout::archive), one
    /// compressed tar beside deps.kib, which kib, when given, replaces.
    fn compressed(kib: Option<u64>) -> String {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut script = format!(
            "sh -c {} sh head/node_modules && ls .whooper-store/deps.tar.* >/dev/null",
            quote(&store_layout().archive())
        );
        if let Some(kib) = kib {
            script.push_str(&format!(" && echo {kib} > .whooper-store/deps.kib"));
        }
        script
    }

    /// Runs the review's sandbox's store checkout, for a sandbox of memory, of a repository at head
    /// checked out at the store's commit, with a dependency folder git doesn't track kept as an
    /// archive by archive, run in the workspace; returns the workspace, the memory folder
    /// (EEVEE_SHM, with the fake provider's root in it), and what holds them.
    fn sandbox_checkout(memory: &str, archive: &str) -> (PathBuf, PathBuf, [tempfile::TempDir; 2]) {
        let dir = tempfile::tempdir().unwrap();
        let shm = tempfile::tempdir().unwrap();
        let (work, shm_at) = (dir.path().to_path_buf(), shm.path().to_path_buf());
        fs::create_dir_all(shm_at.join("root/var/tmp")).unwrap();
        // The store's commit, then the merge base's, then the head's.
        let commit = "git -c user.name=t -c user.email=t@t commit -qm";
        let revs = run_sh(
            &work,
            &shm_at,
            &format!(
                "git init -q head && cd head && echo store > a && git add a && {commit} store && \
                 echo base > a && {commit} base -a && echo head > a && {commit} head -a && \
                 git rev-parse HEAD HEAD~1 && git checkout -q HEAD~2 && \
                 mkdir node_modules && echo pad > node_modules/p && cd .. && {archive}"
            ),
            &[],
        );
        let (head, base_commit) = revs.split_once('\n').unwrap();
        let checkout = StoreCheckout::Checkout {
            pack: PathBuf::from("none"),
            head: head.to_string(),
            base: base_commit.to_string(),
        };
        let script = store_checkout("none", &checkout, Some(memory));
        run_sh(&work.join("head"), &shm_at, &script, &[]);
        (work, shm_at, [dir, shm])
    }

    #[test]
    fn the_owner_is_the_same_through_a_link_to_the_state_folder() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        fs::create_dir(&state).unwrap();
        std::os::unix::fs::symlink(&state, dir.path().join("link")).unwrap();
        assert_eq!(owner(&state), owner(&dir.path().join("link")));
    }

    #[test]
    fn a_copy_follows_links_but_refuses_one_that_leads_back_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        fs::create_dir_all(skill.join("refs")).unwrap();
        fs::write(skill.join("SKILL.md"), "skill").unwrap();
        fs::write(dir.path().join("shared.md"), "shared").unwrap();
        std::os::unix::fs::symlink(dir.path().join("shared.md"), skill.join("refs/shared.md"))
            .unwrap();
        copy_followed(&skill, &dir.path().join("copy")).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("copy/refs/shared.md")).unwrap(),
            "shared"
        );
        std::os::unix::fs::symlink(&skill, skill.join("refs/loop")).unwrap();
        let e = copy_followed(&skill, &dir.path().join("again")).unwrap_err();
        assert!(e.message.contains("leads back to"), "{}", e.message);
    }
}
