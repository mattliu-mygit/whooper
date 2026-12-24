//! Reviews on a provider (src/review/env_place.rs): eevee's config names a provider for
//! `[whooper] review`, and the repo's environment file says how to make its environments. Whooper
//! prepares one setup environment (the checkouts and the repo's setup command, with the setup's
//! secrets), snapshots /workspace, deletes it, and runs each agent step in an environment of its own
//! from that snapshot, after the repo's start command, reading GitHub through a bridge to its broker.
//!
//! The provider is whooper-fake-provider, which runs each environment as a folder on this Mac, under
//! $FAKE_PROVIDER_ROOT, and records every message in provider.log. Its commands see this Mac's paths,
//! so a stand-in finds the environment's /workspace at $FAKE_PROVIDER_ROOT/workspace. PATH holds only
//! the stand-ins, /usr/bin:/bin, and /sbin, where macOS keeps the sha256sum eevee's session save
//! runs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use eevee_os::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";

/// The value of the setup's own secret, which only the setup environment may hold.
const SETUP_SECRET: &str = "setup-only-5ecret-9417";

/// The value of Claude's login secret, which the review's environments hold.
pub(crate) const CLAUDE_SECRET: &str = "claude-login-5ecret-2203";

/// The Devin login the fake provider holds.
const DEVIN_SECRET: &str = "devin_api_key = \"devin-5ecret-1\"\n";

/// A stand-in `devin acp`, in Perl, for sessions on the fake provider: it answers initialize,
/// session/new (session s1, in smart mode, offering bypass), session/load, and the mode it is set to,
/// which goes in <fakes>/devin-modes. Each prompt's text goes in <fakes>/asks/<k>.prompt, each
/// start's arguments and folder in <fakes>/devin-starts, and its EEVEE_CHAT_AGENT in
/// <fakes>/devin-markers.
///
/// With <fakes>/swarm-ask there, a prompt is a swarm agent's: it keeps where it runs, the prompt, and
/// what /workspace holds in <fakes>/swarm/<pid>/, runs that file as sh in a child, and answers
/// "Nothing broke." once the child exits. Else it answers with what it found: how many turns its
/// session store held (Devin's, which eevee carries across a pause), how many agents started so far,
/// the session it loaded, if any, a.txt in the folder it runs in, and whether new.txt is there. A
/// prompt with EDIT appends a line to a.txt and adds new.txt; with NESTED, it leaves a git repository
/// with no commit in nested/; with BIG, 36 MB of random bytes in big.bin; with WAIT, it waits 8
/// seconds first, with SLOW 2, with PAUSE<n> n; with SLEEP, it starts a sleeper whose pid goes in <fakes>/asleep.pid;
/// the first prompt with DROP gets Devin's retryable "Connection error" instead, as when Devin gave
/// up reaching the model, and leaves <fakes>/dropped.
/// A session/cancel stops a child that still runs and ends the turn cancelled.
const DEVIN_ACP: &str = r#"use strict;
use JSON::PP;
use IO::Select;
use POSIX ':sys_wait_h';
$| = 1;
my $json = JSON::PP->new->canonical;
(my $fakes = $0) =~ s{/[^/]*$}{};
my $root = defined $ENV{FAKE_PROVIDER_ROOT} ? $ENV{FAKE_PROVIDER_ROOT} : '';
my $store = "$root$ENV{HOME}/.local/share/devin/cli";
system('mkdir', '-p', $store, "$fakes/asks");
open(my $starts, '>>', "$fakes/devin-starts"); print $starts join(' ', @ARGV) . " in " . `pwd -P`; close $starts;
open(my $markers, '>>', "$fakes/devin-markers"); print $markers ($ENV{EEVEE_CHAT_AGENT} // '') . "\n"; close $markers;
my $started = `wc -l < "$fakes/devin-starts"`; $started =~ s/\s//g;
my ($loaded, $child, $waiting, $answer) = ('none', 0, undef, '');
my $modes = {currentModeId => 'smart', availableModes => [map { {id => $_, name => $_} } qw(smart bypass)]};
sub out { my ($m) = @_; $m->{jsonrpc} = '2.0'; print $json->encode($m) . "\n"; }
sub chunk { out({method => 'session/update', params => {sessionId => 's1', update => {sessionUpdate => 'agent_message_chunk', content => {type => 'text', text => $_[0]}}}}); }
sub slurp { open(my $f, '<', $_[0]) or return ''; local $/; my $t = <$f>; return $t; }
sub spawn { my $pid = fork; if (!$pid) { exec 'sh', '-c', $_[0]; } return $pid; }
sub answer {
  my ($m) = @_;
  my $text = $m->{params}{prompt}[-1]{text};
  my $k = 1; $k++ while -e "$fakes/asks/$k.prompt";
  open(my $p, '>', "$fakes/asks/$k.prompt"); print $p $text; close $p;
  if (-e "$fakes/swarm-ask") {
    my $d = "$fakes/swarm/$$"; system('mkdir', '-p', $d);
    system("pwd -P > '$d/cwd'; ls '$root/workspace' > '$d/workspace'");
    open(my $f, '>', "$d/prompt"); print $f $text; close $f;
    ($child, $waiting, $answer) = (spawn(slurp("$fakes/swarm-ask")), $m->{id}, 'Nothing broke.');
    return;
  }
  if ($text =~ /DROP/ && !-e "$fakes/dropped") {
    open(my $d, '>', "$fakes/dropped"); close $d;
    out({id => $m->{id}, error => {code => -32010, message => 'Connection error, send a message to continue retrying', data => {'cognition.ai/retryable' => JSON::PP::true}}});
    return;
  }
  my $turns = () = slurp("$store/sessions.db") =~ /\n/g;
  open(my $db, '>>', "$store/sessions.db"); print $db "turn\n"; close $db;
  if ($text =~ /SLEEP/) {
    ($child, $waiting, $answer) = (spawn('exec sleep 600'), $m->{id}, 'slept');
    open(my $f, '>', "$fakes/asleep.pid"); print $f "$child\n"; close $f;
    return;
  }
  sleep 2 if $text =~ /SLOW/;
  sleep 8 if $text =~ /WAIT/;
  sleep $1 if $text =~ /PAUSE(\d+)/;
  if ($text =~ /EDIT/) { open(my $a, '>>', 'a.txt'); print $a "edited\n"; close $a; open(my $n, '>', 'new.txt'); print $n "new\n"; close $n; }
  system('mkdir -p nested && git -C nested init -q') if $text =~ /NESTED/;
  system('head -c 36000000 /dev/urandom > big.bin') if $text =~ /BIG/;
  (my $a = slurp('a.txt')) =~ s/\n/ /g; $a =~ s/ +$//;
  my $new = -e 'new.txt' ? 'yes' : 'no';
  chunk("turns $turns, agent $started, loaded $loaded, a.txt $a, new.txt $new");
  out({id => $m->{id}, result => {stopReason => 'end_turn'}});
}
my $select = IO::Select->new(\*STDIN);
my $buffer = '';
while (1) {
  if ($child && waitpid($child, WNOHANG) == $child) {
    $child = 0;
    chunk($answer);
    out({id => $waiting, result => {stopReason => 'end_turn'}});
    $waiting = undef;
  }
  next unless $select->can_read(0.1);
  my $read = sysread(STDIN, $buffer, 65536, length $buffer);
  last unless $read;
  while ($buffer =~ s/^([^\n]*)\n//) {
    my $m = eval { $json->decode($1) } or next;
    my $method = defined $m->{method} ? $m->{method} : '';
    if ($method eq 'initialize') {
      out({id => $m->{id}, result => {protocolVersion => 1, agentCapabilities => {loadSession => JSON::PP::true}, authMethods => [], agentInfo => {name => 'devin', version => '3000.11.234'}}});
    } elsif ($method eq 'session/new') {
      out({id => $m->{id}, result => {sessionId => 's1', modes => $modes}});
    } elsif ($method eq 'session/load') {
      $loaded = $m->{params}{sessionId};
      out({id => $m->{id}, result => {modes => $modes}});
    } elsif ($method eq 'session/set_mode') {
      open(my $f, '>>', "$fakes/devin-modes"); print $f "$m->{params}{modeId}\n"; close $f;
      out({id => $m->{id}, result => {}});
    } elsif ($method eq 'session/prompt') {
      answer($m);
    } elsif ($method eq 'session/cancel') {
      if ($child) { kill 'KILL', $child; waitpid($child, 0); $child = 0; }
      out({id => $waiting, result => {stopReason => 'cancelled'}}) if defined $waiting;
      $waiting = undef;
    } elsif (defined $m->{id} && $method ne '') {
      out({id => $m->{id}, result => {}});
    }
  }
}
kill 'KILL', $child if $child;
"#;

/// Installs DEVIN_ACP as `devin`, with the stand-ins of the user switch (switch_stand_ins).
pub(crate) fn devin_acp(w: &Whooper) {
    fs::write(w.fakes.join("devin-acp.pl"), DEVIN_ACP).unwrap();
    w.fake("devin", "exec perl \"${0%/*}/devin-acp.pl\" \"$@\"");
    switch_stand_ins(w);
}

/// Stand-ins of what readies a user of its own in an environment, a session's agent's or the
/// steps' in the review's sandbox, which the fake provider, running commands as this test's user,
/// can't do, as eevee's own tests have them: `id` says root, or the user `setpriv` switched to;
/// `setpriv` logs its arguments to setpriv.log in the test's folder, a line per call, and runs its
/// command as that user, giving a check (`sh -c <check> sh <id> <pid>`) pid 0, which no process
/// has, and no files to try, as the real switch keeps that user out of root's; `chown` gives
/// nothing, but logs each folder it is given with its new owner (`10001:10001 /abs/folder`) to
/// chown.log in the test's folder, which a stand-in agent reads to act as its user would there
/// (agent_may_write).
pub(crate) fn switch_stand_ins(w: &Whooper) {
    w.fake(
        "id",
        "case \"$1\" in -u|-g|-G) echo \"${STANDIN_UID:-0}\" ;; *) exit 1 ;; esac",
    );
    w.fake(
        "setpriv",
        &format!(
            "{{ printf '%s' \"$*\" | tr '\\n' ' '; echo; }} >> '{}'
for arg; do
  shift
  case $arg in --reuid=*) STANDIN_UID=${{arg#--reuid=}}; export STANDIN_UID ;; --) break ;; esac
done
if [ $# -eq 6 ] && [ \"$1 $2 $4\" = 'sh -c sh' ]; then set -- \"$1\" \"$2\" \"$3\" sh \"$5\" 0; exec \"$@\" </dev/null; fi
exec \"$@\"",
            w.root().join("setpriv.log").display()
        ),
    );
    w.fake(
        "chown",
        &format!(
            "for a; do case \"$a\" in -*) ;; *:*) who=$a ;; *) [ -d \"$a\" ] && [ ! -L \"$a\" ] && echo \"$who $(cd \"$a\" && pwd -P)\" >> '{}' ;; esac; done
exit 0",
            w.root().join("chown.log").display()
        ),
    );
}

/// A shell function for a stand-in agent, `agent_may_write <folder>`: true unless it runs as a
/// user of its own (STANDIN_UID, which the stand-in `setpriv` sets) that `chown` never gave
/// folder, as Linux refuses that user a folder root owns; it then says so as Linux would.
pub(crate) fn agent_may_write(w: &Whooper) -> String {
    format!(
        r#"agent_may_write() {{
  [ -z "$STANDIN_UID" ] && return 0
  at=$(cd "$1" && pwd -P)
  grep -qxF "$STANDIN_UID:$STANDIN_UID $at" '{}' 2>/dev/null && return 0
  echo "touch: cannot touch '$1/findings.json': Permission denied" >&2
  return 1
}}"#,
        w.root().join("chown.log").display()
    )
}

/// Stops the hosts commands started for the chats of run's state, `whooper chat-host`, whose chats
/// on the provider save their sessions and delete their environments as it stops, and waits for
/// them to end.
pub(crate) fn stop_hosts(run: &Path) {
    let state = run.parent().and_then(Path::parent).unwrap();
    for pid in chat_hosts(state) {
        if alive(pid) {
            unsafe { libc::kill(pid, libc::SIGTERM) };
            assert!(ends_within(pid, 30), "host {pid} ended");
        }
    }
}

/// The processes of `whooper chat-host` that run for state.
pub(crate) fn chat_hosts(state: &Path) -> Vec<i32> {
    fs::read_dir(state.join("chat-hosts"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

/// A Whooper whose reviews run on the fake provider, with PR 12 to review.
pub(crate) struct OnProvider {
    pub(crate) w: Whooper,
    pub(crate) item: PathBuf,
}

impl OnProvider {
    /// Whooper with eevee's config naming the fake provider for reviews and, unless environment is
    /// None, the repo's environment file holding it.
    pub(crate) fn new(environment: Option<Value>) -> OnProvider {
        OnProvider::of(&[("a.txt", "1\n")], &[("a.txt", "2\n")], environment)
    }

    /// new, with PR 12 changing base's files to head's.
    pub(crate) fn of(
        base: &[(&str, &str)],
        head: &[(&str, &str)],
        environment: Option<Value>,
    ) -> OnProvider {
        OnProvider::on(Whooper::new(), base, head, environment)
    }

    /// of, with w, whose origin folder may already hold files for the base commit.
    pub(crate) fn on(
        w: Whooper,
        base: &[(&str, &str)],
        head: &[(&str, &str)],
        environment: Option<Value>,
    ) -> OnProvider {
        let (item, _) = w.pull_request(base, head);
        switch_stand_ins(&w);
        fs::write(
            w.root().join("eevee.toml"),
            format!(
                "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n\n[stores]\nbuild = \"fake\"\nremote = \"file://{}/origin\"\n",
                env!("CARGO_BIN_EXE_whooper-fake-provider"),
                w.root().display()
            ),
        )
        .unwrap();
        if let Some(environment) = environment {
            write_environment(&w, &environment);
        }
        OnProvider { w, item }
    }

    pub(crate) fn command(&self) -> std::process::Command {
        let root = self.w.root();
        let mut command = self.w.command(&["review", self.item.to_str().unwrap()]);
        command
            .env(
                "PATH",
                format!(
                    "{}:{}:/usr/bin:/bin:/sbin",
                    self.w.fakes.display(),
                    git_alone().display()
                ),
            )
            // The test provider's commands get this environment, and a review's image sets these,
            // which a test of where the setup left the caches would read.
            .env_remove("GOMODCACHE")
            .env_remove("npm_config_cache")
            .env("EEVEE_CONFIG", root.join("eevee.toml"))
            .env("FAKE_PROVIDER_STATE", root.join("provider"))
            .env("FAKE_PROVIDER_LOG", root.join("provider.log"))
            .env("FAKE_PROVIDER_SNAPSHOT_QUOTA", root.join("snapshot-quota"))
            .env(
                "FAKE_PROVIDER_SECRET_CLAUDE_CODE_OAUTH_TOKEN",
                CLAUDE_SECRET,
            )
            .env("FAKE_PROVIDER_SECRET_GITHUB_READ_TOKEN", SETUP_SECRET)
            .env("FAKE_PROVIDER_SECRET_DEVIN_CREDS", DEVIN_SECRET);
        command
    }

    pub(crate) fn review(&self) -> Output {
        self.command().output_locked().unwrap()
    }

    /// Every message whooper sent the provider, or the provider sent back, as JSON.
    pub(crate) fn messages(&self) -> Vec<(char, Value)> {
        fs::read_to_string(self.w.root().join("provider.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let (way, message) = line.split_at(2);
                (
                    way.chars().next().unwrap(),
                    serde_json::from_str(message).unwrap(),
                )
            })
            .collect()
    }

    /// The params of each request whooper sent with method.
    pub(crate) fn sent(&self, method: &str) -> Vec<Value> {
        self.messages()
            .into_iter()
            .filter(|(way, m)| *way == '>' && m["method"] == method)
            .map(|(_, m)| m["params"].clone())
            .collect()
    }

    /// The environments and snapshots the fake provider still holds.
    pub(crate) fn left(&self) -> (Vec<String>, Vec<String>) {
        let names = |folder: &str| -> Vec<String> {
            fs::read_dir(self.w.root().join("provider").join(folder))
                .map(|entries| {
                    entries
                        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        // The fake keeps each snapshot's labels beside it, as <snapshot>.json.
        let snapshots = names("snapshots")
            .into_iter()
            .filter(|name| !name.ends_with(".json"))
            .collect();
        (names("envs"), snapshots)
    }
}

/// Where eevee keeps the test repo's environment file: environments/ beside eevee.toml.
pub(crate) fn environment_path(w: &Whooper) -> PathBuf {
    let path = w.root().join("environments/sample-org/plain-repo.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

/// Writes environment as the test repo's environment file in eevee's folder.
pub(crate) fn write_environment(w: &Whooper, environment: &Value) {
    let path = environment_path(w);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, environment.to_string()).unwrap();
}

/// An environment file with image, setup, and start, whose setup gets the setup secret and reaches
/// the Go module proxy, and whose review environments reach nothing more than the agent's service.
pub(crate) fn environment(setup: &str, start: &str) -> Value {
    json!({
        "image": "registry.example.com/whooper-review:1",
        "setup": setup,
        "setup_secrets": ["GITHUB_READ_TOKEN"],
        "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org"]},
        "start": start,
        "work_network": {"mode": "off"},
    })
}

/// Has claude answer the review run, after running review, a line of sh run in the environment;
/// its overview and log go in the run directory there, as the prompt says.
pub(crate) fn agent(w: &Whooper, review: &str) {
    w.fake_claude(&format!(
        "run=\"$FAKE_PROVIDER_ROOT$WHOOPER_RUN\"; cat > \"${{0%/*}}/prompt-seen\"; {review}\n    echo '# Log' > \"$run/log.md\";"
    ));
}

pub(crate) fn reviewed(out: &Output) -> PathBuf {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

#[test]
fn a_review_on_a_provider_runs_setup_once_and_each_agent_step_from_its_snapshot() {
    let p = OnProvider::new(Some(environment(
        "echo built > deps.txt; echo 'The dependencies are in /workspace/deps.txt.'",
        "true",
    )));
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "cat \"$FAKE_PROVIDER_ROOT/workspace/deps.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD/a.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE/a.txt\" > '{fakes}/seen'; git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD\" diff --stat HEAD \"$(git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE\" rev-parse HEAD)\" > '{fakes}/seen-diff'; cp \"$FAKE_PROVIDER_ROOT$WHOOPER_RUN/diff.patch\" '{fakes}/seen-patch';"
        ),
    );
    let out = p.review();
    let run = reviewed(&out);

    // The setup's file, both checkouts, and the run's inputs were there.
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("seen")).unwrap(),
        "built\n2\n1\n"
    );
    assert!(
        fs::read_to_string(p.w.fakes.join("seen-diff"))
            .unwrap()
            .contains("a.txt | 2 +-")
    );
    assert_eq!(
        fs::read(p.w.fakes.join("seen-patch")).unwrap(),
        fs::read(run.join("diff.patch")).unwrap()
    );
    // The prompt names the environment's paths, and what the setup printed.
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("checked out in /workspace/head, the working directory"),
        "{prompt}"
    );
    assert!(
        prompt.contains("checked out in /workspace/base"),
        "{prompt}"
    );
    assert!(prompt.contains("Run directory: /whooper/run."), "{prompt}");
    assert!(
        prompt.contains("The dependencies are in /workspace/deps.txt."),
        "{prompt}"
    );
    assert!(!prompt.contains(&run.display().to_string()), "{prompt}");
    // An environment file that names no work_resources gets a sandbox of 16 CPUs and 32 GiB,
    // which the prompt states.
    assert!(
        prompt.contains(
            "in an environment with 16 CPUs and 32Gi of memory that the review's other steps share"
        ),
        "{prompt}"
    );

    // The findings and the log came back.
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(
        log.starts_with("# Log\n\n## Where this review ran\n"),
        "{log}"
    );

    // One setup environment, snapshotted, and the review's sandbox, from the snapshot, which the
    // agent step uses rather than making its own.
    let created = p.sent("create");
    assert_eq!(created.len(), 2, "{created:?}");
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let (setup, step) = (&created[0], &created[1]);
    assert_eq!(setup["from_snapshot"], Value::Null);
    assert_eq!(setup["definition"]["workdir"], "/workspace");
    assert_eq!(
        setup["definition"]["image"],
        "registry.example.com/whooper-review:1"
    );
    assert_eq!(
        setup["definition"]["network"],
        json!({"mode": "allow", "hosts": ["proxy.golang.org"]})
    );
    let snapshots = p.sent("snapshot");
    assert_eq!(snapshots.len(), 1);
    let snapshot = p
        .messages()
        .into_iter()
        .find_map(|(way, m)| {
            (way == '<')
                .then(|| m["result"]["snapshot_id"].as_str().map(Value::from))
                .flatten()
        })
        .unwrap();
    assert_eq!(step["from_snapshot"], snapshot);
    assert_eq!(
        setup["definition"]["resources"],
        json!({"cpu": "8", "memory": "16Gi"})
    );
    assert_eq!(
        step["definition"]["resources"],
        json!({"cpu": "16", "memory": "32Gi"})
    );
    assert_eq!(
        step["definition"]["secrets"],
        json!(["CLAUDE_CODE_OAUTH_TOKEN"])
    );
    // It outlives the review's 45-minute deadline by the test-gaps step's 10 minutes, which may
    // start just before it, the examples' and mutation's limits, which run after the agent, and a
    // margin: from its create, which a fake provider makes within 2 minutes of the review's start.
    assert!(
        step["definition"]["lifetime_seconds"].as_u64().unwrap() > (45 - 2 + 10 + 5 + 15 + 5) * 60,
        "{step}"
    );
    for (created, phase) in [(setup, "setup"), (step, "sandbox")] {
        let labels = &created["labels"];
        assert_eq!(labels["product"], "whooper", "{labels}");
        assert_eq!(labels["run"], run_id, "{labels}");
        assert_eq!(labels["phase"], phase, "{labels}");
        assert_eq!(labels["job"], "review", "{labels}");
        assert!(
            labels["owner"]
                .as_str()
                .is_some_and(|o| o.len() >= 8 && o.bytes().all(|b| b.is_ascii_hexdigit())),
            "{labels}"
        );
    }
    assert_eq!(setup["labels"]["owner"], step["labels"]["owner"]);

    // Nothing is left: the review deleted its snapshot as it ended, and its log says so; an ask
    // about it sets up again.
    left_nothing(&p, &run);
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("deleted the review's setup snapshot"), "{log}");
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["place"]["provider"], "fake");
    // What ran where: a.txt has no language server, so connections made no environment, and its name
    // search ran on this Mac.
    assert_eq!(
        ran["place"]["ran"],
        json!({"checkouts": "provider", "setup": "provider", "agent": "provider",
               "connections": "this Mac", "examples": "provider"})
    );
    // whooper status passes the provider on, which the page marks the review with.
    assert_eq!(p.w.status()["reviews"][0]["provider"], "fake");
}

#[test]
fn the_setup_secret_reaches_only_the_setup_environment() {
    let root_file = |name: &str| format!("'$WHOOPER_TEST_ROOT/{name}'");
    let p = OnProvider::new(Some(environment(
        &format!(
            "printf %s \"$GITHUB_READ_TOKEN\" > {}",
            root_file("setup-saw")
        ),
        "true",
    )));
    let root = p.w.root().display().to_string();
    // The setup command writes outside the environment, to this test's folder, which it names.
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root);
    fs::write(&env, text).unwrap();
    agent(
        &p.w,
        &format!(
            "env > '{root}/agent-env'; grep -r -D skip '{SETUP_SECRET}' \"$FAKE_PROVIDER_ROOT/workspace\" \"$FAKE_PROVIDER_ROOT/whooper\" . > '{root}/agent-grep' 2>&1; echo \"grep $?\" >> '{root}/agent-grep';"
        ),
    );
    let run = reviewed(&p.review());
    assert_eq!(
        fs::read_to_string(p.w.root().join("setup-saw")).unwrap(),
        SETUP_SECRET
    );
    let env = fs::read_to_string(p.w.root().join("agent-env")).unwrap();
    assert!(!env.contains(SETUP_SECRET), "{env}");
    assert!(!env.contains("GITHUB_READ_TOKEN"), "{env}");
    assert_eq!(
        fs::read_to_string(p.w.root().join("agent-grep")).unwrap(),
        "grep 1\n"
    );
    let created = p.sent("create");
    assert_eq!(
        created[0]["definition"]["secrets"],
        json!(["GITHUB_READ_TOKEN"])
    );
    assert_eq!(
        created[1]["definition"]["secrets"],
        json!(["CLAUDE_CODE_OAUTH_TOKEN"])
    );
    let log = fs::read_to_string(p.w.root().join("provider.log")).unwrap();
    assert!(!log.contains(SETUP_SECRET));
    assert!(!log.contains(CLAUDE_SECRET));
    for file in fs::read_dir(&run).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            assert!(
                !fs::read_to_string(&path)
                    .unwrap_or_default()
                    .contains(SETUP_SECRET),
                "{}",
                path.display()
            );
        }
    }
}

#[test]
fn the_agent_reads_github_through_the_bridge_and_the_allowlist() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.fake(
        "gh",
        "printf '%s ' \"$@\" >> \"${0%/*}/gh-calls\"; echo >> \"${0%/*}/gh-calls\"\necho \"read $*\"",
    );
    let root = p.w.root().display().to_string();
    agent(
        &p.w,
        &format!(
            "gh=\"$FAKE_PROVIDER_ROOT/whooper/bin/gh\"; \"$gh\" pr view 12 -R {REPO} --json title > '{root}/read' 2>&1; echo \"read $?\" >> '{root}/read'; \"$gh\" pr comment 12 -R {REPO} --body hi > '{root}/write' 2>&1; echo \"write $?\" >> '{root}/write'; \"$FAKE_PROVIDER_ROOT/whooper/bin/ask-read\" pr {REPO} 12 > '{root}/pr' 2>&1; echo \"pr $?\" >> '{root}/pr';"
        ),
    );
    let run = reviewed(&p.review());
    assert_eq!(
        fs::read_to_string(p.w.root().join("read")).unwrap(),
        format!("read pr view --json=title --repo={REPO} -- 12\nread 0\n")
    );
    let write = fs::read_to_string(p.w.root().join("write")).unwrap();
    assert!(write.ends_with("write 2\n"), "{write}");
    assert!(
        write.contains("gh pr comment is not a read Whooper makes for agents"),
        "{write}"
    );
    // ask-read pr checks a PR out on this Mac, where the environment can't read it.
    let pr = fs::read_to_string(p.w.root().join("pr")).unwrap();
    assert!(pr.ends_with("pr 2\n"), "{pr}");
    assert!(pr.contains("runs only on this Mac"), "{pr}");
    // gh ran on this Mac for the allowed read alone.
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("gh-calls"))
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("pr "))
            .collect::<Vec<_>>(),
        [format!("pr view --json=title --repo={REPO} -- 12 ")]
    );
    // The audit log notes each read, but none of what the environment sent.
    let audit: Vec<Value> = fs::read_to_string(run.join("github-reads.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(audit.len(), 3, "{audit:?}");
    assert_eq!(
        audit
            .iter()
            .map(|l| (l["action"].clone(), l["result"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("github"), json!("ok")),
            (json!("github"), json!("refused")),
            (
                json!("pr"),
                json!(
                    "refused: ask-read pr runs only on this Mac, where it checks the PR out, and an agent on a provider can't read that checkout; read the PR's files with ask-read git <owner/repo> show <commit>:<path> instead"
                )
            ),
        ]
    );
    for line in &audit {
        assert!(line.get("args").is_none(), "{line}");
        assert!(!line.to_string().contains("comment"), "{line}");
    }
}

#[test]
fn start_runs_before_each_agent_step() {
    let p = OnProvider::new(Some(environment(
        "true",
        "pwd -P > started; echo $$ > db.pid",
    )));
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "cat \"$FAKE_PROVIDER_ROOT/workspace/started\" > '{fakes}/started'; test -s \"$FAKE_PROVIDER_ROOT/workspace/db.pid\" && echo db > '{fakes}/db';"
        ),
    );
    reviewed(&p.review());
    // start ran in /workspace, before the agent.
    let started = fs::read_to_string(p.w.fakes.join("started")).unwrap();
    assert!(started.trim_end().ends_with("/root/workspace"), "{started}");
    assert_eq!(fs::read_to_string(p.w.fakes.join("db")).unwrap(), "db\n");
}

#[test]
fn a_review_on_a_provider_records_its_sandboxs_peak_memory_at_teardown() {
    let mut environment = environment("true", "true");
    environment["work_resources"] = json!({"cpu": "4", "memory": "6Gi"});
    let p = OnProvider::new(Some(environment));
    agent(&p.w, "");
    // The sandbox's cgroup, as cgroup v2 lays it out (WHOOPER_CGROUP stands for /sys/fs/cgroup).
    let cgroup = p.w.root().join("cgroup");
    fs::create_dir_all(&cgroup).unwrap();
    fs::write(cgroup.join("memory.peak"), "3543348019\n").unwrap();
    fs::write(
        cgroup.join("memory.events"),
        "low 0\nhigh 0\nmax 4\noom 1\noom_kill 1\n",
    )
    .unwrap();
    let run = reviewed(
        &p.command()
            .env("WHOOPER_CGROUP", &cgroup)
            .output_locked()
            .unwrap(),
    );

    let place = &read_json(&run.join("run.json"))["place"];
    assert_eq!(
        (&place["peak_memory_bytes"], &place["oom_kills"]),
        (&json!(3_543_348_019u64), &json!(1)),
        "{place}"
    );
    let activity = fs::read_to_string(run.join("activity.jsonl")).unwrap();
    assert!(
        activity.lines().any(|l| l.contains(r#""step":"teardown""#)
            && l.contains("sandbox peak 3.3 GiB of 6 GiB, 1 out-of-memory kill")),
        "{activity}"
    );
}

#[test]
fn heavy_go_commands_in_the_reviews_sandbox_run_one_at_a_time_with_gomemlimit() {
    let Some(flock) = [
        "/usr/bin/flock",
        "/opt/homebrew/bin/flock",
        "/usr/local/bin/flock",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists()) else {
        eprintln!("no flock here, so the sandbox's go lock isn't tried");
        return;
    };
    let p = OnProvider::new(Some(environment("true", "true")));
    std::os::unix::fs::symlink(flock, p.w.fakes.join("flock")).unwrap();
    let log = p.w.root().join("go.log");
    // The image's go logs its first argument and GOMEMLIMIT as it starts and ends, taking 0.3 s.
    p.w.fake(
        "go",
        &format!(
            "echo \"start $1 $GOMEMLIMIT\" >> '{log}'; sleep 0.3; echo \"end $1\" >> '{log}'",
            log = log.display()
        ),
    );
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "go test ./a 2> '{fakes}/waited' & go build ./b & wait; go run . 2> '{fakes}/run-waited';"
        ),
    );
    reviewed(&p.review());
    // The sandbox's go is Whooper's, which ran the agent's go test and go build one at a time,
    // and go run after them, each with a quarter of the sandbox's 32 GiB.
    let go = fs::read_to_string(p.w.fakes.join("go")).unwrap();
    assert!(go.contains("WHOOPER_GO_HELD"), "{go}");
    let lines = fs::read_to_string(&log).unwrap();
    // The setup's `go env`, which checks where Go's caches are, ran before it, with neither.
    assert_eq!(
        lines.lines().take(2).collect::<Vec<_>>(),
        ["start env ", "end env"]
    );
    let lines: Vec<&str> = lines.lines().skip(2).collect();
    assert_eq!(lines.len(), 6, "{lines:?}");
    for pair in lines.chunks(2) {
        let name = pair[0].split(' ').nth(1).unwrap();
        assert_eq!(pair[0], format!("start {name} 8GiB"), "{lines:?}");
        assert_eq!(pair[1], format!("end {name}"), "one at a time: {lines:?}");
    }
    assert_eq!(lines[4], "start run 8GiB");
    let waited = fs::read_to_string(p.w.fakes.join("waited")).unwrap_or_default();
    assert!(waited.matches("whooper: waiting").count() <= 1, "{waited}");
    let run_waited = fs::read_to_string(p.w.fakes.join("run-waited")).unwrap();
    assert!(run_waited.is_empty(), "{run_waited}");
}

#[test]
fn what_start_leaves_running_in_the_background_is_still_running_when_the_agent_step_runs() {
    let p = OnProvider::new(Some(environment(
        "true",
        "sleep 300 >/dev/null 2>&1 & echo $! > db.pid; echo \"login:${CLAUDE_CODE_OAUTH_TOKEN:+set}\" > \"$FAKE_PROVIDER_ROOT/../../../../login.txt\"",
    )));
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "kill -0 \"$(cat \"$FAKE_PROVIDER_ROOT/workspace/db.pid\")\" && echo running > '{fakes}/db';"
        ),
    );
    reviewed(&p.review());
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("db")).unwrap_or_default(),
        "running\n"
    );
    // The start command ran in the review's sandbox, which holds the agent's login, without it.
    let created = p.sent("create");
    assert_eq!(created[1]["labels"]["phase"], "sandbox");
    assert_eq!(
        created[1]["definition"]["secrets"],
        json!(["CLAUDE_CODE_OAUTH_TOKEN"])
    );
    assert_eq!(
        fs::read_to_string(p.w.root().join("login.txt")).unwrap(),
        "login:\n"
    );
}

#[test]
fn stopping_during_setup_deletes_everything_within_30_seconds() {
    let p = OnProvider::new(Some(environment(
        "echo $$ > \"$WHOOPER_TEST_ROOT/setup.pid\"; exec sleep 600",
        "true",
    )));
    let root = p.w.root();
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root.display().to_string());
    fs::write(&env, text).unwrap();
    agent(&p.w, "");
    let log = fs::File::create(root.join("log")).unwrap();
    let mut review = Started::spawn(p.command().stdout(log.try_clone().unwrap()).stderr(log));
    let pid = root.join("setup.pid");
    wait_for("the setup command to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(p.left().0.len(), 1);
    // A stop of the review's group, as a round's or Prompting Time's Stop sends it.
    unsafe { libc::kill(-(review.id() as i32), libc::SIGTERM) };
    assert_eq!(ends(&mut review, 30), Some(130));
    let setup: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(setup, 30));
    assert_eq!(p.left(), (vec![], vec![]));
    // The review deletes it, and so may the cleanup the stop started beside it.
    assert!(!p.sent("delete").is_empty());
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let ran = read_json(&runs[0].join("run.json"));
    assert_eq!(ran["place"]["environments"], json!([]));
    assert_eq!(ran["place"].get("snapshot"), None);
}

/// The review's progress, as whooper status gives it, once it lists the review.
fn progress(p: &OnProvider) -> Value {
    p.w.status()["reviews"][0]["progress"].clone()
}

/// The words of the review's row in whooper status's items, while it runs.
fn progress_words(p: &OnProvider) -> String {
    let status = p.w.status();
    status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["group"] == "reviewing")
        .and_then(|i| i["progress_words"].as_str())
        .unwrap_or_default()
        .to_string()
}

#[test]
fn the_setups_output_shows_in_the_reviews_progress_as_it_runs_with_its_secrets_replaced() {
    // The setup prints a line with its secret, then one on stderr, each time waiting for the test.
    let p = OnProvider::new(Some(environment(
        "echo \"token $GITHUB_READ_TOKEN\"; until [ -e \"$WHOOPER_TEST_ROOT/go1\" ]; do sleep 0.1; done; \
         echo 'Frontend: bun install' >&2; until [ -e \"$WHOOPER_TEST_ROOT/go2\" ]; do sleep 0.1; done; echo done",
        "true",
    )));
    rooted(&p);
    p.w.set_config("[review]\n", "[review]\nstall_minutes = 0.2\n");
    agent(&p.w, "");
    let root = p.w.root();
    let log = fs::File::create(root.join("log")).unwrap();
    let mut review = Started::spawn(p.command().stdout(log.try_clone().unwrap()).stderr(log));
    wait_for("the setup's first line", || {
        progress(&p)["last_output"] == "token [setup secret GITHUB_READ_TOKEN]"
    });
    assert_eq!(progress(&p)["phase"], "setup");
    fs::write(root.join("go1"), "").unwrap();
    wait_for("the setup's line on stderr", || {
        progress(&p)["last_output"] == "Frontend: bun install"
    });
    fs::write(root.join("go2"), "").unwrap();
    assert_eq!(ends(&mut review, 60), Some(0));
    // setup.log keeps what the setup printed, and only that.
    let run = only_run(&p);
    assert_eq!(
        fs::read_to_string(run.join("setup.log")).unwrap(),
        "--- stdout ---\ntoken [setup secret GITHUB_READ_TOKEN]\ndone\n--- stderr ---\nFrontend: bun install\n"
    );
    for (path, text) in texts(&p.w.state.join("runs")) {
        assert!(!text.contains(SETUP_SECRET), "{}: {text}", path.display());
    }
    let printed = fs::read_to_string(root.join("log")).unwrap();
    assert!(!printed.contains(SETUP_SECRET), "{printed}");
    let messages = fs::read_to_string(root.join("provider.log")).unwrap();
    assert!(!messages.contains(SETUP_SECRET));
}

#[test]
fn a_setup_that_goes_quiet_shows_no_progress_with_its_last_line_if_it_printed_one() {
    for (setup, last) in [
        (
            "echo 'Go: downloaded the modules.'; exec sleep 600",
            Some("Go: downloaded the modules."),
        ),
        ("exec sleep 600", None),
    ] {
        let p = OnProvider::new(Some(environment(setup, "true")));
        p.w.set_config("[review]\n", "[review]\nstall_minutes = 0.04\n");
        agent(&p.w, "");
        let root = p.w.root();
        let log = fs::File::create(root.join("log")).unwrap();
        // Online, whatever this Mac's connection, so the stall says no progress, not Offline.
        let mut review = Started::spawn(
            p.command()
                .env("WHOOPER_NET_CHECK", "/usr/bin/true")
                .stdout(log.try_clone().unwrap())
                .stderr(log),
        );
        wait_for("the setup to stall", || {
            progress(&p)["stalled_since"].is_string()
        });
        let shown = progress(&p);
        assert_eq!(
            (&shown["phase"], &shown["last_output"]),
            (&json!("setup"), &json!(last)),
            "{shown}"
        );
        let words = progress_words(&p);
        assert!(words.starts_with("No progress since "), "{words}");
        match last {
            Some(line) => assert!(words.ends_with(&format!(" · setup: {line}")), "{words}"),
            // Without a line, the step says its name and the provider rather than the provider's
            // process, which every step on it would say.
            None => {
                assert!(words.ends_with(" · setup on fake"), "{words}");
                assert_eq!(shown["provider"], "fake", "{shown}");
            }
        }
        unsafe { libc::kill(-(review.id() as i32), libc::SIGTERM) };
        assert_eq!(ends(&mut review, 30), Some(130));
    }
}

#[test]
fn a_steps_setup_runs_with_the_dead_proxy_and_hands_its_settings_to_the_agent() {
    let mut env = environment("true", "true");
    env["setup"] = json!({"steps": [
        {"uses": "go", "where": ["."]},
        {"run": "echo \"proxy $HTTPS_PROXY direct $NO_PROXY\""}
    ]});
    let p = OnProvider::new(Some(env));
    agent(&p.w, "echo \"$GOPROXY\" > \"${0%/*}/goproxy-seen\"");
    let run = reviewed(&p.review());
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    // The setup reaches setup_network's hosts direct, and anything else fails at once.
    assert!(
        log.contains("proxy http://127.0.0.1:9 direct proxy.golang.org,localhost"),
        "{log}"
    );
    // Each install says how it went in one line: the PR's repository holds no go.mod.
    assert!(log.contains("setup: go at the checkout's root: "), "{log}");
    // The agent finds what Go's install fetched without a network.
    let seen = fs::read_to_string(p.w.fakes.join("goproxy-seen")).unwrap();
    assert_eq!(
        seen.trim(),
        "file:///workspace/.cache/go-mod/cache/download"
    );
}

#[test]
fn a_cache_outside_the_workspace_is_named_in_the_setup_log() {
    let p = OnProvider::new(Some(environment(
        "export GOMODCACHE=/tmp/gomod npm_config_cache=/workspace/.npm; echo set up",
        "true",
    )));
    agent(&p.w, "");
    let run = reviewed(&p.review());
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(log.contains("set up"), "{log}");
    assert!(
        log.contains("GOMODCACHE is /tmp/gomod, outside /workspace"),
        "{log}"
    );
    assert!(!log.contains("npm_config_cache"), "{log}");
}

#[test]
fn a_review_of_a_repo_on_a_provider_without_an_environment_file_is_refused_naming_it() {
    let p = OnProvider::new(None);
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let failure = fs::read_to_string(runs[0].join("failure.txt")).unwrap();
    assert!(failure.contains(REPO), "{failure}");
    assert!(failure.contains("has no environment file at"), "{failure}");
    assert!(failure.contains("fake"), "{failure}");
    assert!(p.sent("create").is_empty());
}

#[test]
fn whooper_clean_deletes_what_a_killed_review_left_on_its_provider() {
    let p = OnProvider::new(Some(environment(
        "echo $$ > \"$WHOOPER_TEST_ROOT/setup.pid\"; exec sleep 600",
        "true",
    )));
    let root = p.w.root();
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root.display().to_string());
    fs::write(&env, text).unwrap();
    agent(&p.w, "");
    let mut review = Started::spawn(p.command().stdout(std::process::Stdio::null()));
    let pid = root.join("setup.pid");
    wait_for("the setup command to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    // A SIGKILL leaves the setup environment, which run.json records.
    unsafe { libc::kill(review.id() as i32, libc::SIGKILL) };
    let _ = review.wait();
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let recorded = read_json(&runs[0].join("run.json"))["place"]["environments"].clone();
    assert_eq!(recorded.as_array().map(Vec::len), Some(1), "{recorded}");
    let clean = |yes: bool| {
        let mut command = p.command();
        command.args(["clean"]);
        let mut args = vec!["clean"];
        if yes {
            args.push("--yes");
        }
        let out =
            p.w.command(&args)
                .envs(
                    command
                        .get_envs()
                        .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned()))),
                )
                .output_locked()
                .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let listed = clean(false);
    assert!(
        listed.contains("Would delete 1 environment and 0 snapshots on provider fake"),
        "{listed}"
    );
    assert_eq!(p.left().0.len(), 1);
    let deleted = clean(true);
    assert!(
        deleted.contains("Deleted 1 environment and 0 snapshots on provider fake"),
        "{deleted}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
    let setup: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(setup, 30));
    let place = read_json(&runs[0].join("run.json"))["place"].clone();
    assert_eq!(place["environments"], json!([]), "{place}");
    assert_eq!(place.get("snapshot"), None, "{place}");
}

/// Devin and Codex write findings.json themselves, in the environment's run directory, which comes
/// back.
#[test]
fn a_review_on_a_provider_runs_on_devin_and_codex_too() {
    let p = OnProvider::new(Some(environment("true", "true")));
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(p.w.fakes.join("findings.json"), findings.to_string()).unwrap();
    p.w.fake(
        "devin",
        r#"if [ "$1" = rm ]; then exit 0; fi
while [ $# -gt 1 ]; do case "$1" in
  --export) export="$2" ;;
  --config) cp "$FAKE_PROVIDER_ROOT$2" "${0%/*}/provider-config.json" ;;
  --prompt-file) cp "$FAKE_PROVIDER_ROOT$2" "${0%/*}/provider-prompt.txt" ;;
esac; shift; done
cp "${0%/*}/findings.json" "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json"
echo '{"session_id": "s", "steps": []}' > "$FAKE_PROVIDER_ROOT$export""#,
    );
    p.w.fake_codex(r#"cp "${0%/*}/findings.json" "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json""#);
    // Devin runs on a provider only at full: at auto it writes only where it starts.
    p.w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nreview_level = \"full\"\n",
    );
    let mut on = "claude";
    for cli in ["devin", "codex"] {
        p.w.set_config(
            &format!("review = \"{on}\""),
            &format!("review = \"{cli}\""),
        );
        on = cli;
        let out = p
            .command()
            .env(
                "FAKE_PROVIDER_SECRET_DEVIN_CREDS",
                "devin_api_key = \"devin-5ecret-1\"\n",
            )
            .env(
                "FAKE_PROVIDER_SECRET_CODEX_AUTH_JSON",
                "{\"OPENAI_API_KEY\": \"codex-5ecret-1\"}",
            )
            .output_locked()
            .unwrap();
        let run = reviewed(&out);
        assert_eq!(
            read_json(&run.join("findings.json"))["approval"]["verdict"],
            "approve_once_ci_passes",
            "{cli}"
        );
        left_nothing(&p, &run);
        if cli == "devin" {
            // The environment is the boundary: none of the deny rules that keep a review off this
            // Mac, which would end the run with no answer, and a prompt that names none.
            let config = read_json(&p.w.fakes.join("provider-config.json"));
            let deny = config["permissions"]["deny"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !deny.iter().any(|r| r
                    .as_str()
                    .is_some_and(|r| r.starts_with("Exec(") || r.starts_with("Write("))),
                "{config}"
            );
            let prompt = fs::read_to_string(p.w.fakes.join("provider-prompt.txt")).unwrap();
            assert!(!prompt.contains("`pkill`"), "{prompt}");
        }
        // The next CLI's review leaves only its own.
        let id = run.file_name().unwrap().to_str().unwrap();
        assert!(
            p.whooper(&["clean", "--run", id])
                .status_locked()
                .unwrap()
                .success()
        );
    }
}

/// The environment file at environment, with the test's folder for $WHOOPER_TEST_ROOT in its commands.
pub(crate) fn rooted(p: &OnProvider) {
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &p.w.root().display().to_string());
    fs::write(&env, text).unwrap();
}

/// Every file in folder and its folders, as text.
fn texts(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut found = vec![];
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else if let Ok(bytes) = fs::read(&path) {
            found.push((path, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    found
}

/// Fails unless nothing on this Mac that Whooper wrote holds the setup's secret: the run directory,
/// what Whooper printed, and every message to and from the provider.
fn secret_kept_out(p: &OnProvider, out: &Output) {
    let runs = p.w.state.join("runs");
    for (path, text) in texts(&runs) {
        assert!(!text.contains(SETUP_SECRET), "{}: {text}", path.display());
    }
    for printed in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(printed).contains(SETUP_SECRET));
    }
    let log = fs::read_to_string(p.w.root().join("provider.log")).unwrap();
    assert!(!log.contains(SETUP_SECRET));
}

pub(crate) fn only_run(p: &OnProvider) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs[0].clone()
}

#[test]
fn a_repository_over_one_puts_64_mib_goes_in_parts_that_the_checkouts_join() {
    // Parts of 1 MiB here (WHOOPER_PUT_PART_BYTES) stand for the 64 MiB one put may carry, which a
    // unit test holds a whole part's tar to (env_place::tests): 1.5 MiB of bytes git can't
    // compress, in the merge base and so the head, puts the shallow repository's tar over one part.
    const PART: usize = 1024 * 1024;
    let w = Whooper::new();
    let origin = w.root().join("origin");
    fs::create_dir_all(&origin).unwrap();
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let big: Vec<u8> = (0..3 * PART / 2 / 8)
        .flat_map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()
        })
        .collect();
    fs::write(origin.join("big.bin"), &big).unwrap();
    // The setup sees the whole file in both checkouts and no parts left, then fails, so nothing
    // copies the large /workspace further.
    let p = OnProvider::on(
        w,
        &[("a.txt", "1\n")],
        &[("a.txt", "2\n")],
        Some(environment(
            "wc -c < head/big.bin; cmp -s head/big.bin base/big.bin && echo same; ls -A; exit 3",
            "true",
        )),
    );
    let out = p
        .command()
        .env("WHOOPER_PUT_PART_BYTES", PART.to_string())
        .output_locked()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("exited 3 in the setup environment"),
        "{err}"
    );
    let setup = fs::read_to_string(only_run(&p).join("setup.log")).unwrap();
    assert!(setup.contains(&big.len().to_string()), "{setup}");
    assert!(setup.contains("same\n"), "{setup}");
    assert!(!setup.contains(".whooper-repo"), "{setup}");
    // Two puts, each a part and its tar's wrapping.
    let puts: Vec<usize> = p
        .messages()
        .into_iter()
        .filter(|(way, m)| {
            *way == '>' && m["method"] == "put" && m["params"]["path"] == "/workspace/.whooper-repo"
        })
        .map(|(_, m)| m["params"]["tar_base64"].as_str().unwrap().len() / 4 * 3)
        .collect();
    assert_eq!(puts.len(), 2, "{puts:?}");
    assert!(puts.iter().all(|&n| n <= PART + 64 * 1024), "{puts:?}");
    assert_eq!(p.left(), (vec![], vec![]));
}

#[test]
fn a_setup_environment_the_provider_didnt_start_is_created_again_with_the_same_key() {
    let p = OnProvider::new(Some(environment("true", "true")));
    agent(&p.w, "");
    let no_start = p.w.root().join("no-start");
    // Two creates the provider didn't start, the most a setup survives: it tries three times.
    fs::write(&no_start, "2").unwrap();
    let out = p
        .command()
        .env("FAKE_PROVIDER_NO_START", &no_start)
        .output_locked()
        .unwrap();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    for wait in [5, 15] {
        assert!(
            err.contains(&format!("the provider didn't start the setup's environment (no_response: Timed out waiting for sandbox to reach status 'running'.); trying again in {wait} seconds")),
            "{err}"
        );
    }
    let created = p.sent("create");
    assert_eq!(created.len(), 4, "{created:?}");
    assert_eq!(created[0]["labels"]["phase"], "setup");
    assert_eq!(created[0], created[1]);
    assert_eq!(created[0], created[2]);
    assert_eq!(created[3]["labels"]["phase"], "sandbox");
    left_nothing(&p, &run);
}

#[test]
fn a_setup_that_prints_its_secret_leaves_only_a_placeholder_on_this_mac() {
    let p = OnProvider::new(Some(environment(
        "echo \"token $GITHUB_READ_TOKEN\"; echo \"err $GITHUB_READ_TOKEN\" >&2; echo 'The dependencies are ready.'",
        "true",
    )));
    agent(&p.w, "");
    let out = p.review();
    let run = reviewed(&out);
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(
        log.contains("token [setup secret GITHUB_READ_TOKEN]"),
        "{log}"
    );
    assert!(
        log.contains("err [setup secret GITHUB_READ_TOKEN]"),
        "{log}"
    );
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("token [setup secret GITHUB_READ_TOKEN]"),
        "{prompt}"
    );
    assert!(prompt.contains("The dependencies are ready."), "{prompt}");
    assert!(!prompt.contains(SETUP_SECRET), "{prompt}");
    secret_kept_out(&p, &out);

    // A setup that fails shows its last lines with the placeholder too.
    let p = OnProvider::new(Some(environment(
        "echo \"token $GITHUB_READ_TOKEN\" >&2; exit 3",
        "true",
    )));
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let run = only_run(&p);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(failure.contains("exited 3"), "{failure}");
    let detail = fs::read_to_string(run.join("failure.json")).unwrap();
    assert!(
        detail.contains("token [setup secret GITHUB_READ_TOKEN]"),
        "{detail}"
    );
    secret_kept_out(&p, &out);
    assert_eq!(p.left(), (vec![], vec![]));
}

#[test]
fn a_setup_that_leaves_its_secret_in_the_workspace_fails_naming_the_file_but_not_the_value() {
    let p = OnProvider::new(Some(environment(
        "mkdir -p conf && printf '//registry/:_authToken=%s\\n' \"$GITHUB_READ_TOKEN\" > conf/.npmrc",
        "true",
    )));
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let run = only_run(&p);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(failure.contains("/workspace/conf/.npmrc"), "{failure}");
    assert!(failure.contains("GITHUB_READ_TOKEN"), "{failure}");
    assert!(p.sent("snapshot").is_empty());
    assert_eq!(p.left(), (vec![], vec![]));
    secret_kept_out(&p, &out);
}

#[test]
fn the_setup_secrets_reach_no_environment_when_no_setup_command_runs() {
    let p = OnProvider::new(Some(json!({
        "image": "registry.example.com/whooper-review:1",
        "setup_secrets": ["GITHUB_READ_TOKEN"],
    })));
    agent(&p.w, "");
    reviewed(&p.review());
    assert_eq!(p.sent("create")[0]["definition"]["secrets"], json!([]));
}

/// The value the fake mint command prints for MINTED_TOKEN, a setup secret minted on this Mac.
const MINTED_SECRET: &str = "minted-5ecret-6012-on-this-mac";

/// environment(setup, "true"), whose setup also gets MINTED_TOKEN, minted on this Mac by the script
/// mint in the test's folder, which body makes. The script records its arguments in mint-args.
fn minting(p: &OnProvider, setup: &str, body: &str, fix: Option<&str>) {
    let mint = p.w.root().join("mint");
    script(
        &mint,
        &format!(
            "printf '%s\\n' \"$@\" > '{}/mint-args'\n{body}",
            p.w.root().display()
        ),
    );
    let mut env = environment(setup, "true");
    let mut minted = json!({"name": "MINTED_TOKEN", "command": [mint, "$HOME", "a b"]});
    if let Some(fix) = fix {
        minted["fix"] = json!(fix);
    }
    env["setup_secrets"] = json!(["GITHUB_READ_TOKEN", minted]);
    fs::write(environment_path(&p.w), env.to_string()).unwrap();
    rooted(p);
}

/// Fails unless nothing on this Mac that Whooper wrote holds the minted secret as it is: the run
/// directory, what Whooper printed, and every message to and from the provider but the setup
/// command's input, which carries it base64-encoded.
fn minted_kept_out(p: &OnProvider, out: &Output) {
    for (path, text) in texts(&p.w.state) {
        assert!(!text.contains(MINTED_SECRET), "{}: {text}", path.display());
    }
    for printed in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(printed).contains(MINTED_SECRET));
    }
    let log = fs::read_to_string(p.w.root().join("provider.log")).unwrap();
    assert!(!log.contains(MINTED_SECRET));
}

#[test]
fn a_minted_setup_secret_reaches_only_the_setup_command() {
    let p = OnProvider::new(Some(environment("true", "true")));
    minting(
        &p,
        "printf %s \"$MINTED_TOKEN\" > '$WHOOPER_TEST_ROOT/setup-saw'; echo \"token $MINTED_TOKEN\"; echo \"err $MINTED_TOKEN\" >&2",
        &format!("echo '  {MINTED_SECRET}  '"),
        None,
    );
    let root = p.w.root().display().to_string();
    agent(
        &p.w,
        &format!(
            "env > '{root}/agent-env'; grep -r -D skip '{MINTED_SECRET}' \"$FAKE_PROVIDER_ROOT/workspace\" \"$FAKE_PROVIDER_ROOT/whooper\" . > '{root}/agent-grep' 2>&1; echo \"grep $?\" >> '{root}/agent-grep';"
        ),
    );
    let out = p.review();
    let run = reviewed(&out);
    // The mint ran without a shell, and its output, trimmed, reached the setup command.
    assert_eq!(
        fs::read_to_string(p.w.root().join("mint-args")).unwrap(),
        "$HOME\na b\n"
    );
    assert_eq!(
        fs::read_to_string(p.w.root().join("setup-saw")).unwrap(),
        MINTED_SECRET
    );
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(log.contains("token [setup secret MINTED_TOKEN]"), "{log}");
    assert!(log.contains("err [setup secret MINTED_TOKEN]"), "{log}");
    // No environment's definition names it, and the agent's environment doesn't hold it.
    for created in p.sent("create") {
        assert!(
            !created["definition"]["secrets"]
                .to_string()
                .contains("MINTED_TOKEN"),
            "{created}"
        );
    }
    let env = fs::read_to_string(p.w.root().join("agent-env")).unwrap();
    assert!(!env.contains(MINTED_SECRET), "{env}");
    assert!(!env.contains("MINTED_TOKEN"), "{env}");
    assert_eq!(
        fs::read_to_string(p.w.root().join("agent-grep")).unwrap(),
        "grep 1\n"
    );
    // It went only as the setup command's input, never in a command's arguments or environment.
    for exec in p.sent("exec") {
        assert!(!exec.to_string().contains(MINTED_SECRET), "{exec}");
    }
    minted_kept_out(&p, &out);
    secret_kept_out(&p, &out);
}

#[test]
fn a_setup_that_leaves_a_minted_secret_in_the_workspace_fails_naming_the_file_but_not_the_value() {
    let p = OnProvider::new(Some(environment("true", "true")));
    minting(
        &p,
        "mkdir -p conf && printf 'token=%s\\n' \"$MINTED_TOKEN\" > conf/bunfig.toml",
        &format!("echo {MINTED_SECRET}"),
        None,
    );
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let run = only_run(&p);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(failure.contains("/workspace/conf/bunfig.toml"), "{failure}");
    assert!(failure.contains("MINTED_TOKEN"), "{failure}");
    assert!(p.sent("snapshot").is_empty());
    assert_eq!(p.left(), (vec![], vec![]));
    minted_kept_out(&p, &out);
}

#[test]
fn a_mint_that_fails_leaves_the_setup_without_it_and_says_how_to_fix_it() {
    for (body, why) in [
        (
            "echo 'not signed in' >&2; exit 3",
            "exited 3: not signed in",
        ),
        ("echo short", "it is shorter than 8 characters"),
        ("printf 'two\\nlines-of-it\\n'", "it is more than one line"),
    ] {
        let p = OnProvider::new(Some(environment("true", "true")));
        minting(
            &p,
            "if [ -z \"${MINTED_TOKEN:-}\" ]; then echo 'skipped the private packages'; fi",
            body,
            Some("sign in with mint login"),
        );
        agent(&p.w, "");
        let out = p.review();
        let run = reviewed(&out);
        let log = fs::read_to_string(run.join("setup.log")).unwrap();
        assert!(log.contains("skipped the private packages"), "{log}");
        let said = String::from_utf8_lossy(&out.stderr);
        let line = said
            .lines()
            .find(|l| l.contains("couldn't mint setup secret MINTED_TOKEN"))
            .unwrap_or_else(|| panic!("{said}"));
        assert!(line.contains(why), "{line}");
        assert!(line.contains("the setup runs without it"), "{line}");
        assert!(line.contains("sign in with mint login"), "{line}");
    }
    // A program that isn't there fails the same way.
    let p = OnProvider::new(Some(environment("true", "true")));
    minting(&p, "true", "true", None);
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("/mint\"", "/no-such-mint\"");
    fs::write(&env, text).unwrap();
    agent(&p.w, "");
    let out = p.review();
    reviewed(&out);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("couldn't mint setup secret MINTED_TOKEN from command ")
            && said.contains("no-such-mint"),
        "{said}"
    );
}

#[test]
fn a_cache_left_at_its_default_outside_the_workspace_is_named_in_the_setup_log() {
    let p = OnProvider::new(Some(environment("echo set up", "true")));
    p.w.fake(
        "go",
        "case \"$*\" in 'env GOMODCACHE') echo \"${GOMODCACHE:-/root/go/pkg/mod}\" ;; esac",
    );
    p.w.fake(
        "npm",
        "case \"$*\" in 'config get cache') echo \"${npm_config_cache:-/root/.npm}\" ;; esac",
    );
    agent(&p.w, "");
    let run = reviewed(&p.review());
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(
        log.contains("go env GOMODCACHE is /root/go/pkg/mod, outside /workspace"),
        "{log}"
    );
    assert!(
        log.contains("npm config get cache is /root/.npm, outside /workspace"),
        "{log}"
    );
}

/// Stops the review whose group is group as proc::stop_tree does: a TERM to the group, and 4 seconds
/// later a SIGKILL to it and to every process below it.
fn stop_tree(group: i32) {
    unsafe { libc::kill(-group, libc::SIGTERM) };
    std::thread::sleep(Duration::from_secs(4));
    let out = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .output_locked()
        .unwrap();
    let rows: Vec<(i32, i32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect();
    let mut below = vec![group];
    let mut i = 0;
    while i < below.len() {
        let parent = below[i];
        below.extend(rows.iter().filter(|r| r.1 == parent).map(|r| r.0));
        i += 1;
    }
    for pid in below {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

#[test]
fn stopping_during_the_agent_step_deletes_everything_within_30_seconds_however_slow_the_deletes() {
    let p = OnProvider::new(Some(environment("true", "true")));
    let root = p.w.root();
    let pid = root.join("agent.pid");
    agent(&p.w, &format!("echo $$ > '{}'; sleep 600;", pid.display()));
    let log = fs::File::create(root.join("log")).unwrap();
    let mut command = p.command();
    // Each delete takes 8 seconds, longer than the 4 a stop gives the review.
    command
        .env("FAKE_PROVIDER_DELETE_SECONDS", "8")
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    let mut review = Started::spawn(&mut command);
    wait_for("the agent to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    // run.json records the agent's environment while it lives.
    let run = only_run(&p);
    let (envs, snapshots) = p.left();
    assert_eq!(
        (envs.len(), snapshots.len()),
        (1, 1),
        "{envs:?} {snapshots:?}"
    );
    wait_for("run.json to record the agent's environment", || {
        read_json(&run.join("run.json"))["place"]["environments"] == json!(envs)
    });
    let stopped = Instant::now();
    stop_tree(review.id() as i32);
    let _ = review.wait();
    while p.left() != (vec![], vec![]) && stopped.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        p.left(),
        (vec![], vec![]),
        "{}",
        fs::read_to_string(root.join("log")).unwrap()
    );
    wait_for("the cleanup to record what it deleted", || {
        let place = read_json(&run.join("run.json"))["place"].clone();
        place["environments"] == json!([]) && place.get("snapshot").is_none()
    });
}

#[test]
fn a_review_on_a_provider_runs_at_its_review_level_in_the_head_checkout() {
    let p = OnProvider::new(Some(environment("true", "true")));
    let root = p.w.root().display().to_string();
    agent(
        &p.w,
        &format!("printf '%s\\n' \"$@\" > '{root}/claude-args'; pwd -P > '{root}/claude-cwd';"),
    );
    reviewed(&p.review());
    let args = fs::read_to_string(p.w.root().join("claude-args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(
        !args.contains(&"--dangerously-skip-permissions"),
        "{args:?}"
    );
    let mode = args.iter().position(|a| *a == "--permission-mode").unwrap();
    assert_eq!(args[mode + 1], "auto");
    let add = args.iter().position(|a| *a == "--add-dir").unwrap();
    assert_eq!(args[add + 1], "/whooper/run", "{args:?}");
    let cwd = fs::read_to_string(p.w.root().join("claude-cwd")).unwrap();
    assert!(cwd.trim_end().ends_with("/root/workspace/head"), "{cwd}");
}

#[test]
fn a_review_at_ask_on_a_provider_is_refused_at_start_saying_what_to_set() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.set_config("review = \"claude\"", "review = \"codex\"");
    p.w.set_config(
        "[review]\n",
        "[agents.codex]\nreview_model = \"m\"\nreview_level = \"ask\"\n\n[review]\n",
    );
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let failure = fs::read_to_string(only_run(&p).join("failure.txt")).unwrap();
    for word in [
        "codex",
        "review_level",
        "ask",
        "provider fake",
        "auto",
        "full",
    ] {
        assert!(failure.contains(word), "{word}: {failure}");
    }
    assert!(p.sent("create").is_empty());
}

#[test]
fn a_devin_review_at_auto_on_a_provider_is_refused_at_start_saying_what_to_set() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.set_config("review = \"claude\"", "review = \"devin\"");
    p.w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nreview_level = \"auto\"\n",
    );
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let failure = fs::read_to_string(only_run(&p).join("failure.txt")).unwrap();
    for word in ["Devin", "auto", "[agents.devin] review_level = \"full\""] {
        assert!(failure.contains(word), "{word}: {failure}");
    }
    assert!(p.sent("create").is_empty());
}

/// The words a job on the fake provider fails with when the review image lacks Claude's CLI.
pub(crate) const NO_CLAUDE: &str = "Claude Code isn't in the review image `registry.example.com/whooper-review:1` (no `claude` on its PATH)";

#[test]
fn a_review_whose_image_lacks_its_cli_is_refused_before_the_setup_runs() {
    let p = OnProvider::new(Some(environment(
        "touch '$WHOOPER_TEST_ROOT/setup-ran'",
        "true",
    )));
    rooted(&p);
    fs::remove_file(p.w.fakes.join("claude")).unwrap();
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let run = only_run(&p);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    for words in [
        NO_CLAUDE,
        "use Devin for reviews on a provider, or add Claude Code to the image",
    ] {
        assert!(failure.contains(words), "{words}: {failure}");
    }
    assert!(!p.w.root().join("setup-ran").exists());
    assert!(p.sent("snapshot").is_empty());
    left_nothing(&p, &run);
}

#[test]
fn an_agent_step_whose_environment_lacks_its_cli_says_so() {
    // The setup takes Claude away after the setup environment's check, as an image without it
    // would for a review that starts from a snapshot with no setup of its own: the agent step's
    // own check says why, rather than its CLI exiting 127.
    let p = OnProvider::new(Some(environment(
        "rm -f '$WHOOPER_TEST_ROOT/bin/claude'",
        "true",
    )));
    rooted(&p);
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = only_run(&p);
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap();
    assert!(failure.contains(NO_CLAUDE), "{failure}");
    assert!(!failure.contains("exited 127"), "{failure}");
    left_nothing(&p, &run);
}

#[test]
fn a_review_at_full_on_a_provider_warns_that_an_allowed_host_could_receive_the_model_login() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.set_config("review = \"claude\"", "review = \"codex\"");
    p.w.set_config(
        "[review]\n",
        "[agents.codex]\nreview_model = \"m\"\nreview_level = \"full\"\n\n[review]\n",
    );
    p.w.fake_codex(
        r#"echo '{"status": "reviewed", "skip_reason": "", "findings": [], "approval": {"verdict": "approve_once_ci_passes", "reason": "r"}}' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json""#,
    );
    let out = p
        .command()
        .env(
            "FAKE_PROVIDER_SECRET_CODEX_AUTH_JSON",
            "{\"OPENAI_API_KEY\": \"codex-5ecret-1\"}",
        )
        .output_locked()
        .unwrap();
    reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        err.matches(
            "whooper: warning: reviews run on provider fake at [agents.codex] review_level full"
        )
        .count(),
        1,
        "{err}"
    );
    assert!(err.contains("could receive the model login"), "{err}");
}

#[test]
fn a_command_that_starts_no_review_prints_no_provider_warning() {
    let p = OnProvider::new(Some(environment("true", "true")));
    // Devin's default review_level is full, which the review would warn of as it starts.
    p.w.set_config("review = \"claude\"", "review = \"devin\"");
    let out =
        p.w.command(&["status"])
            .env("EEVEE_CONFIG", p.w.root().join("eevee.toml"))
            .output_locked()
            .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("run on provider"), "{err}");
}

pub(crate) const GO_MOD: &str = "module example.com/shop\n\ngo 1.21\n";
pub(crate) const PRICES: &str =
    "package prices\n\n// Clamp keeps n at or under 100.\nfunc Clamp(n int) int {\n\treturn n\n}\n";
pub(crate) const PRICES_PR: &str = "package prices\n\n// Clamp keeps n at or under 100.\nfunc Clamp(n int) int {\n\tif n > 100 {\n\t\treturn 100\n\t}\n\treturn n\n}\n";

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn the_steps_and_teardown_run_in_the_reviews_sandbox_from_the_snapshot_at_its_resources() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(
        &[("go.mod", GO_MOD), ("prices/prices.go", PRICES)],
        &[("go.mod", GO_MOD), ("prices/prices.go", PRICES_PR)],
    );
    fs::write(
        w.root().join("eevee.toml"),
        format!(
            "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n",
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();
    // The setup also edits a tracked file, which the steps' copies carry.
    let mut environment = environment(
        "echo built > deps.txt && echo built > head/built.txt && echo x > head/café.txt && echo '// setup-edit' >> head/go.mod",
        "true",
    );
    environment["teardown"] = json!(
        "pwd -P >> \"$WHOOPER_TEST_ROOT/torn\"; test -f deps.txt && echo deps >> \"$WHOOPER_TEST_ROOT/torn\"; echo \"login:${CLAUDE_CODE_OAUTH_TOKEN:+set}\" >> \"$WHOOPER_TEST_ROOT/torn-login\""
    );
    environment["resources"] = json!({"cpu": "2", "memory": "3Gi"});
    environment["work_resources"] = json!({"cpu": "4", "memory": "6Gi"});
    fs::write(environment_path(&w), environment.to_string()).unwrap();
    switch_stand_ins(&w);
    let p = OnProvider { w, item };
    rooted(&p);
    let root = p.w.root().display().to_string();
    // The agent chooses an example of Clamp.
    let request = json!({"package": "prices",
        "functions": [{"name": "Clamp", "path": "prices/prices.go", "line": 4}],
        "inputs": [{"function": "Clamp", "input": "150"}]});
    fs::write(p.w.fakes.join("examples.json"), request.to_string()).unwrap();
    fs::write(
        p.w.fakes.join("whooper_examples_test.go"),
        "package prices\n",
    )
    .unwrap();
    // It also leaves a probe in the merge base's checkout, which the steps' copies don't get.
    agent(
        &p.w,
        "cp \"${0%/*}/examples.json\" \"${0%/*}/whooper_examples_test.go\" \"$run/\"; echo package prices > \"$FAKE_PROVIDER_ROOT/workspace/base/prices/probe_test.go\";",
    );
    // go in the environment: it runs from the environment's checkouts, where the overlay it gets names
    // the environment's paths, and prints what Clamp returns there.
    p.w.fake(
        "go",
        &format!(
            r#"printf '%s|%s\n' "$(pwd -P)" "$*" >> '{root}/go-calls'
[ -f probe_test.go ] && echo "$(pwd -P)" >> '{root}/probe-seen'
grep -qs setup-edit ../go.mod && echo "$(pwd -P)" >> '{root}/setup-edit-seen'
echo "login:${{CLAUDE_CODE_OAUTH_TOKEN:+set}}" >> '{root}/step-login'
[ -f ../built.txt ] && [ ! -L ../built.txt ] && [ -f ../café.txt ] && echo "$(pwd -P)" >> '{root}/built-seen'
case "$*" in
  'env GOWORK GOVERSION') echo; echo go1.21.0; exit ;;
  'env GOVERSION') echo go1.21.0; exit ;;
  'env GOMODCACHE') echo /workspace/go/mod; exit ;;
esac
for a; do case "$a" in -overlay=*) overlay="${{a#-overlay=}}" ;; esac; done
cat "$FAKE_PROVIDER_ROOT$overlay" >> '{root}/overlays'
case "$(pwd -P)" in */workspace/.whooper-steps/examples/head/prices) r=100 ;; */workspace/.whooper-steps/examples/base/prices) r=150 ;; *) r=wrong ;; esac
echo '{{"Action":"run","Test":"TestWhooperExamples","Package":"example.com/shop/prices"}}'
printf '{{"Action":"output","Test":"TestWhooperExamples","Package":"example.com/shop/prices","Output":"{{\\"function\\":\\"Clamp\\",\\"input\\":\\"150\\",\\"result\\":%s}}\\n"}}\n' "$r"
echo '{{"Action":"pass","Test":"TestWhooperExamples","Package":"example.com/shop/prices"}}'"#
        ),
    );
    let run = reviewed(&p.review());

    // The examples step compared the head with the merge base, in its own copies of the checkouts
    // in the review's sandbox.
    let examples = read_json(&run.join("examples.json"));
    assert_eq!(examples["rows"][0]["before"], "150", "{examples}");
    assert!(!p.w.root().join("probe-seen").exists());
    // The step's commands, and the teardown, ran without the agent's login the sandbox holds.
    let logins = fs::read_to_string(p.w.root().join("step-login")).unwrap();
    assert!(logins.lines().all(|l| l == "login:"), "{logins}");
    // They ran as the step's own user, the examples step's, through eevee's switch, once its check
    // found that user can't read the login nor the other steps' users' processes or files: go
    // test among them.
    let switched = fs::read_to_string(p.w.root().join("setpriv.log")).unwrap();
    let as_step = "--reuid=10005 --regid=10005 --clear-groups --no-new-privs -- ";
    assert!(
        switched
            .lines()
            .filter_map(|l| l.strip_prefix(as_step))
            .any(|l| l.split(' ').next().is_some_and(|p| p.ends_with("/go"))
                && l.contains(" test -json")),
        "{switched}"
    );
    assert!(
        switched
            .lines()
            .any(|l| l.starts_with(as_step) && l.contains("[ \"$(id -u)\" = \"$1\" ]")),
        "{switched}"
    );
    let checks: Vec<Vec<String>> = p
        .sent("exec")
        .into_iter()
        .filter_map(|e| serde_json::from_value::<Vec<String>>(e["argv"].clone()).ok())
        .filter(|argv| argv.len() > 4 && argv[2].contains("canary=$(mktemp -d)"))
        .map(|argv| argv[4..].iter().filter(|a| a.len() < 8).cloned().collect())
        .collect();
    assert!(
        checks.contains(
            &["10005", "10001", "10002", "10003", "10004", "10006"]
                .map(String::from)
                .to_vec()
        ),
        "{checks:?}"
    );
    // Once the step ended, every process of its user was stopped, before its copies went.
    let execs: Vec<String> = p
        .sent("exec")
        .into_iter()
        .map(|e| e["argv"].to_string())
        .collect();
    let stop = execs
        .iter()
        .position(|a| a.contains("Uid:") && a.ends_with(",\"10005\"]"))
        .unwrap_or_else(|| panic!("{execs:?}"));
    let uncopy = execs
        .iter()
        .rposition(|a| a.contains("worktree prune") && a.contains(".whooper-steps/examples"))
        .unwrap();
    assert!(stop < uncopy);
    assert!(
        execs[uncopy].contains("/tmp/whooper-step-10005-"),
        "{}",
        execs[uncopy]
    );
    let torn = fs::read_to_string(p.w.root().join("torn-login")).unwrap();
    assert!(
        torn.lines().all(|l| l == "login:") && !torn.is_empty(),
        "{torn}"
    );
    // What the setup built is a file in the copy, not a link, as Go's //go:embed needs.
    assert!(p.w.root().join("built-seen").exists());
    let edited = fs::read_to_string(p.w.root().join("setup-edit-seen")).unwrap();
    assert!(
        edited.contains("/.whooper-steps/examples/head/prices"),
        "{edited}"
    );
    assert_eq!(examples["rows"][0]["after"], "100", "{examples}");
    let calls = fs::read_to_string(p.w.root().join("go-calls")).unwrap();
    for line in calls
        .lines()
        .filter(|l| l.contains(" -json ") || l.contains("GOWORK"))
    {
        assert!(line.contains("/root/workspace/"), "{calls}");
    }
    let overlays = fs::read_to_string(p.w.root().join("overlays")).unwrap();
    assert!(
        overlays.contains(
            "\"/workspace/.whooper-steps/examples/head/prices/whooper_examples_test.go\""
        ),
        "{overlays}"
    );
    assert!(!overlays.contains(&root), "{overlays}");

    // It ran in the review's sandbox, from the setup's snapshot, which the agent and the
    // connections step, which looked for gopls there, used too, and which the teardown command ran
    // in before Whooper deleted it, as in the setup's; the step's copies are gone.
    let created = p.sent("create");
    let phases: Vec<&str> = created
        .iter()
        .map(|c| c["labels"]["phase"].as_str().unwrap())
        .collect();
    assert_eq!(phases, ["setup", "sandbox"]);
    // The setup's environment has the file's resources, the sandbox work_resources'.
    assert_eq!(
        created[0]["definition"]["resources"],
        json!({"cpu": "2", "memory": "3Gi"})
    );
    assert_eq!(
        created[1]["definition"]["resources"],
        json!({"cpu": "4", "memory": "6Gi"})
    );
    let torn = fs::read_to_string(p.w.root().join("torn")).unwrap();
    let torn: Vec<&str> = torn.lines().collect();
    assert_eq!(torn.len(), 4, "{torn:?}");
    for pair in torn.chunks(2) {
        assert!(pair[0].ends_with("/root/workspace"), "{torn:?}");
        assert_eq!(pair[1], "deps");
    }
    left_nothing(&p, &run);
    assert_eq!(
        read_json(&run.join("run.json"))["place"]["ran"]["examples"],
        "provider"
    );
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(log.contains("## Where this review ran"), "{log}");
    assert!(log.contains("provider fake"), "{log}");
}

#[test]
fn whooper_clean_reports_a_provider_it_cant_reach_after_the_rest_of_its_summary() {
    let p = OnProvider::new(Some(environment("true", "true")));
    fs::write(
        p.w.root().join("eevee.toml"),
        "[providers.fake]\ncommand = [\"/nonexistent/provider\"]\n\n[whooper]\nreview = \"fake\"\n",
    )
    .unwrap();
    let out =
        p.w.command(&["clean"])
            .env("EEVEE_CONFIG", p.w.root().join("eevee.toml"))
            .output_locked()
            .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(printed.contains("Run folders in"), "{printed}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("provider fake"), "{err}");
}

/// A Go module whose PR changes Clamp, which shop.Checkout calls.
fn go_shop(environment: Value) -> OnProvider {
    let checkout = "package shop\n\nimport \"example.com/shop/prices\"\n\n// Checkout clamps n.\nfunc Checkout(n int) int {\n\treturn prices.Clamp(n)\n}\n";
    let p = OnProvider::of(
        &[
            ("go.mod", GO_MOD),
            ("prices/prices.go", PRICES),
            ("shop/shop.go", checkout),
        ],
        &[
            ("go.mod", GO_MOD),
            ("prices/prices.go", PRICES_PR),
            ("shop/shop.go", checkout),
        ],
        Some(environment),
    );
    agent(&p.w, "");
    p
}

/// Checks that the connections step of the review in run ran in the review's sandbox, from the
/// setup's snapshot, which stays for the review's asks, rather than an environment of its own, and
/// returns its connections.json.
fn connected_on_provider(p: &OnProvider, run: &Path) -> Value {
    let created = p.sent("create");
    let phases: Vec<&str> = created
        .iter()
        .map(|c| c["labels"]["phase"].as_str().unwrap())
        .collect();
    assert_eq!(phases, ["setup", "sandbox"], "{created:?}");
    left_nothing(p, run);
    assert_eq!(
        read_json(&run.join("run.json"))["place"]["ran"]["connections"],
        "provider"
    );
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(log.contains("the connections step"), "{log}");
    read_json(&run.join("connections.json"))
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn the_connections_step_speaks_to_gopls_in_an_environment_of_its_own() {
    let p = go_shop(environment("true", "true"));
    let root = p.w.root().display().to_string();
    p.w.fake("go", "");
    // A gopls that keeps where it runs and each request, and answers each with null.
    p.w.fake(
        "gopls",
        &format!(
            r#"pwd -P >> '{root}/gopls-pwd'
while IFS= read -r line; do
  case "$line" in
    Content-Length:*) n=$(echo "$line" | tr -dc 0-9) ;;
    $(printf '\r'))
      req=$(dd bs=1 count="$n" 2>/dev/null)
      echo "$req" >> '{root}/gopls-requests'
      id=$(echo "$req" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      [ -n "$id" ] && {{ body="{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":null}}"; printf 'Content-Length: %s\r\n\r\n%s' ${{#body}} "$body"; }} ;;
  esac
done"#
        ),
    );
    let run = reviewed(&p.review());
    let graph = connected_on_provider(&p, &run);
    // gopls ran in the step's copies of the checkouts in the review's sandbox, which it was asked
    // about by their paths there.
    let copies = "/workspace/.whooper-steps/connections";
    let pwd = fs::read_to_string(p.w.root().join("gopls-pwd")).unwrap();
    let mut pwd: Vec<&str> = pwd
        .lines()
        .map(|l| &l[l.len() - copies.len() - 5..])
        .collect();
    pwd.sort();
    assert_eq!(pwd, [format!("{copies}/base"), format!("{copies}/head")]);
    let requests = fs::read_to_string(p.w.root().join("gopls-requests")).unwrap();
    assert!(
        requests.contains(&format!(r#""rootUri":"file://{copies}/head""#)),
        "{requests}"
    );
    assert!(
        requests.contains(&format!("file://{copies}/head/prices/prices.go")),
        "{requests}"
    );
    assert!(!requests.contains(&root), "{requests}");
    let limits = graph["limits"].to_string();
    assert!(!limits.contains("Whooper found no gopls"), "{limits}");
    assert!(!limits.contains("gopls did not start"), "{limits}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn without_gopls_in_the_image_the_connections_step_links_go_by_name_search_and_says_so() {
    let p = go_shop(environment("true", "true"));
    // go install puts tools in a folder the image lacks.
    p.w.fake(
        "go",
        "case \"$*\" in 'env GOBIN GOPATH') echo /workspace/gobin; echo ;; esac",
    );
    let run = reviewed(&p.review());
    let graph = connected_on_provider(&p, &run);
    assert!(
        graph["limits"]
            .as_array()
            .unwrap()
            .contains(&json!("Whooper found no gopls on PATH or where go install puts it, go env GOBIN or GOPATH/bin, so the Go links come from name search.")),
        "{graph}"
    );
    assert!(
        graph["edges"].as_array().unwrap().contains(&json!({
            "from": "shop/shop.go:Checkout", "to": "prices/prices.go:Clamp",
            "kind": "calls", "found_by": "name_search"})),
        "{graph}"
    );
}

/// A TypeScript package whose PR changes total, which checkout calls, with typescript installed in
/// the environment's head checkout alone, by the setup command.
fn ts_shop() -> OnProvider {
    let base = [
        (
            "shop/package.json",
            "{\"name\": \"shop\", \"private\": true}\n",
        ),
        ("shop/tsconfig.json", "{\"include\": [\"src\"]}\n"),
        (
            "shop/src/prices.ts",
            "export function total(prices: number[]): number {\n  return 0;\n}\n",
        ),
        (
            "shop/src/checkout.ts",
            "import { total } from \"./prices\";\n\nexport function checkout(): number {\n  return total([]);\n}\n",
        ),
    ];
    let mut head = base;
    head[2].1 = "export function total(prices: number[]): number {\n  return prices.length;\n}\n";
    let typescript = "head/shop/node_modules/typescript";
    let p = OnProvider::of(
        &base,
        &head,
        Some(environment(
            &format!(
                "mkdir -p {typescript}/lib && echo '{{}}' > {typescript}/package.json && touch {typescript}/lib/typescript.js"
            ),
            "true",
        )),
    );
    agent(&p.w, "");
    p
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn the_connections_step_runs_ts_callers_with_the_typescript_the_environment_installed() {
    let p = ts_shop();
    let root = p.w.root().display().to_string();
    // A node that keeps each request, once it finds the script and the request there, and answers
    // with total's declaration, or checkout's and the site where it calls total.
    p.w.fake(
        "node",
        &format!(
            r#"test -f "$FAKE_PROVIDER_ROOT$1" || exit 3
request=$(cat "$FAKE_PROVIDER_ROOT$2") || exit 4
echo "$request" >> '{root}/ts-requests'
case "$request" in
  *'"files":[]'*)
    echo '{{"file":"shop/src/checkout.ts","declarations":[{{"name":"checkout","kind":"func","line":3,"start":3,"end":5}}]}}'
    echo '{{"id":"shop/src/prices.ts:total","sites":[["shop/src/checkout.ts",4]]}}' ;;
  *) echo '{{"file":"shop/src/prices.ts","declarations":[{{"name":"total","kind":"func","line":1,"start":1,"end":3}}]}}' ;;
esac"#
        ),
    );
    let run = reviewed(&p.review());
    let graph = connected_on_provider(&p, &run);
    assert!(
        graph["edges"].as_array().unwrap().contains(&json!({
            "from": "shop/src/checkout.ts:checkout", "to": "shop/src/prices.ts:total",
            "kind": "calls", "found_by": "typescript"})),
        "{graph}"
    );
    // It loaded the environment's typescript, by the environment's paths.
    let requests = fs::read_to_string(p.w.root().join("ts-requests")).unwrap();
    assert!(
        requests.contains(r#""typescript":"/workspace/.whooper-steps/connections/head/shop/node_modules/typescript","root":"/workspace/.whooper-steps/connections/head""#),
        "{requests}"
    );
    assert!(!requests.contains(&root), "{requests}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn without_node_in_the_image_the_connections_step_links_typescript_by_name_search_and_says_so() {
    let p = ts_shop();
    let run = reviewed(&p.review());
    let graph = connected_on_provider(&p, &run);
    assert!(
        graph["limits"].as_array().unwrap().contains(&json!(
            "The links of 1 changed file come from name search, since the node command, which TypeScript needs, is not on PATH: shop/src/prices.ts."
        )),
        "{graph}"
    );
    assert!(
        graph["edges"].as_array().unwrap().contains(&json!({
            "from": "shop/src/checkout.ts:checkout", "to": "shop/src/prices.ts:total",
            "kind": "calls", "found_by": "name_search"})),
        "{graph}"
    );
}

/// Has w's rounds review PRs prs on the fake provider (crate::parallel::fake_prs, whose agent
/// runs review, lines of sh, in each review run), at most provider_parallel at once, with
/// local_parallel 1 and busy_load_per_cpu 0, which hold a round on this Mac to 1 review at once and
/// which a round on a provider uses neither of.
fn provider_round(w: &Whooper, prs: &[i64], provider_parallel: usize, review: &str) {
    crate::parallel::fake_prs(w, prs, 1, review);
    w.set_config(
        "busy_load_per_cpu = 1000\n",
        &format!("busy_load_per_cpu = 0\nprovider_parallel = {provider_parallel}\n"),
    );
    fs::write(
        w.root().join("eevee.toml"),
        format!(
            "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n",
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();
    fs::write(
        environment_path(w),
        json!({"image": "registry.example.com/whooper-review:1", "work_network": {"mode": "off"}})
            .to_string(),
    )
    .unwrap();
}

/// whooper round for provider_round's Whooper, whose provider answers quota while <root>/quota
/// exists (whooper-fake-provider's FAKE_PROVIDER_QUOTA).
fn provider_round_command(w: &Whooper) -> std::process::Command {
    let root = w.root();
    let mut command = w.command(&["round"]);
    command
        .env("EEVEE_CONFIG", root.join("eevee.toml"))
        .env("FAKE_PROVIDER_STATE", root.join("provider"))
        .env("FAKE_PROVIDER_LOG", root.join("provider.log"))
        .env("FAKE_PROVIDER_QUOTA", root.join("quota"))
        .env(
            "FAKE_PROVIDER_SECRET_CLAUDE_CODE_OAUTH_TOKEN",
            CLAUDE_SECRET,
        );
    command
}

/// Each review in last-round.json as (PR number, outcome), sorted.
fn round_outcomes(w: &Whooper) -> Vec<(i64, String)> {
    let mut all: Vec<(i64, String)> = read_json(&w.state.join("last-round.json"))["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let pr = r["pr"].as_str().unwrap().rsplit('#').next().unwrap();
            (pr.parse().unwrap(), r["outcome"].as_str().unwrap().into())
        })
        .collect();
    all.sort();
    all
}

#[test]
fn a_round_on_a_provider_runs_provider_parallel_reviews_at_once_whatever_the_macs_load() {
    let w = Whooper::new();
    let agents = w.root().join("agents");
    let (d, gate) = (agents.display(), agents.join("gate"));
    let g = gate.display();
    // Each agent runs until the gate exists, so the test sees the three at once however slowly they
    // start; its process ID names it, since the environment has no WHOOPER_RUN_ID.
    provider_round(
        &w,
        &[12, 13, 14],
        3,
        &format!(
            "mkdir -p '{d}/running'\ntouch \"{d}/running/$$\"\nls '{d}/running' | wc -l | tr -d ' ' >> '{d}/counts'\nn=0; while [ ! -e '{g}' ] && [ $n -lt 6000 ]; do sleep 0.1; n=$((n+1)); done\nrm \"{d}/running/$$\""
        ),
    );
    // A fix agent a review started on its own runs on this Mac, which takes none of the provider's
    // slots: a review about to start one holds its marker while its process runs.
    let mut reviewer = std::process::Command::new("sh")
        .args(["-c", "sleep 120; :", "whooper", "review"])
        .spawn_locked()
        .unwrap();
    fs::create_dir_all(w.state.join("fixing")).unwrap();
    fs::write(
        w.state.join("fixing/20261221T000000Z-11"),
        json!({"review": reviewer.id()}).to_string(),
    )
    .unwrap();
    let log = w.root().join("log");
    let mut round = Started::spawn(
        provider_round_command(&w)
            .stdout(fs::File::create(&log).unwrap())
            .stderr(fs::File::create(w.root().join("log.err")).unwrap()),
    );
    wait_for("three reviews to run at once", || {
        fs::read_dir(agents.join("running")).map_or(0, |d| d.count()) == 3
            || round.0.try_wait().unwrap().is_some()
    });
    fs::write(&gate, "").unwrap();
    let ended = ends(&mut round, 120);
    let _ = reviewer.kill();
    let _ = reviewer.wait();
    let text =
        fs::read_to_string(&log).unwrap() + &fs::read_to_string(w.root().join("log.err")).unwrap();
    assert_eq!(ended, Some(0), "{text}");
    assert!(!text.contains("the Mac is busy"), "{text}");
    assert_eq!(
        round_outcomes(&w),
        [12, 13, 14].map(|n| (n, "reviewed".to_string())),
        "{text}"
    );
}

#[test]
fn a_provider_with_no_room_holds_the_round_and_a_later_round_reviews_without_a_failure() {
    let w = Whooper::new();
    provider_round(&w, &[12, 13], 1, "true");
    let quota = w.root().join("quota");
    fs::write(&quota, "").unwrap();
    let out = provider_round_command(&w).output_locked().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    // #12's setup environment found no room, which is no failure; #13 never started.
    assert_eq!(
        round_outcomes(&w),
        [(12, "waiting".to_string()), (13, "waiting".to_string())],
        "{text}"
    );
    assert!(
        text.contains("review of sample-org/plain-repo#12 held: the provider has no room"),
        "{text}"
    );
    let head = fs::read_to_string(w.fakes.join("head")).unwrap();
    let record = read_json(&w.state.join(format!(
        "prs/sample-org-plain-repo-12/{}.first_review.json",
        head.trim()
    )));
    assert_eq!(
        (&record["status"], &record["failures"]),
        (&json!("waiting"), &json!(0))
    );
    for pr in [12, 13] {
        assert!(
            w.state
                .join(format!("rechecks/sample-org-plain-repo-{pr}.json"))
                .exists()
        );
    }
    let status = w.status();
    for pr in [12, 13] {
        let row = status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| {
                i["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains(&format!("#{pr} ·")))
            })
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            row["detail"]
                .as_str()
                .is_some_and(|d| d.ends_with(" · held: the provider has no room")),
            "{row}"
        );
        assert_eq!(row["group"], "reviewing", "{row}");
    }
    // The provider has room again: the next round reviews both.
    fs::remove_file(&quota).unwrap();
    let out = provider_round_command(&w).output_locked().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert_eq!(
        round_outcomes(&w),
        [(12, "reviewed".to_string()), (13, "reviewed".to_string())],
        "{text}"
    );
}

/// eevee retries an agent step's quota, three times, before the review ends as held.
#[test]
fn an_agent_step_the_provider_has_no_room_for_waits_instead_of_failing() {
    let p = OnProvider::new(Some(
        json!({"image": "registry.example.com/whooper-review:1",
                                         "work_network": {"mode": "off"}}),
    ));
    agent(&p.w, "");
    fs::write(p.w.root().join("quota"), "snapshot").unwrap();
    let out = p
        .command()
        .env("FAKE_PROVIDER_QUOTA", p.w.root().join("quota"))
        .output_locked()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(75), "{err}");
    assert!(
        err.contains("has no room for the review agent's environment"),
        "{err}"
    );
    let run = only_run(&p);
    assert_eq!(
        read_json(&run.join("waiting.json")),
        json!({"id": "provider_full", "summary": "The provider has no room", "scope": "pr"})
    );
    assert!(!run.join("failure.txt").exists());
    assert!(
        p.w.state
            .join("rechecks/sample-org-plain-repo-12.json")
            .exists()
    );
}

// Swarms on a provider (src/swarm_place.rs): eevee's config names a provider for `[whooper] swarm`,
// and each swarm agent runs in an environment of its own from a setup snapshot, the review's when
// it handed one over, else one the swarm makes as a review does.

impl OnProvider {
    /// whooper with args and the provider's variables, as review has them.
    pub(crate) fn whooper(&self, args: &[&str]) -> std::process::Command {
        let review = self.command();
        let mut command = self.w.command(args);
        command.envs(
            review
                .get_envs()
                .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned()))),
        );
        command
    }

    /// Writes eevee's config with the fake provider and whooper as its [whooper] table.
    pub(crate) fn place(&self, whooper: &str) {
        fs::write(
            self.w.root().join("eevee.toml"),
            format!(
                "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\n{whooper}",
                env!("CARGO_BIN_EXE_whooper-fake-provider")
            ),
        )
        .unwrap();
    }

    /// How chat id of run ended its turn, once it did: its status, answered, failed, or stopped, its
    /// answer, and its error.
    pub(crate) fn ended_chat(&self, run: &Path, id: &str) -> Value {
        let run_id = run.file_name().unwrap().to_str().unwrap();
        let mut ended = Value::Null;
        wait_for(&format!("chat {id} to end its turn"), || {
            let out = self
                .whooper(&["show", run_id, "--asks"])
                .output_locked()
                .unwrap();
            let shown: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
            let Some(chat) = shown["chats"]
                .as_array()
                .and_then(|all| all.iter().find(|c| c["id"] == id))
            else {
                return false;
            };
            let items = chat["chat"]["items"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let Some(end) = items.iter().rfind(|i| i["kind"] == "ended") else {
                return false;
            };
            let answer = items
                .iter()
                .rfind(|i| i["kind"] == "assistant")
                .map_or(Value::Null, |i| i["text"].clone());
            let status = match end["reason"].as_str() {
                Some("completed") => "answered",
                Some("interrupted") => "stopped",
                _ => "failed",
            };
            ended = json!({"status": status, "answer": answer, "error": end["error"]});
            chat["chat"]["status"] == "idle"
        });
        ended
    }

    /// The created environments whose labels say job swarm.
    pub(crate) fn swarm_creates(&self) -> Vec<Value> {
        self.sent("create")
            .into_iter()
            .filter(|c| c["labels"]["job"] == "swarm")
            .collect()
    }
}

/// A claude that reviews as agent does, and Devin answering each swarm agent's ask "Nothing broke.",
/// first running ask, a line of sh, and keeping where it ran, its prompt, and what /workspace held in
/// <fakes>/swarm/<pid>/ (DEVIN_ACP).
fn swarm_agent(w: &Whooper, ask: &str) {
    w.fake_claude(r#"cat > /dev/null; echo '# Log' > "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/log.md";"#);
    devin_acp(w);
    fs::write(w.fakes.join("swarm-ask"), ask).unwrap();
    w.set_config("[jobs]\n", "[jobs]\nswarm = \"devin\"\n");
}

/// What each swarm agent kept: its working directory, prompt, and /workspace's files.
fn swarm_seen(w: &Whooper) -> Vec<(String, String, String)> {
    fs::read_dir(w.fakes.join("swarm"))
        .map(|d| {
            d.map(|e| {
                let d = e.unwrap().path();
                let read = |name: &str| fs::read_to_string(d.join(name)).unwrap_or_default();
                (read("cwd"), read("prompt"), read("workspace"))
            })
            .collect()
        })
        .unwrap_or_default()
}

/// The chats whooper swarm --json printed.
fn swarm_asks(out: &Output) -> Vec<String> {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    started["asks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["chat"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_swarm_on_a_provider_runs_each_agent_from_one_snapshot_that_stays_for_their_follow_ups() {
    let p = OnProvider::new(Some(environment(
        "echo built > deps.txt; echo 'The dependencies are in /workspace/deps.txt.'",
        "true",
    )));
    p.place("swarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    // The review runs on this Mac, so the swarm makes its own snapshot.
    let run = reviewed(&p.review());
    assert!(p.sent("create").is_empty());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "inputs,failures", "--json"])
            .output_locked()
            .unwrap(),
    );
    assert_eq!(asks.len(), 2);
    for n in &asks {
        let record = p.ended_chat(&run, n);
        assert_eq!(record["status"], "answered", "{record}");
        assert_eq!(record["answer"], "Nothing broke.", "{record}");
    }

    // One setup environment, snapshotted, and an environment for each agent from the snapshot.
    let created = p.swarm_creates();
    assert_eq!(created.len(), 3, "{created:?}");
    assert_eq!(p.sent("create").len(), 3);
    let setup = &created[0];
    assert_eq!(setup["from_snapshot"], Value::Null);
    assert_eq!(setup["labels"]["phase"], "setup");
    assert_eq!(p.sent("snapshot").len(), 1);
    let snapshot = p
        .messages()
        .into_iter()
        .find_map(|(way, m)| {
            (way == '<')
                .then(|| m["result"]["snapshot_id"].as_str().map(Value::from))
                .flatten()
        })
        .unwrap();
    let mut angles = Vec::new();
    for step in &created[1..] {
        assert_eq!(step["from_snapshot"], snapshot);
        let labels = &step["labels"];
        assert_eq!(labels["product"], "whooper", "{labels}");
        assert_eq!(labels["job"], "swarm", "{labels}");
        assert_eq!(labels["run"], run_id, "{labels}");
        angles.push(labels["angle"].as_str().unwrap().to_string());
    }
    angles.sort();
    assert_eq!(angles, ["failures", "inputs"]);

    // Each agent started in the head's checkout there, after the setup, with its brief, and the
    // instructions its session opened with name the environment's paths.
    let seen = swarm_seen(&p.w);
    assert_eq!(seen.len(), 2);
    for (cwd, prompt, workspace) in &seen {
        assert!(cwd.trim_end().ends_with("/workspace/head"), "{cwd}");
        assert!(workspace.contains("deps.txt"), "{workspace}");
        assert!(prompt.contains("Swarm mode"), "{prompt}");
    }
    for id in &asks {
        let instructions =
            fs::read_to_string(p.w.state.join(format!("chats/{id}/files/instructions.md")))
                .unwrap();
        assert!(instructions.contains("/workspace/head"), "{instructions}");
        assert!(
            instructions.contains("/whooper/run/findings.json"),
            "{instructions}"
        );
        assert!(
            !instructions.contains(&run.display().to_string()),
            "{instructions}"
        );
    }

    // The snapshot stays for the agents' follow-ups once both ended, and run.json says where the
    // swarm ran.
    kept_only_the_snapshot(&p, &run);
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["provider"], "fake", "{place}");
    assert_eq!(place.get("snapshot_users"), None, "{place}");
    assert_eq!(place["ran"]["swarm"], "provider", "{place}");
}

#[test]
fn a_swarm_starts_from_the_snapshot_a_local_review_on_its_provider_keeps() {
    let p = OnProvider::new(Some(environment("echo built > deps.txt", "true")));
    p.place("review = \"fake\"\nswarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    let top = p.w.root().join("work");
    p.w.git(
        &p.w.root(),
        &[
            "clone",
            "--quiet",
            p.w.root().join("origin").to_str().unwrap(),
            top.to_str().unwrap(),
        ],
    );
    p.w.git(
        &top,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/sample-org/plain-repo.git",
        ],
    );
    p.w.git(&top, &["checkout", "--quiet", "-b", "feature"]);
    fs::write(top.join("a.txt"), "3\n").unwrap();
    p.w.git(&top, &["commit", "--quiet", "-am", "Three"]);
    let out = p
        .whooper(&[
            "review-local-work",
            top.to_str().unwrap(),
            "--committed",
            "--swarm",
            "2",
            "--swarm-angles",
            "inputs,failures",
            "--wait",
            "--json",
        ])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let swarm = result["swarm"].as_array().unwrap();
    assert_eq!(swarm.len(), 2, "{result}");
    for agent in swarm {
        assert_eq!(agent["status"], "answered", "{agent}");
        assert_eq!(agent["answer"], "Nothing broke.", "{agent}");
    }
    // The review's setup made the one snapshot, which both agents started from.
    assert_eq!(p.sent("snapshot").len(), 1);
    let setups: Vec<Value> = p
        .sent("create")
        .into_iter()
        .filter(|c| c["labels"]["phase"] == "setup")
        .collect();
    assert_eq!(setups.len(), 1, "{setups:?}");
    assert_eq!(setups[0]["labels"]["job"], "review");
    let agents = p.swarm_creates();
    assert_eq!(agents.len(), 2, "{agents:?}");
    assert!(agents.iter().all(|a| a["from_snapshot"].is_string()));
    for (_, _, workspace) in swarm_seen(&p.w) {
        assert!(workspace.contains("deps.txt"), "{workspace}");
    }
    let run =
        p.w.state
            .join("runs")
            .join(result["run_id"].as_str().unwrap());
    left_nothing(&p, &run);
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["ran"]["swarm"], "provider", "{place}");
    assert_eq!(place["ran"]["agent"], "provider", "{place}");
    // whooper reviews lists the local review with the provider it ran on, as a PR's review.
    let listed: Value = serde_json::from_str(&p.w.ok(&["reviews"])).unwrap();
    assert_eq!(listed["reviews"][0]["provider"], "fake", "{listed}");
}

#[test]
fn a_swarm_of_a_repo_on_a_provider_without_an_environment_file_is_refused_at_once() {
    let p = OnProvider::new(None);
    p.place("swarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    let run = reviewed(&p.review());
    let out = p
        .whooper(&["swarm", run.file_name().unwrap().to_str().unwrap()])
        .output_locked()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("has no environment file at"), "{err}");
    assert!(err.contains("provider fake"), "{err}");
    assert!(!run.join("asks").exists() || fs::read_dir(run.join("asks")).unwrap().count() == 0);
    assert!(p.sent("create").is_empty());
}

#[test]
fn a_swarm_at_ask_on_a_provider_is_refused_and_devin_at_full_warns_of_the_model_login() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.place("swarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    let run = reviewed(&p.review());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    p.w.set_config(
        "[review]\n",
        "[agents.codex]\nreview_model = \"m\"\nreview_level = \"ask\"\n\n[review]\n",
    );
    let out = p
        .whooper(&["swarm", run_id, "--ai", "codex"])
        .output_locked()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    for word in ["swarm", "review_level", "ask", "provider fake"] {
        assert!(err.contains(word), "{word}: {err}");
    }
    assert!(p.sent("create").is_empty());

    // Devin, the swarm's agent, at its default full: the page's status reads print nothing, and the
    // swarm warns as it starts.
    let warning =
        "whooper: warning: swarms run on provider fake at [agents.devin] review_level full";
    let out = p.whooper(&["status"]).output_locked().unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("run on provider"), "{err}");
    let out = p
        .whooper(&["swarm", run_id, "--angles", "trust", "--json"])
        .output_locked()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    for n in swarm_asks(&out) {
        p.ended_chat(&run, &n);
    }
    stop_hosts(&run);
    assert_eq!(err.matches(warning).count(), 1, "{err}");
}

#[test]
fn stopping_a_swarm_agent_deletes_its_environment_within_30_seconds() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.place("swarm = \"fake\"\n");
    let pid = p.w.root().join("agent.pid");
    swarm_agent(&p.w, &format!("echo $$ > '{}'; sleep 600;", pid.display()));
    let run = reviewed(&p.review());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "trust", "--json"])
            .output_locked()
            .unwrap(),
    );
    wait_for("the agent to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(p.left().1.len(), 1);
    let stopped = Instant::now();
    let out = p
        .whooper(&["ask", run_id, "--chat", &asks[0], "--stop"])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    while !p.left().0.is_empty() && stopped.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(p.ended_chat(&run, &asks[0])["status"], "stopped");
    kept_only_the_snapshot(&p, &run);
    let agent: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(agent, 30));
}

#[test]
fn whooper_clean_leaves_a_running_swarm_alone_and_deletes_what_a_killed_one_left() {
    let p = OnProvider::new(Some(environment(
        "echo $$ > \"$WHOOPER_TEST_ROOT/setup.pid\"; exec sleep 600",
        "true",
    )));
    let root = p.w.root();
    let env = environment_path(&p.w);
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root.display().to_string());
    fs::write(&env, text).unwrap();
    p.place("swarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    let run = reviewed(&p.review());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "trust", "--json"])
            .output_locked()
            .unwrap(),
    );
    let pid = root.join("setup.pid");
    wait_for("the setup command to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    let clean = |yes: bool| {
        let mut args = vec!["clean"];
        if yes {
            args.push("--yes");
        }
        let out = p.whooper(&args).output_locked().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // The swarm agent still runs, so its setup environment is no leftover.
    let listed = clean(true);
    assert!(
        listed.contains("No environments on provider fake"),
        "{listed}"
    );
    assert_eq!(p.left().0.len(), 1);
    // A SIGKILL of the chats' host leaves it.
    let _ = &asks;
    for host_pid in chat_hosts(&p.w.state) {
        unsafe { libc::kill(host_pid, libc::SIGKILL) };
        assert!(ends_within(host_pid, 30));
    }
    let listed = clean(false);
    assert!(
        listed.contains("Would delete 1 environment and 0 snapshots on provider fake"),
        "{listed}"
    );
    let deleted = clean(true);
    assert!(
        deleted.contains("Deleted 1 environment and 0 snapshots on provider fake"),
        "{deleted}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
    let setup: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(setup, 30));
}

#[test]
fn a_swarm_agents_that_waited_for_a_setup_that_failed_fail_with_its_error_without_running_it_again()
{
    let p = OnProvider::new(Some(environment("true", "true")));
    let root = p.w.root();
    fs::write(
        environment_path(&p.w),
        environment(
            &format!(
                "echo x >> '{}'; sleep 3; echo broken >&2; exit 3",
                root.join("setups").display()
            ),
            "true",
        )
        .to_string(),
    )
    .unwrap();
    p.place("swarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    let run = reviewed(&p.review());
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "inputs,failures", "--json"])
            .output_locked()
            .unwrap(),
    );
    for n in &asks {
        let record = p.ended_chat(&run, n);
        assert_eq!(record["status"], "failed", "{record}");
        assert!(
            record["error"]
                .as_str()
                .is_some_and(|e| e.contains("exited 3 in the setup environment")),
            "{record}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("setups"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    // The swarm's setup log is its own, beside the review's.
    assert!(run.join("swarm-setup.log").is_file());
    assert_eq!(p.left(), (vec![], vec![]));
    // A later swarm tries the setup again.
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "trust", "--json"])
            .output_locked()
            .unwrap(),
    );
    p.ended_chat(&run, &asks[0]);
    assert_eq!(
        fs::read_to_string(root.join("setups"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn a_snapshot_a_review_left_without_its_path_is_deleted_and_the_swarm_makes_its_own() {
    let p = OnProvider::new(Some(environment("echo built > deps.txt", "true")));
    p.place("review = \"fake\"\nswarm = \"fake\"\n");
    swarm_agent(&p.w, "");
    // An older Whooper's review kept a snapshot, which run.json records without the image's PATH,
    // as a killed review's has none.
    let run = reviewed(&p.review());
    let left = "snap-0123456789abcdef".to_string();
    fs::create_dir_all(p.w.root().join("provider/snapshots").join(&left)).unwrap();
    let mut ran = read_json(&run.join("run.json"));
    let place = ran["place"].as_object_mut().unwrap();
    place.insert("snapshot".into(), json!(left));
    fs::write(run.join("run.json"), ran.to_string()).unwrap();
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let asks = swarm_asks(
        &p.whooper(&["swarm", run_id, "--angles", "inputs", "--json"])
            .output_locked()
            .unwrap(),
    );
    let record = p.ended_chat(&run, &asks[0]);
    assert_eq!(record["status"], "answered", "{record}");
    let deleted: Vec<Value> = p
        .sent("delete_snapshot")
        .into_iter()
        .map(|d| d["snapshot_id"].clone())
        .collect();
    assert!(deleted.contains(&json!(left)), "{deleted:?}");
    assert_eq!(p.sent("snapshot").len(), 2);
    kept_only_the_snapshot(&p, &run);
}

/// Fails unless the provider holds no environment and no snapshot once the hosts of run's
/// conversations stopped: a review deletes its own snapshot as it ends, and the last of the swarm
/// agents and asks that used it then deletes it as it ends.
pub(crate) fn left_nothing(p: &OnProvider, run: &Path) {
    stop_hosts(run);
    wait_for("the stopped chats' environments to go", || {
        p.left().0.is_empty()
    });
    let (environments, snapshots) = p.left();
    assert_eq!(environments, Vec::<String>::new());
    assert_eq!(snapshots, Vec::<String>::new());
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["environments"], json!([]), "{place}");
    assert_eq!(place.get("snapshot"), None, "{place}");
}

/// Fails unless the provider holds no environment and one snapshot, the one run's run.json records
/// for its asks, with no environment, once the hosts of run's conversations stopped.
fn kept_only_the_snapshot(p: &OnProvider, run: &Path) {
    stop_hosts(run);
    wait_for("the stopped chats' environments to go", || {
        p.left().0.is_empty()
    });
    let (environments, snapshots) = p.left();
    assert_eq!(environments, Vec::<String>::new());
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["environments"], json!([]), "{place}");
    assert_eq!(snapshots.len(), 1, "{snapshots:?}");
    assert!(place["snapshot"].is_string(), "{place}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn test_gaps_on_a_provider_says_the_reviews_environment_lacks_the_go_the_repository_names() {
    let base = [
        (".go-version", "1.21.5\n"),
        ("go.mod", GO_MOD),
        ("prices/prices.go", PRICES),
    ];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment("true", "true")),
    );
    agent(&p.w, "");
    p.w.fake_go("1.99.1", &[]);
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    let run = reviewed(&p.review());
    assert_eq!(
        read_json(&run.join("test_gaps.json"))["reason"],
        "The Go code at the repository's root needs Go 1.21.5, as the repository's .go-version says, and the review's environment on the provider has Go 1.99.1 but not Go 1.21.5; the image the repository's environment file names needs it."
    );
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn test_gaps_on_a_provider_gets_the_coverage_go_test_writes_in_its_scratch_folder() {
    let base = [
        ("go.mod", GO_MOD),
        ("prices/prices.go", PRICES),
        (
            "prices/prices_test.go",
            "package prices\n\nimport \"testing\"\n\nfunc TestClamp(t *testing.T) {\n\tClamp(1)\n}\n",
        ),
    ];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment("true", "true")),
    );
    agent(&p.w, "");
    // A go that answers as Go 1.99.1 would in the environment, whose paths it prints, and writes the
    // coverage profile go test is asked for, in the folder that must already be there.
    p.w.fake(
        "go",
        r#"case "$1" in
  env) [ "$2" = GOWORK ] && echo; echo go1.99.1 ;;
  list) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${here#$root}/prices\", \"GoFiles\": [\"prices.go\"]}" ;;
  test)
    for arg; do case "$arg" in -coverprofile=*) profile="${arg#-coverprofile=}" ;; esac; done
    printf 'mode: set\nexample.com/shop/prices/prices.go:4.23,5.13 1 1\nexample.com/shop/prices/prices.go:5.13,7.3 1 0\nexample.com/shop/prices/prices.go:8.2,8.10 1 1\n' > "$FAKE_PROVIDER_ROOT$profile" || exit 1
    echo '{"Action": "output", "Package": "example.com/shop/prices", "Output": "coverage: 66.7% of statements\n"}'
    echo '{"Action": "pass", "Package": "example.com/shop/prices"}' ;;
esac"#,
    );
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    let run = reviewed(&p.review());
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(gaps["measured"], true, "{gaps}");
    assert!(
        gaps["lines"]
            .as_array()
            .unwrap()
            .contains(&json!({"path": "prices/prices.go", "line": 6, "status": "not_run"})),
        "{gaps}"
    );
}

/// A Go PR on the fake provider whose go answers as Go 1.99.1 would in the environment and, once
/// the file marker is in the fakes' folder, or a minute passed, writes the coverage go test is asked
/// for: the PR's line 5 runs, line 6 doesn't.
fn gaps_on_a_provider(marker: &str) -> OnProvider {
    let base = [
        ("go.mod", GO_MOD),
        ("prices/prices.go", PRICES),
        (
            "prices/prices_test.go",
            "package prices\n\nimport \"testing\"\n\nfunc TestClamp(t *testing.T) {\n\tClamp(1)\n}\n",
        ),
    ];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment("true", "true")),
    );
    let marker = p.w.fakes.join(marker);
    p.w.fake(
        "go",
        &format!(
            r#"case "$1" in
  env) [ "$2" = GOWORK ] && echo; echo go1.99.1 ;;
  list) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${{here#$root}}/prices\", \"GoFiles\": [\"prices.go\"]}}" ;;
  test)
    i=0; while [ ! -e '{marker}' ] && [ $i -lt 6000 ]; do sleep 0.1; i=$((i+1)); done
    for arg; do case "$arg" in -coverprofile=*) profile="${{arg#-coverprofile=}}" ;; esac; done
    printf 'mode: set\nexample.com/shop/prices/prices.go:4.23,5.13 1 1\nexample.com/shop/prices/prices.go:5.13,7.3 1 0\nexample.com/shop/prices/prices.go:8.2,8.10 1 1\n' > "$FAKE_PROVIDER_ROOT$profile" || exit 1
    echo '{{"Action": "pass", "Package": "example.com/shop/prices"}}' ;;
esac"#,
            marker = marker.display()
        ),
    );
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    p
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn on_a_provider_the_agent_starts_before_test_gaps_ends_and_gets_test_gaps_json_once_measured() {
    // go test waits until the agent started, so the step can't end before it; the agent notes
    // whether test_gaps.json was there as it started, then waits for it, as the prompt says to look
    // again, and keeps what it read.
    let p = gaps_on_a_provider("agent-started");
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "[ -e \"$run/test_gaps.json\" ] && touch '{fakes}/early'; touch '{fakes}/agent-started'; i=0; while [ ! -e \"$run/test_gaps.json\" ] && [ $i -lt 6000 ]; do sleep 0.1; i=$((i+1)); done; cp \"$run/test_gaps.json\" '{fakes}/gaps-seen';"
        ),
    );
    let run = reviewed(&p.review());
    assert!(!p.w.fakes.join("early").exists());
    let seen = read_json(&p.w.fakes.join("gaps-seen"));
    assert_eq!(seen["measured"], true, "{seen}");
    // Mutation, after the agent, adds its limits and counts to the run's.
    assert_eq!(
        read_json(&run.join("test_gaps.json"))["lines"],
        seen["lines"]
    );
    // The facts name the agent's copy of the run directory there, and leave the head's checkout
    // to the agent, as the step runs in copies of its own.
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("\n- test_gaps.json: /whooper/run/test_gaps.json, the changed Go, JavaScript, and TypeScript lines no test ran. Whooper measures them while you review, within its 10-minute limit, and the file appears there once it is done. Read it before you write your final findings: if it isn't there yet, go on with the review and look again just before you finish; if it still isn't there, finish without it rather than wait for it.\n"),
        "{prompt}"
    );
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn on_a_provider_test_gaps_go_test_runs_before_the_agents_go_build_which_waits_for_it() {
    let Some(flock) = [
        "/usr/bin/flock",
        "/opt/homebrew/bin/flock",
        "/usr/local/bin/flock",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists()) else {
        eprintln!("no flock here, so the sandbox's go lock isn't tried");
        return;
    };
    let p = gaps_on_a_provider("never");
    std::os::unix::fs::symlink(flock, p.w.fakes.join("flock")).unwrap();
    // The image's go logs each command as it starts and ends; go test takes a second.
    let log = p.w.root().join("go.log");
    p.w.fake(
        "go",
        &format!(
            r#"echo "start $1" >> '{log}'
trap 'echo "end $1" >> "{log}"' EXIT
case "$1" in
  env) [ "$2" = GOWORK ] && echo; echo go1.99.1 ;;
  list) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${{here#$root}}/prices\", \"GoFiles\": [\"prices.go\"]}}" ;;
  test)
    sleep 1
    for arg; do case "$arg" in -coverprofile=*) profile="${{arg#-coverprofile=}}" ;; esac; done
    printf 'mode: set\nexample.com/shop/prices/prices.go:4.23,5.13 1 1\nexample.com/shop/prices/prices.go:5.13,7.3 1 0\nexample.com/shop/prices/prices.go:8.2,8.10 1 1\n' > "$FAKE_PROVIDER_ROOT$profile" || exit 1
    echo '{{"Action": "pass", "Package": "example.com/shop/prices"}}' ;;
esac"#,
            log = log.display()
        ),
    );
    // The agent builds as it starts.
    let fakes = p.w.fakes.display().to_string();
    agent(&p.w, &format!("go build ./... 2> '{fakes}/waited';"));
    let run = reviewed(&p.review());
    let lines = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    let at = |line: &str| {
        lines
            .iter()
            .position(|l| *l == line)
            .unwrap_or_else(|| panic!("{line}: {lines:?}"))
    };
    // test-gaps' go test ran first, and the agent's go build, which waited for it, after it.
    assert!(at("end test") < at("start build"), "{lines:?}");
    assert!(at("start build") < at("end build"), "{lines:?}");
    let waited = fs::read_to_string(p.w.fakes.join("waited")).unwrap();
    assert!(waited.contains("whooper: waiting"), "{waited}");
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(gaps["measured"], true, "{gaps}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn on_a_provider_test_gaps_builds_the_small_packages_go_test_needs_8_at_a_time_first() {
    let p = gaps_on_a_provider("never");
    // go lists what go test builds: prices, the changed package, imports small, which imports fmt,
    // and usesbig, which imports big, whose 1,000,001 bytes of Go source are past the warm-up's.
    let big = p.w.fakes.join("big");
    fs::create_dir_all(&big).unwrap();
    fs::write(big.join("big.go"), "x".repeat(1_000_001)).unwrap();
    let small = p.w.fakes.join("small");
    fs::create_dir_all(&small).unwrap();
    fs::write(small.join("small.go"), "x".repeat(1_000_000)).unwrap();
    let log = p.w.root().join("go.log");
    p.w.fake(
        "go",
        &format!(
            r#"case "$1" in
  env) [ "$2" = GOWORK ] && echo; echo go1.99.1 ;;
  list) case "$*" in
    *-deps*)
      echo "list $*" | grep -q ' runtime/coverage ./prices' || exit 1
      printf 'P\tfmt\ttrue\t/go/src/fmt\t\nP\truntime/coverage\ttrue\t/go/src/runtime/coverage\tfmt\n'
      printf 'P\texample.com/shop/big\tfalse\t{big}\tfmt\nF\t{big}/big.go\n'
      printf 'P\texample.com/shop/usesbig\tfalse\t/m/usesbig\texample.com/shop/big\n'
      printf 'P\texample.com/shop/small\tfalse\t{small}\tfmt\nF\t{small}/small.go\n'
      printf 'P\texample.com/shop/prices\tfalse\t/m/prices\texample.com/shop/small example.com/shop/usesbig\n' ;;
    *) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${{here#$root}}/prices\", \"GoFiles\": [\"prices.go\"]}}" ;;
  esac ;;
  build) echo "$*" >> '{log}' ;;
  test)
    echo test >> '{log}'
    for arg; do case "$arg" in -coverprofile=*) profile="${{arg#-coverprofile=}}" ;; esac; done
    printf 'mode: set\nexample.com/shop/prices/prices.go:4.23,5.13 1 1\nexample.com/shop/prices/prices.go:5.13,7.3 1 0\nexample.com/shop/prices/prices.go:8.2,8.10 1 1\n' > "$FAKE_PROVIDER_ROOT$profile" || exit 1
    echo '{{"Action": "pass", "Package": "example.com/shop/prices", "Elapsed": 1.5}}' ;;
esac"#,
            big = big.display(),
            small = small.display(),
            log = log.display()
        ),
    );
    agent(&p.w, "");
    let run = reviewed(&p.review());
    let timings = fs::read_to_string(run.join("test-gaps.log")).unwrap();
    assert_eq!(
        fs::read_to_string(&log).unwrap_or_default(),
        "build -p 8 example.com/shop/small runtime/coverage\ntest\n",
        "{timings}"
    );
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(gaps["measured"], true, "{gaps}");
    let log = timings;
    assert!(log.contains("go build warms 2 packages\n"), "{log}");
    assert!(
        log.contains("go test ran 1 test binary for 1.5s in all, the longest 1.5s (example.com/shop/prices)\n"),
        "{log}"
    );
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn on_a_provider_test_gaps_that_end_after_the_agent_still_land_in_the_run() {
    // go test waits until the agent, which saw no test_gaps.json, is about to end.
    let p = gaps_on_a_provider("agent-ending");
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "[ -e \"$run/test_gaps.json\" ] && touch '{fakes}/seen'; touch '{fakes}/agent-ending';"
        ),
    );
    let run = reviewed(&p.review());
    assert!(!p.w.fakes.join("seen").exists());
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(gaps["measured"], true, "{gaps}");
    assert!(
        gaps["lines"]
            .as_array()
            .unwrap()
            .contains(&json!({"path": "prices/prices.go", "line": 6, "status": "not_run"})),
        "{gaps}"
    );
    // The review screen shows the step as done, with what it measured.
    let shown: Value =
        serde_json::from_str(&p.w.ok(&["show", run.file_name().unwrap().to_str().unwrap()]))
            .unwrap();
    assert_eq!(shown["test_gaps"], gaps, "{shown}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn mutation_on_a_provider_measures_without_gits_merge_base_or_a_download_with_the_folders_go() {
    let base = [
        ("go.mod", GO_MOD),
        (".go-version", "1.99.1\n"),
        ("prices/prices.go", PRICES),
        (
            "prices/prices_test.go",
            "package prices\n\nimport \"testing\"\n\nfunc TestClamp(t *testing.T) {\n\tClamp(1)\n}\n",
        ),
    ];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment("true", "true")),
    );
    agent(&p.w, "");
    // go is as the review image's: Go 1.99.1 below the repository's .go-version, else its default,
    // Go 1.99.2, unless given a GOROOT. It writes the coverage go test is asked for: the PR's line 5
    // runs, line 6 doesn't. As there, where the setup kept the modules' sources but not their zips,
    // go mod download fails without the network.
    p.w.fake(
        "go",
        r#"v=${GOROOT##*/go-}
if [ -z "$GOROOT" ]; then
  v=1.99.2 d=$(pwd -P)
  while :; do
    [ -r "$d/.go-version" ] && { v=$(cat "$d/.go-version"); break; }
    [ "$d" = / ] && break
    d=$(dirname "$d")
  done
fi
case "$1" in
  version) echo "go version go$v" ;;
  mod) echo "go: module lookup disabled by GOPROXY=off" >&2; exit 1 ;;
  env) case "$2" in GOWORK) echo; echo "go$v" ;; GOROOT) echo "/usr/local/go-$v" ;; esac ;;
  list) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${here#$root}/prices\", \"GoFiles\": [\"prices.go\"]}" ;;
  test)
    for arg; do case "$arg" in -coverprofile=*) profile="${arg#-coverprofile=}" ;; esac; done
    printf 'mode: set\nexample.com/shop/prices/prices.go:4.23,5.13 1 1\nexample.com/shop/prices/prices.go:5.13,7.3 1 0\nexample.com/shop/prices/prices.go:8.2,8.10 1 1\n' > "$FAKE_PROVIDER_ROOT$profile" || exit 1
    echo '{"Action": "pass", "Package": "example.com/shop/prices"}' ;;
esac"#,
    );
    // gremlins as 0.6.0 is: it reads the changed lines from `git diff --merge-base <--diff's ref>`
    // in the folder it starts in, then runs go mod download before its coverage run, and fails as it
    // does when either fails. It notes whether git alone finds the merge base there, and the Go its
    // go runs in a temporary folder, where it tests each change in a copy of the module, and reports
    // the line it saw added as a surviving change.
    let seen = p.w.root().join("gremlins-seen");
    p.w.fake(
        "gremlins",
        &format!(
            r#"while [ $# -gt 0 ]; do case "$1" in --diff) ref="$2"; shift ;; --output) out="$2"; shift ;; esac; shift; done
{{ git rev-parse --is-shallow-repository; git merge-base "$ref" HEAD >/dev/null 2>&1 && echo found || echo none; }} > '{seen}'
diff=$(git diff --merge-base "$ref" 2>&1) || {{ echo "ERROR: an error occured while calling git diff: exit status 128" >&2; exit 1; }}
# As gremlins 0.7 asks.
[ "$(git -C . diff --relative --merge-base "$ref")" = "$diff" ] || {{ echo "ERROR: 0.7's git diff differs" >&2; exit 1; }}
case "$diff" in *'+	if n > 100 {{'*) ;; *) echo "ERROR: no change" >&2; exit 1 ;; esac
go mod download || {{ echo "ERROR: failed to gather coverage: impossible to download modules: exit status 1" >&2; exit 1; }}
copy=$(mktemp -d) && (cd "$copy" && go version) >> '{seen}' && rm -rf "$copy" || exit 1
echo '{{"files": [{{"file_name": "prices.go", "mutations": [{{"type": "CONDITIONALS_BOUNDARY", "status": "LIVED", "line": 5, "column": 7}}]}}]}}' > "$FAKE_PROVIDER_ROOT$out""#,
            seen = seen.display()
        ),
    );
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    let run = reviewed(&p.review());
    // The environment's repository is shallow, so git alone finds no merge base there; and a change
    // tested in a temporary folder runs the .go-version's Go, as the step's go test does.
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        "true\nnone\ngo version go1.99.1\n"
    );
    let gaps = read_json(&run.join("test_gaps.json"));
    assert!(
        gaps["lines"]
            .as_array()
            .unwrap()
            .contains(&json!({"path": "prices/prices.go", "line": 5,
            "status": "survived", "change": "`>` to `>=`"})),
        "{gaps}"
    );
    assert_eq!(gaps["summary"]["survived"], 1, "{gaps}");
}

#[test]
fn a_step_whose_user_isnt_kept_from_the_agents_login_runs_nothing_in_the_sandbox_and_says_why() {
    let base = [
        ("go.mod", GO_MOD),
        ("prices/prices.go", PRICES),
        (
            "prices/prices_test.go",
            "package prices\n\nimport \"testing\"\n\nfunc TestClamp(t *testing.T) {\n\tClamp(1)\n}\n",
        ),
    ];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment("true", "true")),
    );
    agent(&p.w, "");
    let root = p.w.root().display().to_string();
    p.w.fake(
        "go",
        &format!("echo \"$(pwd) $*\" >> '{root}/go-ran'; echo go1.99.1"),
    );
    // The environment's commands don't run as root, so the switch to the steps' user can't keep
    // the PR's code from the agent's login.
    p.w.fake("id", "echo 501");
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = []\n");
    let out = p.review();
    let run = reviewed(&out);
    // go ran only in the setup's environment, which asks where its module cache is.
    let ran = fs::read_to_string(p.w.root().join("go-ran")).unwrap_or_default();
    assert!(!ran.contains(".whooper-steps"), "{ran}");
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_ne!(gaps["measured"], true, "{gaps}");
    let said = texts(&run)
        .into_iter()
        .map(|(_, text)| text)
        .chain([String::from_utf8_lossy(&out.stderr).into_owned()])
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        said.contains("the test-gaps step has no environment: the step's commands run in the review's sandbox, which holds the agent's login, as a user of their own, and uid 10003 isn't kept apart there: the environment's commands don't run as root"),
        "{said}"
    );
    // test_gaps.json says why too, rather than that go is missing, which it isn't.
    let text = gaps.to_string();
    assert!(!text.contains("not on PATH"), "{text}");
    assert!(
        text.contains(
            "The test-gaps step has no environment: the step's commands run in the review's sandbox"
        ),
        "{text}"
    );
}

/// Has `devin` review on the provider: as `devin acp`, a session offering modes (such as
/// `"smart", "bypass"`), whose mode set goes in <fakes>/devin-modes and whose prompt reads
/// diff.patch, as an ACP tool call says, waits for <fakes>/go, then writes the findings in
/// <fakes>/findings.json and a log in the environment's run directory, as Devin's agent_stopped
/// ends its turn; as `devin -p`, the same files, its arguments in <fakes>/devin-once.
fn devin_review(w: &Whooper, modes: &str) {
    devin_review_doing(w, modes, r#"until [ -e "$fakes/go" ]; do sleep 0.05; done"#);
}

/// devin_review, whose session's prompt runs act, a shell command with $fakes and $run, in place of
/// its wait for <fakes>/go; act sets skip to write nothing in the run directory.
fn devin_review_doing(w: &Whooper, modes: &str, act: &str) {
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(w.fakes.join("findings.json"), findings.to_string()).unwrap();
    let read = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
        "update": {"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read",
            "rawInput": {"file_path": "RUN/diff.patch"},
            "_meta": {"cognition.ai/inferenceToolName": "read"}}}})
    .to_string()
    .replace("RUN", "'\"$WHOOPER_RUN\"'");
    let stopped = json!({"jsonrpc": "2.0", "method": "_cognition.ai/agent_stopped",
        "params": {"sessionId": "s1", "cause": "complete", "stats": {"acuCost": 1.25,
            "responseDimensions": [{"uid": "agent_messages", "kind": {"value": 3.0}}]}}})
    .to_string();
    w.fake(
        "devin",
        &format!(
            r#"fakes="${{0%/*}}"
run="$FAKE_PROVIDER_ROOT$WHOOPER_RUN"
{may_write}
write() {{ agent_may_write "$run" || return 0; cp "$fakes/findings.json" "$run/findings.json"; echo '# Log' > "$run/log.md"; }}
case "$1" in rm) exit 0 ;; esac
case " $* " in *" acp "*) ;; *)
  printf '%s\n' "$@" > "$fakes/devin-once"
  while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
  write
  echo '{{"session_id": "s", "steps": []}}' > "$FAKE_PROVIDER_ROOT$export"
  exit 0 ;;
esac
reply() {{ printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$1" "$2"; }}
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply "$id" '{{"protocolVersion":1}}' ;;
    *'"method":"session/new"'*) reply "$id" '{{"sessionId":"s1","modes":{{"currentModeId":"smart","availableModes":[{modes}]}}}}' ;;
    *'"method":"session/set_mode"'*) printf '%s\n' "$line" >> "$fakes/devin-modes"; reply "$id" '{{}}' ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{read}'
      skip=
      {act}
      [ -n "$skip" ] || write
      printf '%s\n' '{stopped}'
      reply "$id" '{{"stopReason":"end_turn"}}' ;;
  esac
done"#,
            may_write = agent_may_write(w),
            modes = modes
                .split(", ")
                .map(|m| format!(r#"{{"id":{m},"name":{m}}}"#))
                .collect::<Vec<_>>()
                .join(",")
        ),
    );
    switch_stand_ins(w);
    w.set_config("review = \"claude\"", "review = \"devin\"");
    w.set_config(
        "[agents.devin]\n",
        "[agents.devin]\nreview_level = \"full\"\n",
    );
}

/// The lines of the review's activity in each run so far.
fn activity_lines(w: &Whooper) -> Vec<String> {
    fs::read_dir(w.state.join("runs"))
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|e| {
            fs::read_to_string(e.path().join("activity.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter_map(|l| l["line"].as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A Devin review on a provider runs as a session on Devin's ACP server in the review's sandbox,
/// in bypass mode, so each tool call shows in its activity while it runs; its files come back
/// through eevee's redaction as it ends, and root then takes /workspace back from the agent's user.
#[test]
fn a_devin_review_in_the_providers_sandbox_runs_as_a_session_whose_tool_calls_show_as_it_runs() {
    let p = OnProvider::new(Some(environment("true", "true")));
    devin_review(&p.w, r#""smart", "bypass""#);
    let out = fs::File::create(p.w.root().join("out")).unwrap();
    let log = fs::File::create(p.w.root().join("log")).unwrap();
    let mut review = Started::spawn(p.command().stdout(out).stderr(log));
    let until = Instant::now() + Duration::from_secs(300);
    while !activity_lines(&p.w).contains(&"Reading diff.patch".to_string()) {
        assert!(
            Instant::now() < until,
            "no tool call in activity: {:?}\n{}",
            activity_lines(&p.w),
            fs::read_to_string(p.w.root().join("log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Mid-run: nothing has come back yet.
    assert!(!p.w.fakes.join("devin-once").exists());
    fs::write(p.w.fakes.join("go"), "").unwrap();
    let ended = ends(&mut review, 120);
    let printed = fs::read_to_string(p.w.root().join("log")).unwrap();
    assert_eq!(ended, Some(0), "{printed}");
    let run = PathBuf::from(fs::read_to_string(p.w.root().join("out")).unwrap().trim());
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes",
        "{printed}"
    );
    assert!(
        fs::read_to_string(run.join("log.md"))
            .unwrap()
            .starts_with("# Log\n")
    );
    assert!(
        fs::read_to_string(p.w.fakes.join("devin-modes"))
            .unwrap()
            .contains("\"bypass\""),
    );
    assert!(
        fs::read_to_string(run.join("transcript.jsonl"))
            .unwrap()
            .contains("agent_stopped")
    );
    // The cost line, from the stream.
    assert!(printed.contains("1.25"), "{printed}");
    // Root took /workspace back once the session ended, and the steps' copies before its prompt.
    let gave: Vec<String> = p
        .sent("exec")
        .iter()
        .filter(|e| {
            e["argv"][2]
                .as_str()
                .is_some_and(|s| s.contains("chown -R -h 0:0"))
        })
        .map(|e| e["argv"][4].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(gave, ["steps", "all"], "{printed}");
    // Each step's copies go back to that step's own user.
    let owners: Vec<Value> = p
        .sent("exec")
        .into_iter()
        .filter(|e| {
            e["argv"][2]
                .as_str()
                .is_some_and(|s| s.contains("chown -R -h 0:0"))
        })
        .map(|e| e["argv"].clone())
        .collect();
    assert!(
        owners.iter().all(|a| a.as_array().unwrap()[5..]
            .windows(2)
            .any(|w| w[0] == "test-gaps" && w[1] == "10003:10003")),
        "{owners:?}"
    );
    left_nothing(&p, &run);
}

/// Runs p's review until its activity holds line, which its agent shows while it waits for
/// <fakes>/go, then lets it end, and returns the run directory and what the review printed.
fn live_review(
    p: &OnProvider,
    command: &mut std::process::Command,
    line: &str,
) -> (PathBuf, String) {
    let out = fs::File::create(p.w.root().join("out")).unwrap();
    let log = fs::File::create(p.w.root().join("log")).unwrap();
    let mut review = Started::spawn(command.stdout(out).stderr(log));
    let until = Instant::now() + Duration::from_secs(300);
    while !activity_lines(&p.w).contains(&line.to_string()) {
        assert!(
            Instant::now() < until,
            "no tool call in activity: {:?}\n{}",
            activity_lines(&p.w),
            fs::read_to_string(p.w.root().join("log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::write(p.w.fakes.join("go"), "").unwrap();
    let ended = ends(&mut review, 120);
    let printed = fs::read_to_string(p.w.root().join("log")).unwrap();
    assert_eq!(ended, Some(0), "{printed}");
    let run = PathBuf::from(fs::read_to_string(p.w.root().join("out")).unwrap().trim());
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes",
        "{printed}"
    );
    left_nothing(p, &run);
    (run, printed)
}

/// A Claude review in the provider's sandbox runs as a session too, so its tool calls show while it
/// runs; a session has no structured output, so its prompt has it write findings.json in the run
/// directory there, which comes back, and its cost line comes from each turn's result.
#[test]
fn a_claude_review_in_the_providers_sandbox_shows_its_tool_calls_as_it_runs() {
    let p = OnProvider::new(Some(environment("true", "true")));
    agent(&p.w, r#"until [ -e "${0%/*}/go" ]; do sleep 0.05; done;"#);
    let (run, printed) = live_review(&p, &mut p.command(), "Reading diff.patch");
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("write the findings to `findings.json` in the run directory, as JSON that fits the JSON Schema in `/whooper/schemas/findings.json`"),
        "{prompt}"
    );
    assert!(!prompt.contains("structured output"), "{prompt}");
    let args = fs::read_to_string(p.w.fakes.join("claude-session-args")).unwrap();
    assert!(!args.contains("--json-schema"), "{args}");
    assert!(args.contains("auto"), "{args}");
    assert!(
        printed.contains("whooper-review: $0 in 0 minutes, 1 turns"),
        "{printed}"
    );
    assert!(
        fs::read_to_string(run.join("log.md"))
            .unwrap()
            .starts_with("# Log\n")
    );
}

/// So does a Codex review, on Codex's app-server, whose notifications the activity reads; its
/// tokens and commands come from them too.
#[test]
fn a_codex_review_in_the_providers_sandbox_shows_its_tool_calls_as_it_runs() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.set_config("review = \"claude\"", "review = \"codex\"");
    p.w.fake_codex(
        r#"until [ -e "${0%/*}/go" ]; do sleep 0.05; done
cp "${0%/*}/findings.json" "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json""#,
    );
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(p.w.fakes.join("findings.json"), findings.to_string()).unwrap();
    let mut command = p.command();
    command.env(
        "FAKE_PROVIDER_SECRET_CODEX_AUTH_JSON",
        "{\"OPENAI_API_KEY\": \"codex-5ecret-1\"}",
    );
    let (_, printed) = live_review(&p, &mut command, "Running cat /whooper/run/diff.patch");
    assert!(
        printed.contains("whooper-review: 7 input and 3 output tokens in 0 minutes, 1 commands"),
        "{printed}"
    );
}

/// A Devin review's session on a provider runs its agent as eevee's agent user (uid 10001), which
/// owns none of Whooper's mount, so the run directory there is given to it before its prompt: it
/// writes its findings there, and test gaps, which runs beside it, puts test_gaps.json there as
/// root, which the agent reads.
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn a_devin_session_on_a_provider_writes_its_run_directory_with_test_gaps_beside_it() {
    let p = gaps_on_a_provider("agent-started");
    devin_review_doing(
        &p.w,
        r#""smart", "bypass""#,
        r#"touch "$fakes/agent-started"; i=0; while [ ! -e "$run/test_gaps.json" ] && [ $i -lt 6000 ]; do sleep 0.1; i=$((i+1)); done; cp "$run/test_gaps.json" "$fakes/gaps-seen""#,
    );
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!p.w.fakes.join("devin-once").exists(), "{err}");
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes",
        "{err}"
    );
    assert_eq!(read_json(&p.w.fakes.join("gaps-seen"))["measured"], true);
    let given = fs::read_to_string(p.w.root().join("chown.log")).unwrap();
    assert!(
        given
            .lines()
            .any(|l| l.starts_with("10001:10001 ") && l.ends_with("/whooper/run")),
        "{given}"
    );
}

/// Has a Devin review on the provider whose session's prompt runs act (devin_review_doing), counting
/// its prompts in <fakes>/prompts, and returns its output and its run directory.
fn devin_review_recovering(act: &str) -> (OnProvider, Output) {
    let p = OnProvider::new(Some(environment("true", "true")));
    let count = r#"n=$(cat "$fakes/prompts" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "$fakes/prompts"; "#;
    devin_review_doing(&p.w, r#""smart", "bypass""#, &format!("{count}{act}"));
    let message = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text",
            "text": format!("I couldn't write the run folder, so here they are:\n```json\n{}\n```",
                fs::read_to_string(p.w.fakes.join("findings.json")).unwrap())}}}});
    fs::write(p.w.fakes.join("message.jsonl"), format!("{message}\n")).unwrap();
    let out = p.review();
    (p, out)
}

fn prompts(p: &OnProvider) -> String {
    fs::read_to_string(p.w.fakes.join("prompts")).unwrap_or_default()
}

/// A Devin review on a provider whose agent wrote its findings in a folder of its own, not its run
/// directory, takes them from there, saying so, without asking the agent again.
#[test]
fn a_provider_reviews_findings_written_in_the_heads_whooper_run_are_taken_from_there() {
    let (p, out) = devin_review_recovering(
        r#"mkdir -p "$FAKE_PROVIDER_ROOT/workspace/head/.whooper-run"; cp "$fakes/findings.json" "$FAKE_PROVIDER_ROOT/workspace/head/.whooper-run/findings.json"; skip=1"#,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    let run = reviewed(&out);
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    assert!(
        err.contains("the devin agent wrote its findings in /workspace/head/.whooper-run/findings.json rather than its run directory, so Whooper took them from there"),
        "{err}"
    );
    assert_eq!(prompts(&p), "1\n");
}

/// A findings.json there from before the agent started, as one the PR committed, is never taken:
/// the agent is asked for its own.
#[test]
fn a_provider_review_never_takes_findings_from_before_its_agent_started() {
    let (p, out) = devin_review_recovering(
        r#"if [ "$n" -ge 2 ]; then cp "$fakes/findings.json" "$fakes/mine.json"; else mkdir -p "$FAKE_PROVIDER_ROOT/workspace/head/.whooper-run"; f="$FAKE_PROVIDER_ROOT/workspace/head/.whooper-run/findings.json"; sed 's/approve_once_ci_passes/look_first/' "$fakes/findings.json" > "$f"; touch -t 200001010000 "$f"; skip=1; fi"#,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    let run = reviewed(&out);
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes",
        "{err}"
    );
    assert!(!err.contains("so Whooper took them from there"), "{err}");
    assert_eq!(prompts(&p), "2\n");
}

/// One whose agent gave its findings as its last message takes them from it, saying so.
#[test]
fn a_provider_reviews_findings_given_as_the_agents_last_message_are_taken_from_it() {
    let (p, out) = devin_review_recovering(r#"cat "$fakes/message.jsonl"; skip=1"#);
    let err = String::from_utf8_lossy(&out.stderr);
    let run = reviewed(&out);
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    assert!(
        err.contains("so its findings are the JSON of its last message"),
        "{err}"
    );
    assert_eq!(prompts(&p), "1\n");
}

/// One whose agent left no findings anywhere is asked once, in the same session, to write them; it
/// fails only when that doesn't give them either.
#[test]
fn a_provider_review_without_findings_asks_its_agent_once_to_write_them() {
    let (p, out) = devin_review_recovering(r#"[ "$n" -ge 2 ] || skip=1"#);
    let err = String::from_utf8_lossy(&out.stderr);
    let run = reviewed(&out);
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    assert!(
        err.contains("so Whooper asks it once to write them"),
        "{err}"
    );
    assert!(
        err.contains("the devin agent wrote its findings once asked"),
        "{err}"
    );
    assert_eq!(prompts(&p), "2\n");

    let (p, out) = devin_review_recovering("skip=1");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(
        err.contains("the devin agent wrote no findings even once asked"),
        "{err}"
    );
    assert!(err.contains("exited 0 without findings"), "{err}");
    assert_eq!(prompts(&p), "2\n");
}

/// Findings that don't fit the schema, as a review on CoreWeave wrote: a finding without its kind,
/// and one whose line is 0.
fn unfit_findings() -> String {
    json!({"status": "reviewed", "skip_reason": "", "approval": {"verdict": "look_first", "reason": "r"},
        "findings": [
            {"id": "f1", "path": "a.go", "line": 3, "side": "RIGHT", "title": "t", "draft": "d"},
            {"id": "f2", "path": "b.go", "line": 0, "side": "RIGHT", "title": "t", "draft": "d", "kind": "nit"}]})
    .to_string()
}

/// An act for devin_review_recovering whose agent writes unfit_findings in its run directory for its
/// prompts up to bad, and the findings that fit after, keeping each prompt in <fakes>/prompt<n>.
fn unfit_until(bad: u32) -> String {
    format!(
        r#"printf '%s\n' "$line" > "$fakes/prompt$n"; if [ "$n" -le {bad} ]; then agent_may_write "$run" && printf '%s' '{}' > "$run/findings.json"; skip=1; fi"#,
        unfit_findings()
    )
}

/// A Devin review on a provider whose agent wrote findings.json that doesn't fit the schema is asked
/// once, in the same session, to fix it, with every place it breaks the schema, and the review takes
/// the findings it fixed.
#[test]
fn a_provider_reviews_unfit_findings_are_fixed_once_its_agent_is_asked() {
    let (p, out) = devin_review_recovering(&unfit_until(1));
    let err = String::from_utf8_lossy(&out.stderr);
    let run = reviewed(&out);
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes",
        "{err}"
    );
    assert_eq!(prompts(&p), "2\n");
    let asked = fs::read_to_string(p.w.fakes.join("prompt2")).unwrap();
    assert!(
        asked.contains("findings.json.findings[0] lacks kind"),
        "{asked}"
    );
    assert!(
        asked.contains("findings.json.findings[1].line is below 1"),
        "{asked}"
    );
    assert!(asked.contains("Fix /whooper/run/findings.json"), "{asked}");
    assert!(
        err.contains("the devin agent's findings.json doesn't fit the schema, so Whooper asks it once to fix it: findings.json.findings[0]; findings.json.findings[1].line"),
        "{err}"
    );
    assert!(
        err.contains("the devin agent fixed its findings once asked"),
        "{err}"
    );
    assert!(!err.contains("asks it once to write them"), "{err}");
}

/// One whose findings still don't fit once asked fails, as before, naming every place they break
/// the schema, without asking again.
#[test]
fn a_provider_reviews_findings_still_unfit_once_asked_fail_the_review() {
    let (p, out) = devin_review_recovering(&unfit_until(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert_eq!(prompts(&p), "2\n");
    assert!(
        err.contains("the devin agent's findings.json still doesn't fit the schema once asked to fix it: findings.json.findings[0]; findings.json.findings[1].line"),
        "{err}"
    );
    assert!(
        err.contains("the value.findings[0] lacks kind; the value.findings[1].line is below 1"),
        "{err}"
    );
    assert!(
        err.contains("the review run's findings.json does not fit the schema"),
        "{err}"
    );
}

/// A review without a session, here `devin -p` as Devin's ACP server offers no bypass mode, can't
/// ask its agent, so its unfit findings fail the review as before, naming every place, and none is
/// dropped to make them fit.
#[test]
fn a_review_without_a_session_fails_on_unfit_findings_naming_every_place() {
    let p = OnProvider::new(Some(environment("true", "true")));
    devin_review(&p.w, r#""smart""#);
    fs::write(p.w.fakes.join("findings.json"), unfit_findings()).unwrap();
    let out = p.review();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(p.w.fakes.join("devin-once").exists(), "{err}");
    assert!(!err.contains("asks it once to fix it"), "{err}");
    assert!(
        err.contains("the value.findings[0] lacks kind; the value.findings[1].line is below 1"),
        "{err}"
    );
    assert!(
        err.contains("the review run's findings.json does not fit the schema"),
        "{err}"
    );
    let kept: Vec<_> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("findings.invalid.json").is_file())
        .collect();
    assert_eq!(kept.len(), 1, "{err}");
}

/// A session Devin's ACP server can't run there, as one that offers no bypass mode, leaves the
/// review to `devin -p`, as before sessions, saying so.
#[test]
fn a_devin_review_whose_session_cant_start_on_a_provider_runs_once_saying_so() {
    let p = OnProvider::new(Some(environment("true", "true")));
    devin_review(&p.w, r#""smart""#);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "the devin agent's session didn't start in the review's environment, so it runs once"
        ),
        "{err}"
    );
    assert!(p.w.fakes.join("devin-once").exists(), "{err}");
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    assert!(
        fs::read_to_string(run.join("log.md"))
            .unwrap()
            .starts_with("# Log\n")
    );
    left_nothing(&p, &run);
}

/// Without the review's sandbox, here one whose start command failed there the first time, a Devin
/// review on a provider runs `devin -p` in an environment of its own: eevee runs a session there
/// only with session carry.
#[test]
fn a_devin_review_in_an_environment_of_its_own_on_a_provider_runs_once() {
    let p = OnProvider::new(Some(environment(
        "true",
        "[ -e \"$WHOOPER_TEST_ROOT/started\" ] || { : > \"$WHOOPER_TEST_ROOT/started\"; exit 3; }",
    )));
    rooted(&p);
    devin_review(&p.w, r#""smart", "bypass""#);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the review's sandbox didn't open"), "{err}");
    assert!(p.w.fakes.join("devin-once").exists(), "{err}");
    assert!(!p.w.fakes.join("devin-modes").exists());
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
}

/// Stops the fake provider's environment the command runs in, as CoreWeave stops a sandbox that ran
/// out of memory: with its meta.json gone, every request about it is `not_found`. With a name, only
/// the first time a stand-in runs this, which leaves that name beside it.
fn stop_sandbox(once: Option<&str>) -> String {
    let stop = r#"rm -f "$FAKE_PROVIDER_ROOT/../meta.json""#;
    match once {
        Some(name) => {
            format!("[ -e \"${{0%/*}}/{name}\" ] || {{ touch \"${{0%/*}}/{name}\"; {stop}; }}")
        }
        None => stop.to_string(),
    }
}

/// A review of a Go change on the fake provider whose go test runs go_test first, then leaves
/// `gaps-ran` beside it, and whose agent runs agent_runs first, each a line of sh, and whose start
/// command notes each sandbox it runs in, in the test's `starts`.
fn sandbox_review(go_test: &str, agent_runs: &str) -> OnProvider {
    sandbox_review_starting(go_test, agent_runs, "")
}

/// sandbox_review, whose start command then runs start, a line of sh.
fn sandbox_review_starting(go_test: &str, agent_runs: &str, start: &str) -> OnProvider {
    let base = [("go.mod", GO_MOD), ("prices/prices.go", PRICES)];
    let p = OnProvider::of(
        &base,
        &over(&base, &[("prices/prices.go", PRICES_PR)]),
        Some(environment(
            "true",
            &format!("pwd -P >> \"$WHOOPER_TEST_ROOT/starts\"\n{start}"),
        )),
    );
    rooted(&p);
    agent(&p.w, agent_runs);
    p.w.fake(
        "go",
        &format!(
            r#"case "$1" in
  env) [ "$2" = GOWORK ] && echo; echo go1.99.1 ;;
  list) here=$(pwd -P); root=$(cd "$FAKE_PROVIDER_ROOT" && pwd -P); echo "{{\"ImportPath\": \"example.com/shop/prices\", \"Dir\": \"${{here#$root}}/prices\", \"GoFiles\": [\"prices.go\"]}}" ;;
  test) {go_test}; touch "${{0%/*}}/gaps-ran"; echo '{{"Action": "pass", "Package": "example.com/shop/prices"}}' ;;
esac"#
        ),
    );
    // Without the connections step, whose commands, as the fake provider runs them, would go on
    // writing in a stopped sandbox's folder after its delete.
    p.w.set_config("sessions = 1\n", "sessions = 1\nskip = [\"connections\"]\n");
    p
}

/// The phase of each environment the review asked the provider for.
fn phases(p: &OnProvider) -> Vec<String> {
    p.sent("create")
        .iter()
        .map(|c| c["labels"]["phase"].as_str().unwrap().to_string())
        .collect()
}

/// The lines of what the review said, on its error output and in activity.jsonl.
fn said(out: &Output, run: Option<&Path>) -> String {
    let activity = run.map_or(String::new(), |run| {
        fs::read_to_string(run.join("activity.jsonl")).unwrap_or_default()
    });
    format!("{}\n{activity}", String::from_utf8_lossy(&out.stderr))
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn a_sandbox_stopped_as_it_opens_is_replaced_before_test_gaps_and_the_agent_use_it() {
    // The first sandbox's start command stops it, once, as it opens.
    let stop = r#"[ -e "$WHOOPER_TEST_ROOT/stopped" ] || { touch "$WHOOPER_TEST_ROOT/stopped"; rm -f "$FAKE_PROVIDER_ROOT/../meta.json"; }"#;
    let p = sandbox_review_starting("true", "", stop);
    let out = p.review();
    let run = reviewed(&out);
    let said = said(&out, Some(&run));
    assert!(
        said.contains("the provider's sandbox stopped as it opened; starting a new one"),
        "{said}"
    );
    assert_eq!(phases(&p), ["setup", "sandbox", "sandbox"]);
    // test-gaps, which ran only in the new sandbox, measured, and nothing ran into the stopped one.
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_eq!(gaps["measured"], true, "{gaps}");
    assert!(!said.contains("stopped during"), "{said}");
    assert!(run.join("findings.json").is_file());
    left_nothing(&p, &run);
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn a_sandbox_the_provider_stops_during_test_gaps_is_replaced_and_the_agent_runs_in_the_new_one() {
    let p = sandbox_review(
        &stop_sandbox(Some("stopped")),
        // The agent beside test-gaps runs until its go test stopped the sandbox.
        "while [ ! -e \"${0%/*}/stopped\" ]; do sleep 0.2; done; sleep 1; echo \"$FAKE_PROVIDER_ROOT\" > \"${0%/*}/agent-root\";",
    );
    let out = p.review();
    let run = reviewed(&out);
    // test-gaps measured nothing, saying why.
    let gaps = read_json(&run.join("test_gaps.json"));
    assert_ne!(gaps["measured"], true, "{gaps}");
    assert!(
        gaps["reason"]
            .as_str()
            .unwrap()
            .contains("the provider's sandbox stopped during this step"),
        "{gaps}"
    );
    let said = said(&out, Some(&run));
    assert!(
        said.contains("the provider's sandbox stopped during test-gaps; starting a new one"),
        "{said}"
    );
    // A second sandbox opened from the same snapshot, with the start command run there too, and
    // the agent ran in it and found what it found.
    let created = p.sent("create");
    assert_eq!(phases(&p), ["setup", "sandbox", "sandbox"]);
    assert_eq!(
        created[1]["definition"]["from_snapshot"],
        created[2]["definition"]["from_snapshot"]
    );
    let starts = fs::read_to_string(p.w.root().join("starts")).unwrap();
    assert_eq!(starts.lines().count(), 2, "{starts}");
    // Each path names its environment's folder, envs/<id>.
    let env_of = |path: &str| {
        path.split("/envs/")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .to_string()
    };
    let agent_root = fs::read_to_string(p.w.fakes.join("agent-root")).unwrap();
    let sandboxes: Vec<String> = starts.lines().map(env_of).collect();
    assert_ne!(sandboxes[0], sandboxes[1]);
    assert_eq!(env_of(agent_root.trim()), sandboxes[1], "{starts}");
    assert!(run.join("findings.json").is_file());
    left_nothing(&p, &run);
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn an_agent_whose_sandbox_the_provider_stops_starts_again_once_in_a_new_one() {
    // The agent stops the sandbox once test-gaps' go test, beside it, ran there.
    let p = sandbox_review(
        "true",
        &format!(
            "while [ ! -e \"${{0%/*}}/gaps-ran\" ]; do sleep 0.2; done; {};",
            stop_sandbox(Some("stopped"))
        ),
    );
    let out = p.review();
    let run = reviewed(&out);
    // The test-gaps or connections step beside it may be the first to run into the stopped
    // sandbox, which the line names.
    let said = said(&out, Some(&run));
    assert!(
        said.lines()
            .any(|l| l.contains("the provider's sandbox stopped during ")
                && l.contains("; starting a new one")),
        "{said}"
    );
    assert_eq!(phases(&p), ["setup", "sandbox", "sandbox"]);
    assert!(run.join("findings.json").is_file());
    left_nothing(&p, &run);
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "eevee's check of the steps' user reads /proc, where the fake provider's commands all run as this test's user"
)]
fn a_sandbox_the_provider_stops_twice_fails_the_review_saying_so() {
    let p = sandbox_review(
        &stop_sandbox(Some("stopped")),
        &format!(
            "while [ ! -e \"${{0%/*}}/gaps-ran\" ]; do sleep 0.2; done; {};",
            stop_sandbox(None)
        ),
    );
    let out = p.review();
    assert!(!out.status.success());
    let run = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let failure = fs::read_to_string(run.join("failure.txt")).unwrap_or_default();
    assert!(
        failure.contains("the provider's sandbox stopped during the agent step (the provider gives no reason; it is often out of memory: raise work_resources in the repo's environment file)"),
        "{failure}\n{}",
        said(&out, Some(&run))
    );
    left_nothing(&p, &run);
}

#[test]
fn the_agent_starts_within_seconds_of_the_setup_when_the_stores_archives_fit_the_sandboxs_memory() {
    // A review from a dependency store, whose sandbox unpacks the store's archives before the agent
    // and the steps beside it start there: on its disk, here 8 s, as 4.7 GB of a work repo's took
    // 88 to 237 s on CoreWeave, against seconds in memory.
    let p = OnProvider::of(
        &[("a.txt", "1\n"), ("app/deps.lock", "v1\n")],
        &[("a.txt", "2\n")],
        Some(crate::stores::with_store(&[])),
    );
    crate::stores::build(&p);
    p.w.fake(
        "tar",
        "case \" $* \" in *\"/var/tmp/\"*) sleep 8 ;; esac\nexec /usr/bin/tar \"$@\"",
    );
    agent(&p.w, "true;");
    let run = reviewed(&p.review());
    let at = |step: &str, event: &str| -> i64 {
        fs::read_to_string(run.join("activity.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|e| e["step"] == step && e["event"] == event)
            .and_then(|e| e["at"].as_i64())
            .unwrap_or_else(|| panic!("no {step} {event}"))
    };
    // The archives, a few bytes, fit a quarter of the sandbox's 32 GiB, so they unpack in memory.
    let waited = at("agent", "start") - at("setup", "end");
    assert!(waited <= 4, "the agent started {waited} s after the setup");
}
