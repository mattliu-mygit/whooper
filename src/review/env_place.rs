//! A review on a provider: where eevee's config names a provider for `[whooper] review`, the review's
//! agent steps run in that provider's environments, made from the repo's environment file
//! (src/environment_file.rs), while the rest of the review (the fetch, the checkouts, GitHub's reads,
//! and posting) stays on this Mac.
//!
//! Once a review (prepare), Whooper makes a setup environment from the file's image, with /workspace as
//! its folder; puts in a shallow git repository holding the head and merge-base commits (a git bundle
//! can't hold commits without their history, which Whooper's blob-less clone lacks), as a tar in parts
//! of at most 64 MiB, one put's most, which the checkouts join and unpack; checks them out
//! as /workspace/head and /workspace/base; runs the file's setup command in /workspace, with the
//! file's setup_secrets (given to that environment only when a setup command runs there) and
//! setup_network, the setup command alone also getting the secrets Whooper minted on this Mac just
//! before it (mint), on its input (SETUP_RUN); checks that no secret's value is left under
//! /workspace; snapshots /workspace; runs
//! the file's teardown command; and deletes the environment. The setup's output stays in a file
//! there until a step there replaced each secret's value with `[setup secret NAME]` (SETUP_RUN); only
//! that comes back, to the run directory's setup.log and the prompt. The setup also warns when Go's
//! or npm's cache is outside /workspace, since a snapshot keeps only that folder.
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
//! sandbox, each in copies of the checkouts of its own (src/review/env_step.rs).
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
//! (src/clean.rs), or [review] store_budget_gb's eviction (src/stores.rs) deletes it. A snapshot the
//! provider has no room for (`quota`) has Whooper delete its least recently used snapshots that
//! nothing uses and try once more (stores::make_room). A stop gives the review 4 seconds before a SIGKILL ends it with its provider, so the stop
//! also starts whooper clean --run <id> in a session of its own, which outlives the review and deletes
//! the run's environments and snapshot within 30 seconds (spawn_reaper).
//!
//! A review that a dependency store fits (src/stores.rs) makes no setup environment and no snapshot:
//! use_store has every environment of the job start from the store's snapshot and first check out
//! the head and the merge base over the store's checkout (STORE_CHECKOUT), from a pack of the objects
//! they hold that the store's commit lacks: an agent step's goes in at STORE_PACK_AT with its other
//! mounts and is checked out by its first before command, a PR-code step's goes in parts at
//! STORE_PARTS_AT (src/review/env_step.rs). run.json's place records the store as `store`, never as
//! `snapshot`, so Remove and whooper clean never delete it. A store's build (Job::Store,
//! build_store) is a setup environment with the head's checkout alone, its whole time limit the
//! setup's budget, measured before its snapshot.
//!
//! The setup, from its create to its snapshot, has a budget of its own within the review's time limit
//! (SETUP_LIMIT), so one that hangs ends there, naming what it was doing.
//!
//! A create the provider answers `no_response`, as CoreWeave does when a sandbox didn't reach running
//! in time, is tried twice more, with the same idempotency key (create_retrying), for the setup's
//! environment and each step's; eevee retries an agent step's create itself. A provider with no room
//! for an environment, which answers `quota` to the setup's create or, past eevee's retries, to an
//! agent step's, ends the review with QUOTA's exit: no failure, the review waits for a later round
//! (src/review.rs, src/round.rs).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eevee_sandbox::client::Provider;
use eevee_sandbox::types::{
    CreateRequest, EnvironmentDefinition, EnvironmentId, ExecRequest, Network, Resources,
    SnapshotId, Stream,
};
use serde_json::{Value, json};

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
const CHECKOUT_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The setup's budget: how long the setup environment, from its create to its snapshot, may take
/// within the review's time limit, so a setup that hangs, as when a provider's command never
/// returns, ends there, naming what it was doing, and leaves the agent most of the review's time.
/// The slowest setup seen took about 2 minutes (example-org/example-app's); raise it when a repo's setup
/// needs longer.
pub const SETUP_LIMIT: Duration = Duration::from_secs(20 * 60);
/// The most of the repository's tar one put carries: the contract's 64 MiB for one put's tar,
/// less room for the tar that wraps each part (its header, padding, and end).
const PUT_PART: usize = 64 * 1024 * 1024 - 64 * 1024;

/// PUT_PART, or the size WHOOPER_PUT_PART_BYTES gives when smaller: the black-box tests set it, so a
/// test of a repository in parts puts megabytes, not 65 MiB.
pub(crate) fn put_part() -> usize {
    std::env::var("WHOOPER_PUT_PART_BYTES")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0 && n < PUT_PART)
        .unwrap_or(PUT_PART)
}
/// Where the repository's tar goes, in parts, before the checkouts unpack it: in /workspace, the only
/// folder every provider's commands and puts agree on, and removed before anything snapshots it.
const PARTS_AT: &str = "/workspace/.whooper-repo";
/// The waits before each retry of a create the provider answered `no_response`, as CoreWeave does
/// when a sandbox didn't reach running in time or its API was briefly unavailable. A retry sends the
/// same idempotency key, so it gets back the environment the failed create made, if any, which the
/// provider waits on again, and leaves nothing behind.
const CREATE_RETRY_WAITS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(15)];
/// The most of the setup's standard output the prompt shows.
const SETUP_SHOWN: usize = 4096;
/// What of the review's time the setup leaves for reading its output back once its command ends.
const SETUP_RESERVE: Duration = Duration::from_secs(30);
/// How long a minted setup secret's command may take on this Mac.
const MINT_LIMIT: Duration = Duration::from_secs(60);
/// The shortest value a minted setup secret may have: SETUP_RUN replaces and SECRETS_LEFT looks for
/// only values at least this long, as shorter text turns up by chance.
const MINT_SHORTEST: usize = 8;
/// The teardown command's time limit in each environment.
pub const TEARDOWN_LIMIT: Duration = Duration::from_secs(2 * 60);
/// How long whooper clean --run may take, which a stop starts: the 30 seconds a stopped review's
/// environments may outlive it.
pub const REAP_LIMIT: Duration = Duration::from_secs(28);

/// Runs the repo's setup command in its environment and prints what it printed with each setup
/// secret's value replaced, so only that leaves the environment. Run in /workspace as
/// `perl -e SETUP_RUN -- <seconds> <setup> <secret names>`, with the minted secrets on its input as
/// `NAME=value` lines (a provider can't hold a value Whooper makes, and a command's arguments and
/// environment would show it; eevee's contract, Secrets, has a product's own value go on a
/// command's stdin, which a provider never logs), which it adds to its environment and the names.
/// It runs `sh -c <setup>` in its own process group, which a provider's cancel stops whole, its
/// output in files outside /workspace; stops it after seconds, exiting 124; then replaces, longest first, each secret's whole value and each line of it, trimmed, of at least 8
/// characters, as written and as a JSON string escapes it, with `[setup secret NAME]`, and prints the
/// setup's output on stdout and its errors on stderr, each its last 4 MiB, starting at a whole line.
/// While the setup runs, it looks at its output every second and, when the setup printed whole lines
/// since, prints on stderr SETUP_LINE and the newest of them, its secrets replaced as above and cut
/// to what a terminal shows last (after a carriage return, without color codes), so Whooper sees the
/// setup at work before it ends (Place::run_setup). A line it read only part of, as one longer than
/// the 64 KiB it reads, it leaves out, since a secret's value in it could be cut where no
/// replacement matches. The setup runs in this shell's sh, so what it exports is seen after it: then
/// it warns, on stderr, when Go's module cache or npm's cache, as go and npm report them, or as
/// GOMODCACHE and npm_config_cache say where those tools are missing, is outside /workspace, which the
/// snapshot keeps alone. It exits as the setup exited.
const SETUP_RUN: &str = r#"use strict;
use warnings;
use File::Temp qw(tempfile);
use POSIX ();
use Time::HiRes ();
my ($seconds, $setup, @names) = @ARGV;
while (my $line = <STDIN>) {
  chomp $line;
  my ($name, $value) = split(/=/, $line, 2);
  next unless defined $value;
  $ENV{$name} = $value;
  push @names, $name;
}
my $wrap = <<'SH';
status=0
eval "$1" || status=$?
warn_outside() {
  case "$2" in
    ''|/workspace|/workspace/*) ;;
    *) echo "whooper: $1 is $2, outside /workspace: the snapshot keeps only /workspace, so the review's agent won't find what the setup put there; set $3 under /workspace" >&2 ;;
  esac
}
if command -v go >/dev/null 2>&1; then
  warn_outside "go env GOMODCACHE" "$(go env GOMODCACHE 2>/dev/null)" GOMODCACHE
else
  warn_outside GOMODCACHE "${GOMODCACHE-}" GOMODCACHE
fi
if command -v npm >/dev/null 2>&1; then
  warn_outside "npm config get cache" "$(npm config get cache 2>/dev/null)" npm_config_cache
else
  warn_outside npm_config_cache "${npm_config_cache-}" npm_config_cache
fi
exit $status
SH
my @found;
for my $name (@names) {
  my $value = $ENV{$name};
  next unless defined $value;
  for my $text ($value, split(/\r?\n/, $value)) {
    (my $trimmed = $text) =~ s/^\s+|\s+$//g;
    next unless length($trimmed) >= 8;
    push @found, [$trimmed, $name];
    (my $json = $trimmed) =~ s/(["\\])/\\$1/g;
    $json =~ s/([\x00-\x1f])/sprintf("\\u%04x", ord($1))/ge;
    push @found, [$json, $name] if $json ne $trimmed;
  }
}
@found = sort { length($b->[0]) <=> length($a->[0]) } @found;
sub scrub {
  my ($text) = @_;
  for my $secret (@found) {
    my ($value, $name) = @$secret;
    $text =~ s/\Q$value\E/[setup secret $name]/g;
  }
  return $text;
}
my ($out_fh, $out) = tempfile();
my ($err_fh, $err) = tempfile();
my $pid = fork();
exit 125 unless defined $pid;
if ($pid == 0) {
  open(STDIN, '<', '/dev/null');
  open(STDOUT, '>&', $out_fh);
  open(STDERR, '>&', $err_fh);
  exec('sh', '-c', $wrap, 'sh', $setup) or POSIX::_exit(127);
}
# How far each file's whole lines were read, which starts a line.
my %read = ($out => 0, $err => 0);
sub note {
  my ($line, $when);
  for my $path ($out, $err) {
    my @stat = Time::HiRes::stat($path) or next;
    my ($size, $old) = ($stat[7], $read{$path});
    next if $size <= $old;
    my $from = $size - $old > 65536 ? $size - 65536 : $old;
    open(my $in, '<', $path) or next;
    binmode $in;
    seek($in, $from, 0);
    my $got = '';
    read($in, $got, $size - $from);
    close $in;
    my $end = rindex($got, "\n");
    next if $end < 0;
    $read{$path} = $from + $end + 1;
    my $start = $end > 0 ? rindex($got, "\n", $end - 1) : -1;
    my $text = $start < 0 && $from != $old ? '' : substr($got, $start + 1, $end - $start - 1);
    ($line, $when) = ($text, $stat[9]) if !defined $when || $stat[9] >= $when;
  }
  return unless defined $line;
  $line = scrub($line);
  $line =~ s/\r\z//;
  $line =~ s/.*\r//s;
  $line =~ s/\e\[[0-9;?]*[ -\/]*[\@-~]//g;
  $line =~ s/[\x00-\x1f\x7f]+/ /g;
  $line =~ s/^\s+|\s+$//g;
  syswrite(STDERR, "\x1ewhooper-setup-line\t" . substr($line, 0, 1000) . "\n");
}
my $deadline = time + $seconds;
my $next_note = Time::HiRes::time() + 1;
my ($status, $late) = (0, 0);
while (1) {
  my $done = waitpid($pid, POSIX::WNOHANG());
  if ($done == $pid) { $status = $?; last; }
  if (time >= $deadline) {
    $SIG{TERM} = 'IGNORE';
    kill('TERM', -getpgrp());
    sleep 3;
    kill('KILL', $pid);
    waitpid($pid, 0);
    $late = 1;
    last;
  }
  if (Time::HiRes::time() >= $next_note) {
    note();
    $next_note = Time::HiRes::time() + 1;
  }
  select(undef, undef, undef, 0.2);
}
sub shown {
  my ($path) = @_;
  open(my $in, '<', $path) or return '';
  binmode $in;
  local $/;
  my $text = <$in>;
  close $in;
  $text = '' unless defined $text;
  my $most = 4 * 1024 * 1024;
  if (length($text) > $most) {
    $text = substr($text, -$most);
    $text =~ s/\A[^\n]*\n?//;
  }
  return scrub($text);
}
binmode STDOUT;
binmode STDERR;
print STDOUT shown($out);
print STDERR shown($err);
unlink $out, $err;
exit 124 if $late;
exit(($status & 127) ? 128 + ($status & 127) : $status >> 8);
"#;

/// What starts each line SETUP_RUN prints on stderr while the setup runs, which says the setup's
/// newest line of output, for the review's progress; the rest of the line is that line.
const SETUP_LINE: &[u8] = b"\x1ewhooper-setup-line\t";

/// Lists the files under /workspace, the folder it runs in, that hold the value of a setup secret, as
/// `NAME<tab>/workspace/<path>`, never the value: run as `sh -c SECRETS_LEFT sh <secret names>`, with
/// the minted secrets on its input as SETUP_RUN takes them. It looks for each line of a value of at
/// least 8 characters with grep -rlF, which follows no link.
const SECRETS_LEFT: &str = r#"while IFS= read -r line; do
  export "${line%%=*}=${line#*=}"
  set -- "$@" "${line%%=*}"
done
patterns=$(mktemp) || exit 125
for name; do
  eval "value=\${$name-}"
  printf '%s\n' "$value" | awk 'length($0) >= 8' > "$patterns"
  if [ -s "$patterns" ]; then
    grep -rlF -f "$patterns" -- . 2>/dev/null | while IFS= read -r file; do
      printf '%s\t/workspace/%s\n' "$name" "${file#./}"
    done
  fi
done
rm -f "$patterns""#;

/// The checkouts, run in /workspace as `sh -c CHECKOUTS sh <head> <merge base>`, a store's build
/// (src/stores.rs) giving no merge base, which it then doesn't check out: first unpacks the
/// repository's tar, which came in parts under PARTS_AT, in order, as files of this user's (-o), and
/// removes the parts.
const CHECKOUTS: &str = r#"cat .whooper-repo/part-* | tar -x -p -o -f - && rm -rf .whooper-repo && git -C head checkout -q -f --detach "$1" && { [ -z "$2" ] || { git clone -q --no-checkout head base && git -C base checkout -q --detach "$2"; }; }"#;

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

/// The setup secrets Whooper minted on this Mac for one setup, as (name, value): they live only in
/// this process's memory and the setup command's environment.
struct Minted(Vec<(String, String)>);

impl Minted {
    /// The input of SETUP_RUN and SECRETS_LEFT: a `NAME=value` line each.
    fn input(&self) -> Vec<u8> {
        self.0
            .iter()
            .map(|(name, value)| format!("{name}={value}\n"))
            .collect::<String>()
            .into_bytes()
    }

    /// text with each value replaced, as SETUP_RUN replaces it.
    fn hide(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (name, value) in &self.0 {
            text = text.replace(value.as_str(), &format!("[setup secret {name}]"));
        }
        text
    }
}

/// Runs a minted setup secret's command on this Mac, without a shell, within MINT_LIMIT, and returns
/// its output, trimmed, or why it isn't a value: it failed, or printed less than MINT_SHORTEST
/// characters, or more than one line. Why never holds what it printed on its standard output.
fn mint(command: &[String]) -> std::result::Result<String, String> {
    use std::io::Read;
    let mut child = Command::new(&command[0]);
    child
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = proc::spawn(&mut child).map_err(|e| format!("couldn't start it: {e}"))?;
    let read = |mut from: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = from.read_to_end(&mut bytes);
            bytes
        })
    };
    let out = read(Box::new(child.stdout.take().expect("piped")));
    let err = read(Box::new(child.stderr.take().expect("piped")));
    let ended = proc::wait(&mut child, Some(MINT_LIMIT));
    let out = String::from_utf8(out.join().unwrap_or_default()).unwrap_or_default();
    let err = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    match ended {
        proc::Ended::Exited(0) => {}
        proc::Ended::Exited(code) => {
            let said = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            let said: String = said.trim().chars().take(200).collect();
            return Err(
                match said.is_empty() || said.contains(out.trim()) && !out.trim().is_empty() {
                    true => format!("it exited {code}"),
                    false => format!("it exited {code}: {said}"),
                },
            );
        }
        proc::Ended::TimedOut => {
            return Err(format!(
                "it didn't end within {} seconds",
                MINT_LIMIT.as_secs()
            ));
        }
        proc::Ended::Stopped => return Err("the review was stopped".into()),
    }
    let value = out.trim();
    if value.contains(['\n', '\r', '\0']) {
        return Err("it printed more than one line".into());
    }
    if value.chars().count() < MINT_SHORTEST {
        return Err(format!("it printed fewer than {MINT_SHORTEST} characters"));
    }
    Ok(value.to_string())
}

/// Whose environments a Place makes: a review's, a swarm agent's (src/swarm_place.rs), ask n of the
/// run, which takes an angle, or any other ask's on a provider, ask n (src/ask_place.rs).
#[derive(Clone, Debug)]
pub enum Job {
    Review,
    Swarm {
        angle: String,
        ask: u64,
    },
    Ask {
        ask: u64,
    },
    /// A dependency store's build (src/stores.rs), whose run is the build's own.
    Store,
}

/// What an environment made from a dependency store does first (STORE_CHECKOUT).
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

    /// STORE_CHECKOUT's arguments, with the pack at pack_at, relative to /workspace: empty ones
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

/// After a near miss's setup topped up a store's dependencies, keeps each folder the store keeps as
/// an archive as one again, run in /workspace: from where STORE_CHECKOUT unpacked it, in memory or in
/// place, replacing the store's own tar in this environment's copy, and removes the folder, all at
/// once, so the review's snapshot restores as quickly as the store's.
const STORE_REARCHIVE: &str = r#"set -e
tars=
for f in .whooper-store/*.path; do
  [ -f "$f" ] || continue
  n=${f%.path}; p=$(cat "$f")
  if [ -L "$p" ]; then
    d=$(readlink "$p")
    { tar -cf "$n.tar.new" -C "$(dirname "$d")" "$(basename "$d")" && rm "$p" && rm -rf "$d" && mv "$n.tar.new" "$n.tar"; } &
  elif [ -e "$p" ]; then
    { tar -cf "$n.tar.new" -C "$(dirname "$p")" "$(basename "$p")" && rm -rf "$p" && mv "$n.tar.new" "$n.tar"; } &
  else
    continue
  fi
  tars="$tars $!"
done
for t in $tars; do wait "$t" || { echo "couldn't archive the topped-up folders again" >&2; exit 1; }; done"#;

/// Keeps each folder it is given, under /workspace, where it runs, as one tar in .whooper-store,
/// beside a file naming the folder, and removes the folder, after a store's setup: a provider restores
/// a snapshot file by file, so a node_modules folder of 300,000 files took CoreWeave
/// minutes, where one archive of the same bytes took seconds (STORE_CHECKOUT unpacks them).
const STORE_ARCHIVE: &str = r#"set -e
rm -rf .whooper-store
mkdir .whooper-store
n=0
for p; do
  n=$((n + 1))
  [ -e "$p" ] || continue
  tar -cf ".whooper-store/$n.tar" -C "$(dirname "$p")" "$(basename "$p")"
  rm -rf "$p"
  printf '%s\n' "$p" > ".whooper-store/$n.path"
done"#;

/// Drops from each folder it is given, under /workspace, where it runs, what no review runs, before
/// a store's build archives them (a recipe's `prune`): source maps (`*.js.map` and the like),
/// packages' own tests
/// (`__tests__`, `__fixtures__`), Go modules' tests and test data (`*_test.go` and `testdata` in a
/// module cache's `<module>@<version>` folders, which Go never builds for a module that imports
/// them), and other platforms' binaries (Mach-O and Windows executables and libraries, which a
/// Linux environment can't run). It prints how many KiB it dropped.
const STORE_PRUNE: &str = r#"before=$(du -sk "$@" 2>/dev/null | awk '{s+=$1} END {print s+0}')
for p; do
  [ -d "$p" ] || continue
  find "$p" \( -type d \( -name __tests__ -o -name __fixtures__ -o \( -name testdata -path '*@*' \) \) -prune -print0 \) -o \
    \( -type f \( -name '*.js.map' -o -name '*.mjs.map' -o -name '*.cjs.map' -o -name '*.css.map' -o -name '*.d.ts.map' -o \( -name '*_test.go' -path '*@*' \) \) -print0 \) 2>/dev/null |
    xargs -0 sh -c 'for f; do chmod u+w "${f%/*}" 2>/dev/null; chmod -R u+w "$f" 2>/dev/null; rm -rf "$f"; done' sh
  find "$p" -type f -size +64k \( -name '*.node' -o -name '*.dylib' -o -name '*.dll' -o -name '*.exe' -o ! -name '*.*' \) -print0 2>/dev/null |
    perl -0ne 'chomp; open(my $f, "<", $_) or next; read($f, my $m, 4); close $f;
      unlink $_ if $m =~ /\A(\xcf\xfa\xed\xfe|\xce\xfa\xed\xfe|\xfe\xed\xfa\xcf|\xfe\xed\xfa\xce|MZ)/'
done
after=$(du -sk "$@" 2>/dev/null | awk '{s+=$1} END {print s+0}')
echo "pruned $((before - after)) KiB""#;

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

/// Checks out the head and the merge base in an environment made from a dependency store, whose
/// /workspace/head holds a shallow repository of the store's commit with its dependencies installed
/// beside the files, run in /workspace as `sh -c STORE_CHECKOUT sh <pack> <head> <merge base>
/// [memory]`. It adds the pack, a file or a folder of parts, to the repository; marks the two
/// commits shallow, as their history isn't there; and checks the head out in place, leaving the
/// files the setup added that git doesn't track, such as node_modules, while it adds the merge base
/// as a worktree at /workspace/base. Meanwhile it unpacks the folders the store keeps as archives
/// (STORE_ARCHIVE), all at once, into a folder of its own in /dev/shm, which is in memory, linked
/// from where they were, when it has room for them with a quarter to spare, else in place, and has
/// git ignore those in the head's checkout. With no head, as from a near miss's snapshot, which
/// holds the checkouts, it only unpacks, and points the merge base's worktree and the head's
/// repository at each other where this environment's /workspace is, which a provider may put
/// elsewhere than the setup's.
///
/// With `memory`, in an environment no snapshot is taken of, the merge base's worktree goes in a
/// folder of its own in /dev/shm too, linked from /workspace/base, when what is left there holds
/// the merge base's files with a quarter to spare: on CoreWeave, writing 30,000 files there took
/// 1.3 s against 11.6 s in /workspace. It takes the environment's memory, about 0.5 GB for such a
/// checkout. A near miss's setup environment, whose snapshot keeps /workspace alone, passes none.
///
/// The head's repository compares only a file's size and modification time with what its index
/// noted (core.checkStat=minimal, core.trustctime=false): a provider restores a snapshot's files
/// with new inode numbers and change times, so git would otherwise read all 30,000 files again
/// to check out over them (0.6 s against about 10 s). The cost is that git misses an edit made in
/// the same second as the file's last write that keeps its size. Every file of the checkout comes
/// from the pack or the store's snapshot, written before this script ran, and an agent's or a
/// step's edit comes seconds later, so none is missed in practice.
pub const STORE_CHECKOUT: &str = r#"set -e
pack=$1 head=$2 base=$3 memory=$4
shm=${WHOOPER_SHM:-/dev/shm}
free=$(df -Pk "$shm" 2>/dev/null | awk 'NR == 2 {print $4}')
free=${free:-0}
to=
if [ -d .whooper-store ]; then
  need=$(du -sk .whooper-store | cut -f1)
  if [ "$free" -gt $((need + need / 4)) ]; then
    to=$(mktemp -d "$shm/whooper-store.XXXXXX" 2>/dev/null) || to=
    # Every user there reads the folders, as where they were: the steps' user and an ask's agent
    # user among them.
    [ -z "$to" ] || chmod 755 "$to" || to=
  fi
  [ -z "$to" ] || free=$((free - need - need / 4))
fi
checkouts=
if [ -n "$head" ]; then (
  if [ -d "$pack" ]; then
    cat "$pack"/part-* | git -C head index-pack --stdin >/dev/null
    rm -rf "$pack"
  elif [ -s "$pack" ]; then
    git -C head index-pack --stdin < "$pack" >/dev/null
  fi
  for c in "$head" "$base"; do
    grep -qx "$c" head/.git/shallow 2>/dev/null || echo "$c" >> head/.git/shallow
  done
  git -C head config core.checkStat minimal
  git -C head config core.trustctime false
  rm -rf base
  at=../base
  if [ -n "$memory" ]; then
    size=$(git -C head ls-tree -r -l "$base" | awk '$4 != "-" {s += $4} END {print int(s / 1024)}')
    # Every user reads it, as /workspace/base: the steps' user among them.
    if [ "$free" -gt $((size + size / 4)) ] && m=$(mktemp -d "$shm/whooper-base.XXXXXX" 2>/dev/null) &&
      chmod 755 "$m"; then
      at=$m/base
    fi
  fi
  git -C head checkout -q -f --detach "$head" & checkout=$!
  git -C head worktree add -q -f --detach "$at" "$base" & worktree=$!
  wait "$checkout" && wait "$worktree"
  [ "$at" = ../base ] || ln -s "$at" base
) & checkouts=$!
elif [ -f base/.git ] && [ -d head/.git/worktrees/base ]; then
  printf 'gitdir: %s\n' "$PWD/head/.git/worktrees/base" > base/.git
  printf '%s\n' "$PWD/base/.git" > head/.git/worktrees/base/gitdir
fi
if [ -d .whooper-store ]; then
  unpacks=
  for t in .whooper-store/*.tar; do
    [ -f "$t" ] || continue
    n=${t%.tar}; p=$(cat "$n.path")
    rm -rf "$p"
    if [ -n "$to" ]; then
      d="$to/${n##*/}"; mkdir -p "$d"
      { tar -xf "$t" -C "$d" && ln -s "$d/${p##*/}" "$p"; } &
    else
      tar -xf "$t" -C "$(dirname "$p")" &
    fi
    unpacks="$unpacks $!"
    case $p in head/*) mkdir -p head/.git/info; echo "/${p#head/}" >> head/.git/info/exclude ;; esac
  done
  for u in $unpacks; do wait "$u" || { echo "couldn't unpack the store's archives" >&2; exit 1; }; done
  for t in .whooper-store/*.path; do
    [ -f "$t" ] || continue
    p=$(cat "$t")
    [ -e "$p" ] || { echo "couldn't unpack the store's $p" >&2; exit 1; }
  done
fi
[ -z "$checkouts" ] || wait "$checkouts" || { echo "couldn't check out the head and the merge base over the store" >&2; exit 1; }"#;

/// A review's or a swarm agent's provider, its environment file, and what it made there.
pub struct Place {
    /// The provider's name in eevee's config.
    pub name: String,
    job: Job,
    provider: Arc<Provider>,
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
    /// Set once the review's use of the provider ended, which ends the thread that watches for a stop.
    ended: Arc<AtomicBool>,
    /// What each environment from a dependency store checks out first (use_store).
    checkout: Option<StoreCheckout>,
    /// The bytes /workspace took when a store's build snapshotted it.
    measured: u64,
    /// The folders a store's build keeps as archives (STORE_ARCHIVE).
    archive: Vec<String>,
    /// Whether a store's build prunes them first (STORE_PRUNE).
    prune: bool,
    /// A near miss's start, while prepare_near runs.
    near: Option<NearStart>,
    /// Whether a stop started whooper clean --run for the run (spawn_reaper).
    reaped: Arc<AtomicBool>,
    /// The review's sandbox (open_sandbox), once it is asked for, and the agent's login secret,
    /// which the steps' commands there go without.
    sandbox: Mutex<Option<Sandbox>>,
    secret: Option<String>,
    /// The sandbox's start command, held running until the review ends (Opened).
    held: Mutex<Option<eevee_sandbox::client::Running>>,
    /// The sandbox ask_sandbox_early asked for, until open_sandbox uses or discards it, and the
    /// threads deleting those discarded, which end waits for.
    early: Option<Early>,
    discards: Vec<std::thread::JoinHandle<()>>,
    /// When the place was made, near the review's start, which `seconds` counts from too.
    started: Instant,
}

/// The review's sandbox: opening, on a thread of its own, which gives its environment's id or why
/// it didn't open, then open or not.
enum Sandbox {
    Opening(std::thread::JoinHandle<std::result::Result<Opened, String>>),
    Open(Option<String>),
}

/// The review's sandbox as ask_sandbox_early asked for it: the store's snapshot it is made from,
/// when it was asked for, and the thread creating it, which gives its id or why there is none.
struct Early {
    snapshot: String,
    since: Instant,
    creating: std::thread::JoinHandle<std::result::Result<EnvironmentId, String>>,
}

/// The review's sandbox once it opened: its id, and the repo's start command, still running
/// (env_step::start_held) so that what it leaves running ends with it, or None when it ran to its
/// end or there is none.
type Opened = (String, Option<eevee_sandbox::client::Running>);

/// The file in the staging folder that says, once the sandbox opened or didn't, its id, or
/// `none` and why, which a step started meanwhile waits for (src/review/env_step.rs).
pub const SANDBOX_FILE: &str = "sandbox";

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

/// The tar of part n of the repository's tar, part, as the file part-NNNN, which sorts in order.
pub(crate) fn part_tar(n: usize, part: &[u8]) -> Result<Vec<u8>> {
    let mut header = tar::Header::new_gnu();
    header.set_size(part.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    let mut tar = tar::Builder::new(Vec::new());
    tar.append_data(&mut header, format!("part-{n:04}"), part)?;
    Ok(tar.into_inner()?)
}

/// Creates the environment request asks for, for what (such as "the setup"), retrying a
/// `no_response` after each of CREATE_RETRY_WAITS, saying so on stderr, unless stopped says to stop
/// first or the provider's connection has closed. Returns the last error.
pub fn create_retrying(
    provider: &Provider,
    request: &CreateRequest,
    what: &str,
    stopped: &dyn Fn() -> bool,
) -> std::result::Result<EnvironmentId, eevee_sandbox::error::Error> {
    let mut waits = CREATE_RETRY_WAITS.iter();
    loop {
        let e = match provider.create(request) {
            Ok(id) => return Ok(id),
            Err(e) => e,
        };
        let Some(wait) = waits.next() else {
            return Err(e);
        };
        if e.kind != eevee_sandbox::error::ErrorKind::NoResponse || provider.is_closed() {
            return Err(e);
        }
        eprintln!(
            "whooper-review: the provider didn't start {what}'s environment ({e}); trying again in {} seconds",
            wait.as_secs()
        );
        let until = Instant::now() + *wait;
        while Instant::now() < until {
            if stopped() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if stopped() {
            return Err(e);
        }
    }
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
            once.call_once(|| eprintln!("whooper: warning: {jobs} run on provider {name} at [agents.{agent}] review_level full: the agent runs every command it asks for in the provider's environment, which holds its model login, so a prompt injection in the PR could send that login to any host the repo's environment file's review_network allows, which could receive the model login; set review_level = \"auto\" to keep the agent to its CLI's sandbox there"));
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
    /// Starts the provider place names, in a session of its own, for job of the run run_id, whose run
    /// directory is run and work folder work, with the job's time limit, which runs from now.
    pub fn start(
        place: ReviewPlace,
        job: Job,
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
                        Job::Store => "a store build's time limit",
                    }
                ),
            ));
        }
        let staging = work.join("provider");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        let place = Place {
            name,
            job,
            provider: Arc::new(provider),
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
            ended: Arc::new(AtomicBool::new(false)),
            checkout: None,
            measured: 0,
            archive: Vec::new(),
            prune: false,
            near: None,
            reaped: Arc::new(AtomicBool::new(false)),
            sandbox: Mutex::new(None),
            secret: None,
            held: Mutex::new(None),
            early: None,
            discards: Vec::new(),
            started: Instant::now(),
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

    /// When the review's time limit passes, which the setup and the agent's steps share.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The file in the run directory that keeps what the setup printed: a swarm's own setup's goes
    /// beside the review's.
    fn setup_log(&self) -> &'static str {
        match self.job {
            Job::Review | Job::Store => "setup.log",
            Job::Swarm { .. } | Job::Ask { .. } => SWARM_SETUP_LOG,
        }
    }

    /// The ask, for a swarm agent's or an ask's place.
    fn ask(&self) -> Option<u64> {
        match self.job {
            Job::Review | Job::Store => None,
            Job::Swarm { ask, .. } | Job::Ask { ask } => Some(ask),
        }
    }

    /// The labels of the job's environments in phase: a swarm agent's say job swarm, its angle, and
    /// its ask.
    fn labels(&self, phase: &str) -> BTreeMap<String, String> {
        let mut labels = phase_labels(&self.owner, &self.run_id, phase);
        match &self.job {
            Job::Review => {}
            Job::Store => {
                labels.insert("job".into(), "store".into());
            }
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
    pub fn note_ran(&self, step: &str, at: &str) {
        match self.job {
            Job::Review | Job::Store => note_ran(&self.run, &self.name, step, at),
            Job::Swarm { .. } => note_ran(&self.run, &self.name, &format!("swarm {step}"), at),
            // An ask makes no setup of its own, so it notes nothing.
            Job::Ask { .. } => {}
        }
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

    /// The setup's budget: SETUP_LIMIT, or a store build's whole time limit.
    fn setup_limit(&self) -> Duration {
        match self.job {
            Job::Store => crate::stores::BUILD_LIMIT,
            _ => SETUP_LIMIT,
        }
    }

    /// Builds a dependency store of commit, from core (src/stores.rs): prepare's setup environment
    /// with the head's checkout alone, whose setup command is the store's, and the size of
    /// /workspace measured before the snapshot.
    pub fn build_store(
        &mut self,
        core: &Path,
        commit: &str,
        archive: &[String],
        prune: bool,
    ) -> Result<crate::stores::Built> {
        self.archive = archive.to_vec();
        self.prune = prune;
        // The setup's newest line, each time it changes, goes to the build's log.
        let last = Mutex::new(String::new());
        let noted = |line: &str| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if *last != line {
                eprintln!("setup: {line}");
                *last = line.to_string();
            }
        };
        let printed = self.prepare_in(core, commit, None, true, &noted)?;
        let Some(snapshot) = &self.snapshot else {
            crate::fail!("whooper-review: the store's setup made no snapshot")
        };
        Ok(crate::stores::Built {
            snapshot: snapshot.0.clone(),
            path: self.path.clone(),
            size_bytes: self.measured,
            printed,
        })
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
        let cli = match agent {
            "claude" => eevee::registry::Cli::Claude,
            "codex" => eevee::registry::Cli::Codex,
            "devin" => eevee::registry::Cli::Devin,
            "cursor" => eevee::registry::Cli::Cursor,
            _ => return None,
        };
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let mut hosts = match cli.hosts(&home) {
            Ok(hosts) => hosts,
            Err(e) => {
                eprintln!(
                    "whooper-review: no sandbox for the review, so each step makes an environment of its own: {}",
                    e.message
                );
                return None;
            }
        };
        for host in &self.environment.review_hosts {
            if !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        let request = CreateRequest {
            definition: EnvironmentDefinition {
                image: self.environment.image.clone(),
                install: None,
                workdir: eevee::spec::SNAPSHOT_FOLDER.to_string(),
                resources: self.environment.review_resources.clone(),
                // The steps after the agent, examples and mutation, may run past the review's
                // deadline, each to its own limit; the provider's longest lifetime at most.
                lifetime_seconds: (self.deadline.saturating_duration_since(Instant::now())
                    + AFTER_AGENT
                    + LIFETIME_MARGIN)
                    .as_secs()
                    .min(self.provider.capabilities().max_lifetime_seconds),
                network: Network::Allow { hosts },
                secrets: vec![cli.secret().to_string()],
                services: None,
            },
            labels: self.labels("sandbox"),
            idempotency_key: format!("{}-{key}-{}", self.run_id, self.owner),
            from_snapshot: Some(snapshot),
        };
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
        let (provider, name, run) = (
            Arc::clone(&self.provider),
            self.name.clone(),
            self.run.clone(),
        );
        let (deadline, place_started) = (self.deadline, self.started);
        let since = Instant::now();
        let creating = std::thread::spawn(move || {
            note_seconds(&run, &name, "sandbox_asked", place_started);
            let stopped = || proc::stopping() || Instant::now() >= deadline;
            let id = create_retrying(&provider, &request, "the review's sandbox", &stopped)
                .map_err(|e| format!("provider {name} couldn't create it: {e}"))?;
            let _ = add_environment(&run, &name, &id.0);
            note_seconds(&run, &name, "sandbox_create", since);
            Ok(id)
        });
        self.early = Some(Early {
            snapshot: store.snapshot,
            since,
            creating,
        });
    }

    /// Deletes the sandbox ask_sandbox_early asked for unless it is of snapshot, the store the
    /// review starts from: at once for a near miss or a miss, whose setup takes minutes.
    pub fn keep_early_only(&mut self, snapshot: Option<&str>) {
        if let Some(early) = self.early.take() {
            match snapshot == Some(early.snapshot.as_str()) {
                true => self.early = Some(early),
                false => self.discard_early(early),
            }
        }
    }

    /// Deletes the sandbox ask_sandbox_early asked for, which the review doesn't use, once its
    /// create ends, on a thread end waits for.
    fn discard_early(&mut self, early: Early) {
        let (provider, name, run) = (
            Arc::clone(&self.provider),
            self.name.clone(),
            self.run.clone(),
        );
        self.discards.push(std::thread::spawn(move || {
            if let Ok(Ok(id)) = early.creating.join()
                && provider.delete(&id).is_ok()
            {
                let _ = remove_environment(&run, &name, &id.0);
            }
        }));
    }

    /// Opens the review's sandbox, on a thread of its own, as soon as the snapshot the review's
    /// environments start from is known (a dependency store's, with its checkout, or the review's
    /// own): one environment from it, which the agent `agent` and every step that runs the PR's
    /// code then use (eevee's ProviderPlacement::environment, src/review/env_step.rs), each step in
    /// copies of the checkouts of its own, so the review restores the snapshot once, ahead of the
    /// agent, rather than once per step. It reaches the agent's hosts and review_network's, holds
    /// the agent's login secret, which eevee gives the agent and the steps' commands go without,
    /// and has review_resources' CPUs and memory; the checkout from the store and the repo's start
    /// command run there once, side by side (env_step::ready says what that asks of the start
    /// command), and what git doesn't track is noted with the checkout. The environment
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
            Some(early) if early.snapshot == snapshot.0 => Some(early),
            Some(early) => {
                self.discard_early(early);
                None
            }
            None => None,
        };
        let Some((cli, request)) = self.sandbox_request(agent, snapshot, "sandbox") else {
            if let Some(early) = early {
                self.discard_early(early);
            }
            return;
        };
        self.secret = Some(cli.secret().to_string());
        let (provider, name, run) = (
            Arc::clone(&self.provider),
            self.name.clone(),
            self.run.clone(),
        );
        let (checkout, start) = (self.checkout.clone(), self.environment.start.clone());
        let file = self.staging.join(SANDBOX_FILE);
        let unset = vec![cli.secret().to_string()];
        let lifetime = Duration::from_secs(request.definition.lifetime_seconds);
        let _ = fs::remove_file(&file);
        let (deadline, place_started) = (self.deadline, self.started);
        let handle = std::thread::spawn(move || {
            let since = early.as_ref().map_or_else(Instant::now, |e| e.since);
            let opened = (|| {
                let stopped = || proc::stopping() || Instant::now() >= deadline;
                // The early one, else a create of its own, as one whose create failed gets.
                let created = match early.map(|e| e.creating.join()) {
                    Some(Ok(Ok(id))) => Ok(id),
                    _ => {
                        note_seconds(&run, &name, "sandbox_asked", place_started);
                        let id =
                            create_retrying(&provider, &request, "the review's sandbox", &stopped);
                        if let Ok(id) = &id {
                            let _ = add_environment(&run, &name, &id.0);
                            note_seconds(&run, &name, "sandbox_create", since);
                        }
                        id
                    }
                };
                let id = created.map_err(|e| format!("provider {name} couldn't create it: {e}"))?;
                // The start command stays running while the review does, where the provider can
                // keep a command's stdin open, so what it leaves running, such as a database, ends
                // with it as with the sandbox; else it runs to its end.
                let hold = start.is_some() && provider.capabilities().stdin;
                let what = "the review's sandbox";
                let readied = std::thread::scope(|scope| {
                    let started = scope.spawn(|| match start.as_deref() {
                        Some(start) if hold => crate::review::env_step::start_held(
                            &provider, &name, &id, start, &unset, lifetime, what,
                        )
                        .map(Some),
                        Some(start) => {
                            crate::review::env_step::run_start(&provider, &id, start, &unset, what)
                                .map(|()| None)
                        }
                        None => Ok(None),
                    });
                    let checked = match checkout.as_ref() {
                        Some(checkout) => crate::review::env_step::check_out(
                            &provider, &name, &id, checkout, true, what,
                        ),
                        None => crate::review::env_step::note_untracked(&provider, &id, what),
                    };
                    let started = started.join().unwrap_or_else(|_| {
                        Err(format!(
                            "the repo's start command's thread panicked in {what}"
                        ))
                    });
                    match (checked, started) {
                        (Ok(()), started) => started,
                        (Err(why), started) => {
                            if let Ok(Some(held)) = started {
                                let _ = held.cancel();
                            }
                            Err(why)
                        }
                    }
                });
                let held = match readied {
                    Ok(held) => held,
                    Err(why) => {
                        if provider.delete(&id).is_ok() {
                            let _ = remove_environment(&run, &name, &id.0);
                        }
                        return Err(why);
                    }
                };
                note_seconds(&run, &name, "sandbox_ready", since);
                Ok((id.0, held))
            })();
            let _ = fsx::write_file(
                &file,
                &match &opened {
                    Ok((id, _)) => id.clone(),
                    Err(why) => format!("none {why}"),
                },
                false,
            );
            opened
        });
        *self.sandbox.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sandbox::Opening(handle));
    }

    /// Notes in run.json's `seconds` how long since the place was made key came.
    pub fn note_since_start(&self, key: &str) {
        note_seconds(&self.run, &self.name, key, self.started);
    }

    /// Whether id is the review's sandbox's, once it opened.
    fn is_sandbox(&self, id: &EnvironmentId) -> bool {
        matches!(
            &*self.sandbox.lock().unwrap_or_else(|e| e.into_inner()),
            Some(Sandbox::Open(Some(open))) if *open == id.0
        )
    }

    /// Whether open_sandbox started opening the review's sandbox.
    fn sandbox_opened(&self) -> bool {
        self.sandbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// The review's sandbox's id once it opened, waiting for it, or None when there is none.
    pub fn sandbox(&self) -> Option<String> {
        let mut slot = self.sandbox.lock().unwrap_or_else(|e| e.into_inner());
        let id = match slot.take() {
            Some(Sandbox::Opening(handle)) => match handle.join() {
                Ok(Ok((id, held))) => {
                    *self.held.lock().unwrap_or_else(|e| e.into_inner()) = held;
                    Some(id)
                }
                Ok(Err(why)) => {
                    eprintln!(
                        "whooper-review: the review's sandbox didn't open, so each step makes an environment of its own: {why}"
                    );
                    None
                }
                Err(_) => None,
            },
            Some(Sandbox::Open(id)) => id,
            None => return None,
        };
        *slot = Some(Sandbox::Open(id.clone()));
        id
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
    /// archives again (STORE_REARCHIVE) before the snapshot, which each environment from it unpacks.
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
        let repo = match &self.near {
            Some(_) => Vec::new(),
            None => self.shallow_repo(core, head_sha, merge_base)?,
        };
        let env = &self.environment;
        let command = env
            .setup
            .clone()
            .filter(|_| setup)
            .map(|c| match &self.near {
                Some(near) => format!(
                    "WHOOPER_STORE_COMMIT={}; export WHOOPER_STORE_COMMIT\n{c}",
                    near.commit
                ),
                None => c,
            });
        let request = CreateRequest {
            definition: EnvironmentDefinition {
                image: env.image.clone(),
                install: None,
                workdir: eevee::spec::SNAPSHOT_FOLDER.to_string(),
                resources: env.resources.clone(),
                lifetime_seconds: (self.limit + LIFETIME_MARGIN).as_secs(),
                network: env.setup_network.clone(),
                // The setup's secrets go only where its command runs.
                secrets: match command {
                    Some(_) => env.setup_secrets.clone(),
                    None => vec![],
                },
                services: None,
            },
            labels: self.labels("setup"),
            idempotency_key: match self.job {
                // A near miss's top-up has a key of its own, so a setup from the image after a
                // failed one never gets its environment back.
                Job::Review if self.near.is_some() => {
                    format!("{}-setup-near-{}", self.run_id, self.owner)
                }
                Job::Review | Job::Store => format!("{}-setup-{}", self.run_id, self.owner),
                Job::Swarm { ask, .. } | Job::Ask { ask } => format!(
                    "{}-swarm-{ask}-{}-setup{}-{}",
                    self.run_id,
                    std::process::id(),
                    if self.near.is_some() { "-near" } else { "" },
                    self.owner
                ),
            },
            from_snapshot: self.near.as_ref().map(|n| SnapshotId(n.snapshot.clone())),
        };
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        let since = Instant::now();
        let created =
            create_retrying(&self.provider, &request, "the setup", &stopped).map_err(|e| {
                if proc::stopping() {
                    proc::stopped()
                } else if Instant::now() >= deadline {
                    self.ended_by_time(deadline, "create the setup environment")
                } else {
                    call_failed(&self.name, "create the setup environment", e)
                }
            })?;
        add_environment(&self.run, &self.name, &created.0)?;
        note_seconds(&self.run, &self.name, "setup_create", since);
        self.note_ran("checkouts", "provider");
        let result = self.set_up(
            &created,
            &repo,
            head_sha,
            merge_base.unwrap_or(""),
            command,
            deadline,
            noted,
        );
        if let Some(snapshot) = &self.snapshot {
            keep_snapshot(
                &self.run,
                &self.name,
                snapshot,
                &self.path,
                (self.measured > 0).then_some(self.measured),
            )?;
        }
        // However the setup ended, its environment, with the setup's secrets, goes now, after the
        // repo's teardown command but for a stop, which leaves no time for it.
        if !proc::stopping() {
            self.teardown(&created);
        }
        self.delete(&created);
        result
    }

    /// Runs the environment file's teardown command in /workspace of environment id, which goes next,
    /// noting a failure without failing the review.
    fn teardown(&self, id: &EnvironmentId) {
        let Some(command) = &self.environment.teardown else {
            return;
        };
        let deadline = Instant::now() + TEARDOWN_LIMIT;
        // The sandbox's teardown goes without the agent's login, as the steps' commands there do.
        let mut argv = vec!["sh".into(), "-c".into(), command.clone()];
        if let Some(secret) = self.secret.as_ref().filter(|_| self.is_sandbox(id)) {
            argv.splice(0..0, ["env".to_string(), "-u".into(), secret.clone()]);
        }
        match self.exec(
            id,
            argv,
            deadline,
            "end the repo's teardown command",
            &mut |_, _| {},
        ) {
            Ok(0) => self.note_ran("teardown", "provider"),
            Ok(code) => eprintln!(
                "whooper-review: the repo's teardown command, in {}, exited {code} in environment {}",
                self.environment.path.display(),
                id.0
            ),
            Err(e) => eprintln!(
                "whooper-review: the repo's teardown command, in {}, didn't end in environment {}: {}",
                self.environment.path.display(),
                id.0,
                e.message.trim_start_matches("whooper-review: ")
            ),
        }
    }

    /// Deletes environment id, and its record in run.json once the delete succeeded; a failed delete
    /// is noted, and stays recorded for whooper clean.
    fn delete(&self, id: &EnvironmentId) {
        match self.provider.delete(id) {
            Ok(()) => {
                let _ = remove_environment(&self.run, &self.name, &id.0);
            }
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::NotFound => {
                let _ = remove_environment(&self.run, &self.name, &id.0);
            }
            Err(e) => eprintln!(
                "whooper-review: provider {} couldn't delete environment {}, which run.json keeps for whooper clean: {e}",
                self.name, id.0
            ),
        }
    }

    /// The steps of prepare in the setup environment id: put the repository, check it out, read the
    /// image's PATH, run command, if any, giving noted the lines it says (run_setup), check that no
    /// secret is left under /workspace, and snapshot.
    #[allow(clippy::too_many_arguments)]
    fn set_up(
        &mut self,
        id: &EnvironmentId,
        repo: &[u8],
        head_sha: &str,
        merge_base: &str,
        command: Option<String>,
        deadline: Instant,
        noted: &dyn Fn(&str),
    ) -> Result<String> {
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        let since = Instant::now();
        match self.near.as_ref().map(|n| n.pack.clone()) {
            Some(pack) => self.check_out_near(id, &pack, head_sha, merge_base, deadline)?,
            None => {
                // One put carries at most 64 MiB, and a repository's tar may be larger, as example-org/example-monorepo's
                // (109 MB), so it goes in parts, one after another, which the checkouts join and unpack.
                for (n, part) in repo.chunks(put_part()).enumerate() {
                    self.provider
                        .put_within(
                            id,
                            PARTS_AT,
                            &part_tar(n, part)?,
                            deadline.saturating_duration_since(Instant::now()),
                            &stopped,
                        )
                        .map_err(|e| self.ended(e, deadline, "put the repository"))?;
                }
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
                    "check out the head and the merge base",
                    &mut |_, data| printed.extend_from_slice(data),
                )?;
                if code != 0 {
                    return Err(Exit::new(
                        1,
                        format!(
                            "whooper-review: the checkouts in the setup environment failed, exiting {code}: {}; the image needs git and tar",
                            String::from_utf8_lossy(&printed).trim()
                        ),
                    ));
                }
            }
        }
        note_seconds(&self.run, &self.name, "setup_checkouts", since);
        let mut path = Vec::new();
        self.exec(
            id,
            vec!["sh".into(), "-c".into(), "printf %s \"$PATH\"".into()],
            deadline,
            "read the image's PATH",
            &mut |stream, data| {
                if stream == Stream::Stdout {
                    path.extend_from_slice(data)
                }
            },
        )?;
        self.path = String::from_utf8_lossy(&path).into_owned();
        let mut shown = String::new();
        let mut minted = None;
        if let Some(command) = command {
            let made = Minted(self.mint());
            let started = Instant::now();
            shown = self.run_setup(id, command, &made, deadline, noted)?;
            if let Some(near) = &mut self.near {
                near.took = started.elapsed();
            }
            minted = Some(made);
            self.note_ran("setup", "provider");
            note_seconds(&self.run, &self.name, "setup_command", started);
        }
        let since = Instant::now();
        // The archived folders become archives, the store's at its build and a near miss's again,
        // before the check for the setup's secrets, which then reads them in the tars, as grep -r
        // follows no link into memory.
        if matches!(self.job, Job::Store) && self.prune && !self.archive.is_empty() {
            let mut argv = vec!["sh".into(), "-c".into(), STORE_PRUNE.into(), "sh".into()];
            argv.extend(self.archive.iter().cloned());
            let mut printed = Vec::new();
            self.exec(
                id,
                argv,
                deadline,
                "prune the store's folders",
                &mut |_, data| printed.extend_from_slice(data),
            )?;
            eprintln!("setup: {}", String::from_utf8_lossy(&printed).trim());
        }
        let archiving = match (&self.job, &self.near) {
            (Job::Store, _) if !self.archive.is_empty() => {
                let mut argv = vec!["sh".into(), "-c".into(), STORE_ARCHIVE.into(), "sh".into()];
                argv.extend(self.archive.iter().cloned());
                Some((argv, "archive the store's folders"))
            }
            (_, Some(_)) => Some((
                vec!["sh".into(), "-c".into(), STORE_REARCHIVE.into()],
                "archive the topped-up folders again",
            )),
            _ => None,
        };
        if let Some((argv, doing)) = archiving {
            let mut printed = Vec::new();
            let code = self.exec(id, argv, deadline, doing, &mut |_, data| {
                printed.extend_from_slice(data)
            })?;
            if code != 0 {
                crate::fail!(
                    "whooper-review: couldn't {doing}, exiting {code}: {}",
                    String::from_utf8_lossy(&printed).trim()
                )
            }
        }
        if let Some(minted) = &minted {
            self.check_secrets(id, minted, deadline)?;
        }
        note_seconds(&self.run, &self.name, "setup_archive_and_check", since);
        let since = Instant::now();
        // A store's size, and that of the snapshot an ask or a swarm agent keeps for the run's later
        // asks, count against [review] store_budget_gb (stores::evict); a review's own goes as it
        // ends.
        if !matches!(self.job, Job::Review) {
            let mut out = Vec::new();
            self.exec(
                id,
                vec!["du".into(), "-sk".into(), ".".into()],
                deadline,
                "measure /workspace",
                &mut |stream, data| {
                    if stream == Stream::Stdout {
                        out.extend_from_slice(data)
                    }
                },
            )?;
            self.measured = String::from_utf8_lossy(&out)
                .split_whitespace()
                .next()
                .and_then(|k| k.parse::<u64>().ok())
                .unwrap_or_default()
                * 1024;
        }
        let snapshot = match self.provider.snapshot(id) {
            // A provider out of room for snapshots: Whooper's least recently used that nothing
            // uses go, and the snapshot is tried once more.
            Err(e) if e.kind == eevee_sandbox::error::ErrorKind::Quota => {
                eprintln!(
                    "whooper-review: provider {} has no room for the setup's snapshot ({e}), so Whooper deletes its least recently used snapshots that nothing uses and tries once more",
                    self.name
                );
                let needed = match self.measured {
                    0 => None,
                    n => Some(n),
                };
                for line in crate::stores::make_room(&self.state, &self.name, needed, &self.run) {
                    eprintln!("whooper-review: {line}");
                }
                self.provider.snapshot(id)
            }
            other => other,
        }
        .map_err(|e| call_failed(&self.name, "snapshot the setup environment", e))?;
        note_seconds(&self.run, &self.name, "setup_snapshot", since);
        self.snapshot = Some(snapshot);
        Ok(match shown.is_empty() {
            true => "the environment's setup printed nothing".into(),
            false => shown,
        })
    }

    /// A near miss's checkouts in its setup environment id, made from the store's snapshot: puts
    /// pack in parts at STORE_PARTS_AT and runs STORE_CHECKOUT, which also unpacks the store's
    /// archives.
    fn check_out_near(
        &self,
        id: &EnvironmentId,
        pack: &[u8],
        head_sha: &str,
        merge_base: &str,
        deadline: Instant,
    ) -> Result<()> {
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        for (n, part) in pack.chunks(put_part()).enumerate() {
            self.provider
                .put_within(
                    id,
                    STORE_PARTS_AT,
                    &part_tar(n, part)?,
                    deadline.saturating_duration_since(Instant::now()),
                    &stopped,
                )
                .map_err(|e| self.ended(e, deadline, "put the store checkout's pack"))?;
        }
        let parts = STORE_PARTS_AT.trim_start_matches("/workspace/");
        let mut printed = Vec::new();
        let code = self.exec(
            id,
            vec![
                "sh".into(),
                "-c".into(),
                STORE_CHECKOUT.into(),
                "sh".into(),
                match pack.is_empty() {
                    true => String::new(),
                    false => parts.to_string(),
                },
                head_sha.into(),
                merge_base.into(),
            ],
            deadline.min(Instant::now() + CHECKOUT_LIMIT),
            "check out the head and the merge base over the store",
            &mut |_, data| printed.extend_from_slice(data),
        )?;
        if code != 0 {
            crate::fail!(
                "whooper-review: the checkouts over the store in the setup environment failed, exiting {code}: {}",
                String::from_utf8_lossy(&printed).trim()
            )
        }
        Ok(())
    }

    /// Runs the repo's setup command in /workspace of environment id until deadline, less what
    /// reading its output back takes (SETUP_RUN), and writes what it printed, each setup secret's
    /// value replaced, to the run directory's setup.log, as a setup script's log is on this Mac, and
    /// gives noted each newest line SETUP_RUN says as it runs. Returns the start of its standard
    /// output, for the prompt.
    fn run_setup(
        &self,
        id: &EnvironmentId,
        command: String,
        minted: &Minted,
        deadline: Instant,
        noted: &dyn Fn(&str),
    ) -> Result<String> {
        let doing = "end the repo's setup command";
        let left = deadline.saturating_duration_since(Instant::now());
        if left <= SETUP_RESERVE {
            return Err(self.ended_by_time(deadline, doing));
        }
        let seconds = (left - SETUP_RESERVE).as_secs().max(1);
        let mut argv: Vec<String> = vec![
            "perl".into(),
            "-e".into(),
            SETUP_RUN.into(),
            "--".into(),
            seconds.to_string(),
            command,
        ];
        argv.extend(self.environment.setup_secrets.iter().cloned());
        // stderr goes through by whole lines, SETUP_RUN's own to noted, the rest to err.
        let (mut out, mut err, mut partial) = (Vec::new(), Vec::new(), Vec::new());
        let code = self.exec_input(
            id,
            argv,
            &minted.input(),
            deadline,
            doing,
            &mut |stream, data| match stream {
                Stream::Stdout => out.extend_from_slice(data),
                _ => {
                    partial.extend_from_slice(data);
                    while let Some(end) = partial.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = partial.drain(..=end).collect();
                        match line.strip_prefix(SETUP_LINE) {
                            Some(said) => {
                                noted(&minted.hide(String::from_utf8_lossy(said).trim_end()))
                            }
                            None => err.extend_from_slice(&line),
                        }
                    }
                }
            },
        )?;
        err.extend_from_slice(&partial);
        // SETUP_RUN replaced them already; this keeps them out should it have missed one.
        let (out, err) = (
            minted.hide(&String::from_utf8_lossy(&out)),
            minted.hide(&String::from_utf8_lossy(&err)),
        );
        let log = match out.is_empty() {
            true => err.clone(),
            false => format!(
                "--- stdout ---\n{}\n--- stderr ---\n{err}",
                out.trim_end_matches('\n')
            ),
        };
        fs::write(self.run.join(self.setup_log()), &log)?;
        if code == 124 && Instant::now() + SETUP_RESERVE >= deadline {
            return Err(self.ended_by_time(deadline, doing));
        }
        if code != 0 {
            return Err(Exit::new(
                1,
                format!(
                    "whooper-review: the repo's setup command, in {}, exited {code} in the setup environment",
                    self.environment.path.display()
                ),
            ));
        }
        let mut end = out.len().min(SETUP_SHOWN);
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        Ok(out[..end].trim().to_string())
    }

    /// Fails when a file under /workspace of the setup environment id holds a setup secret's value,
    /// which the snapshot would give every review environment, naming the file and the secret, never
    /// its value.
    fn check_secrets(&self, id: &EnvironmentId, minted: &Minted, deadline: Instant) -> Result<()> {
        if self.environment.setup_secrets.is_empty() && minted.0.is_empty() {
            return Ok(());
        }
        let mut argv: Vec<String> =
            vec!["sh".into(), "-c".into(), SECRETS_LEFT.into(), "sh".into()];
        argv.extend(self.environment.setup_secrets.iter().cloned());
        let mut out = Vec::new();
        self.exec_input(
            id,
            argv,
            &minted.input(),
            deadline,
            "look for setup secrets left in /workspace",
            &mut |stream, data| {
                if stream == Stream::Stdout {
                    out.extend_from_slice(data)
                }
            },
        )?;
        let found: Vec<String> = String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| {
                let (name, file) = line.split_once('\t')?;
                Some(format!("{file} holds the value of {name}"))
            })
            .collect();
        if found.is_empty() {
            return Ok(());
        }
        Err(Exit::new(
            1,
            format!(
                "whooper-review: the repo's setup command, in {}, left a setup secret's value in /workspace, which the snapshot would give the review's agent: {}; have the setup keep secrets outside /workspace, such as in a file under /tmp or in its own environment variables",
                self.environment.path.display(),
                fsx::listed(&found, 5)
            ),
        ))
    }

    /// The environment file's minted setup secrets, each the output of its command on this Mac,
    /// trimmed (mint). One whose command fails is left out, which the review's log says, with how to
    /// mend it, so the setup runs without it, as it would without a provider's secret.
    fn mint(&self) -> Vec<(String, String)> {
        let mut minted = Vec::new();
        for secret in &self.environment.minted_secrets {
            match mint(&secret.command) {
                Ok(value) => minted.push((secret.name.clone(), value)),
                Err(why) => eprintln!(
                    "whooper-review: couldn't mint setup secret {} with {}: {why}, so the setup runs without it; {}",
                    secret.name,
                    secret.command[0],
                    match &secret.fix {
                        Some(fix) => fix.clone(),
                        None => format!(
                            "check that the command, in setup_secrets of {}, works on this Mac",
                            self.environment.path.display()
                        ),
                    }
                ),
            }
        }
        minted
    }

    /// exec, with input on argv's input, which closes after it: none, as exec, when input is empty.
    fn exec_input(
        &self,
        id: &EnvironmentId,
        argv: Vec<String>,
        input: &[u8],
        deadline: Instant,
        doing: &str,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> Result<i32> {
        if input.is_empty() {
            return self.exec(id, argv, deadline, doing, output);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(self.ended_by_time(deadline, doing));
        }
        let request = ExecRequest {
            argv,
            cwd: Some(eevee::spec::SNAPSHOT_FOLDER.into()),
            env: BTreeMap::new(),
            timeout_seconds: left.as_secs().max(1),
            stdin: true,
        };
        let stopped = || proc::stopping() || Instant::now() >= deadline;
        let running = self
            .provider
            .start_within(id, &request, left, &stopped)
            .map_err(|e| self.ended(e, deadline, doing))?;
        let ended = AtomicBool::new(false);
        let code = std::thread::scope(|scope| {
            // Provider::exec's cancel, for a command whose input this writes.
            scope.spawn(|| {
                while !ended.load(Ordering::SeqCst) {
                    if stopped() {
                        let _ = running.cancel();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            let written = running.write_stdin(input, true, &stopped);
            if written.is_err() {
                let _ = running.cancel();
            }
            while let Some((stream, data)) = running.next() {
                output(stream, &data);
            }
            let code = running.ended();
            ended.store(true, Ordering::SeqCst);
            written.and(code)
        });
        code.map_err(|e| self.ended(e, deadline, doing))
    }

    /// Runs argv, which is doing what, in /workspace of environment id until deadline, a stop ending
    /// it at once.
    fn exec(
        &self,
        id: &EnvironmentId,
        argv: Vec<String>,
        deadline: Instant,
        doing: &str,
        output: &mut dyn FnMut(Stream, &[u8]),
    ) -> Result<i32> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(self.ended_by_time(deadline, doing));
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
            .map_err(|e| self.ended(e, deadline, doing))
    }

    /// The error of a provider call that failed while doing what, before deadline: a stop, the
    /// time limit, or the provider's own.
    fn ended(&self, e: eevee_sandbox::error::Error, deadline: Instant, doing: &str) -> Exit {
        if proc::stopping() {
            proc::stopped()
        } else if Instant::now() >= deadline
            || e.kind == eevee_sandbox::error::ErrorKind::CommandTimeout
        {
            self.ended_by_time(deadline, doing)
        } else {
            call_failed(&self.name, &format!("{doing} in the setup environment"), e)
        }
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
                Job::Review | Job::Store => format!(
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
    /// the clone core in the review's work folder.
    fn shallow_repo(
        &self,
        core: &Path,
        head_sha: &str,
        merge_base: Option<&str>,
    ) -> Result<Vec<u8>> {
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
        let source = format!("file://{}", core.display());
        let head_ref = format!("{head_sha}:refs/heads/whooper-head");
        let base_ref = merge_base.map(|b| format!("{b}:refs/heads/whooper-base"));
        let mut fetch = vec![
            "-C",
            &repo_text,
            "-c",
            "protocol.version=2",
            "fetch",
            "--quiet",
            "--no-tags",
            "--depth=1",
            &source,
            &head_ref,
        ];
        fetch.extend(base_ref.as_deref());
        git(&fetch)?;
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
        step.carry = Some(carry);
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
            image: self.environment.image.clone(),
            resources: self.environment.resources.clone(),
            labels: self.labels(phase),
            snapshot: self.snapshot.as_ref().map(|s| s.0.clone()),
            staging: self.staging.join("whooper"),
            env,
            hosts: self.environment.review_hosts.clone(),
            start: self.environment.start.clone(),
            run: run.to_path_buf(),
            record: self.run.clone(),
            skills: skills.to_vec(),
            seen: Mutex::new(Vec::new()),
            carry: None,
            checkout: self.checkout.clone(),
            sandbox: match kind {
                StepKind::Review => self.sandbox(),
                StepKind::Swarm | StepKind::Ask => None,
            },
        }
    }

    /// The variable that runs a step of the review that runs the PR's code in an environment of its
    /// own from the snapshot (src/review/env_step.rs), as its name and value.
    pub fn step_variable(&self, head: &Path, base: &Path) -> (String, String) {
        let place = crate::review::env_step::StepPlace {
            provider: self.name.clone(),
            image: self.environment.image.clone(),
            resources: self.environment.resources.clone(),
            snapshot: self
                .snapshot
                .as_ref()
                .map(|s| s.0.clone())
                .unwrap_or_default(),
            owner: self.owner.clone(),
            run_id: self.run_id.clone(),
            record: self.run.clone(),
            hosts: self.environment.review_hosts.clone(),
            start: self.environment.start.clone(),
            teardown: self.environment.teardown.clone(),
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
    /// too, which deletes the snapshot as well.
    pub fn end(mut self) {
        // A sandbox asked for early that nothing used, and those being deleted, end first, so
        // none is created after the list below.
        if let Some(early) = self.early.take() {
            self.discard_early(early);
        }
        for discard in std::mem::take(&mut self.discards) {
            let _ = discard.join();
        }
        // The review's sandbox gets the repo's teardown command first, as each environment the
        // review made for a step did, but for a stop.
        if let Some(id) = self.sandbox()
            && !proc::stopping()
        {
            self.teardown(&EnvironmentId(id));
        }
        if let Some(held) = self.held.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = held.cancel();
        }
        self.ended.store(true, Ordering::SeqCst);
        match self.provider.list(&run_labels(&self.owner, &self.run_id)) {
            Ok(left) => {
                for listed in left {
                    self.delete(&listed.id);
                }
            }
            Err(e) => eprintln!(
                "whooper-review: provider {} couldn't list the review's environments: {e}",
                self.name
            ),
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
        match self.provider.list(&labels) {
            Ok(left) => {
                for listed in left {
                    self.delete(&listed.id);
                }
            }
            Err(e) => eprintln!(
                "whooper-ask: provider {} couldn't list the ask's environments: {e}",
                self.name
            ),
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
/// from it, in Unix seconds, which [review] store_budget_gb's eviction reads (stores::evict).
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

    /// The commands run before the agent, in the head's checkout, where it starts: the reply check's
    /// overview start. eevee stops what a before command leaves running, so the repo's start command
    /// is a service (services). The test provider's / is a folder on the machine that runs the tests,
    /// so paths go relative to the head's checkout: an absolute one could name that machine's own
    /// folder, as /workspace does where the tests run in a review's environment.
    pub fn before(&self) -> Vec<String> {
        let mut before = Vec::new();
        if let Some(c) = self.checkout.as_ref().filter(|_| self.sandbox.is_none()) {
            before.push(store_checkout(&format!("..{STORE_PACK_AT}"), c, false));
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

    /// The commands eevee runs before each save of a conversation's session, in the head's checkout:
    /// AFTER_ASK, which writes its patches.
    pub fn after(&self) -> Vec<String> {
        self.carry.iter().map(|_| AFTER_ASK.to_string()).collect()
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

/// The command that runs STORE_CHECKOUT for checkout in /workspace, from the head's checkout, where
/// before commands start, with the pack, if any, at pack_at, relative to /workspace, and the merge
/// base in memory, as no snapshot is taken of the environment; then, with note, as the review's
/// sandbox opens, NOTE_UNTRACKED, in the same command, which saves a command's round trip.
pub fn store_checkout(pack_at: &str, checkout: &StoreCheckout, note: bool) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let [pack, head, base] = checkout.args(pack_at);
    let note = match note {
        true => format!("\n{}", crate::review::env_step::NOTE_UNTRACKED),
        false => String::new(),
    };
    format!(
        "cd .. || exit 1\nset -- {} {} {} memory\n{STORE_CHECKOUT}{note}",
        quote(&pack),
        quote(&head),
        quote(&base)
    )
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

/// The network of an environment that reaches hosts alone.
pub fn network(hosts: &[String]) -> Network {
    match hosts.is_empty() {
        true => Network::Off,
        false => Network::Allow {
            hosts: hosts.to_vec(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs script with args in dir, with WHOOPER_SHM at shm, failing the test when it fails;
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
            .env("WHOOPER_SHM", shm)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_checkout_from_a_store_puts_the_merge_base_in_memory_and_notes_what_git_doesnt_track() {
        let dir = tempfile::tempdir().unwrap();
        let shm = tempfile::tempdir().unwrap();
        let (work, shm) = (dir.path(), shm.path());
        // The store's commit, then the merge base's, then the head's, in a repository at head
        // checked out at the store's, with a dependency folder git doesn't track.
        let commit = "git -c user.name=t -c user.email=t@t commit -qm";
        let revs = run_sh(
            work,
            shm,
            &format!(
                "git init -q head && cd head && echo store > a && git add a && {commit} store && \
                 echo base > a && {commit} base -a && echo head > a && {commit} head -a && \
                 git rev-parse HEAD HEAD~1 && git checkout -q HEAD~2 && \
                 mkdir node_modules && echo pad > node_modules/p"
            ),
            &[],
        );
        let (head, base_commit) = revs.split_once('\n').unwrap();
        let (head, base_commit) = (head.to_string(), base_commit.to_string());
        let script = store_checkout(
            "none",
            &StoreCheckout::Checkout {
                pack: PathBuf::from("none"),
                head: head.clone(),
                base: base_commit.clone(),
            },
            true,
        );
        run_sh(&work.join("head"), shm, &script, &[]);
        // The head in place, the merge base a worktree named base in memory, linked from base.
        assert_eq!(fs::read_to_string(work.join("head/a")).unwrap(), "head\n");
        let link = fs::read_link(work.join("base")).unwrap();
        assert!(link.starts_with(shm) && link.ends_with("base"), "{link:?}");
        assert_eq!(fs::read_to_string(work.join("base/a")).unwrap(), "base\n");
        assert!(work.join("head/.git/worktrees/base").is_dir());
        assert_eq!(
            run_sh(work, shm, "git -C head config core.checkStat", &[]),
            "minimal"
        );
        // Noted with the checkout: the dependency folder, and no change to tracked files.
        let untracked = fs::read_to_string(work.join(".whooper-steps/untracked-head")).unwrap();
        assert_eq!(untracked, "node_modules/\n");
        assert!(work.join(".whooper-steps/untracked-base").is_file());
        // Every user reads the merge base in memory, and a step's copy of it, made through the
        // link, holds its commit.
        let mode = fs::metadata(link.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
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
    fn a_whole_part_and_its_tar_fit_one_puts_64_mib() {
        let tar = part_tar(0, &vec![0; PUT_PART]).unwrap();
        assert!(tar.len() <= 64 * 1024 * 1024, "{}", tar.len());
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
