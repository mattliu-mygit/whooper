//! A throwaway Whooper for black-box tests: a made-up config, a state folder, and fake gh, slackdump,
//! claude, devin, and curl on PATH that fail unless a test says otherwise, so no test reaches GitHub,
//! Slack, a model, or the web.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

pub const LOGIN: &str = "sam-example";

/// A fake curl for the description's image downloads (src/description.rs): saves each call's
/// arguments in curl-calls, and for each -o <file> <url> writes the file and the --write-out line as
/// curl would, by what the address holds: not-image answers an HTML page, missing a 404, huge passes
/// the size cap, badge is an SVG, and any other address is a PNG whose bytes are "PNG:<url>".
pub const FAKE_CURL: &str = r#"dir="${0%/*}"
printf '%s\n' "$*" >> "$dir/curl-calls"
n=0
while [ $# -gt 0 ]; do
  if [ "$1" = -o ]; then
    file="$2"; url="$3"; shift 3
    case "$url" in
      *not-image*) printf '<html>' > "$file"; printf '%s\t0\t200\ttext/html; charset=utf-8\t\n' "$n" ;;
      *missing*) printf 'Not Found' > "$file"; printf '%s\t0\t404\ttext/plain\t\n' "$n" ;;
      *huge*) printf '%s\t63\t200\timage/png\tMaximum file size exceeded\n' "$n" ;;
      *badge*) printf '<svg/>' > "$file"; printf '%s\t0\t200\timage/svg+xml\t\n' "$n" ;;
      *) printf 'PNG:%s' "$url" > "$file"; printf '%s\t0\t200\timage/png\t\n' "$n" ;;
    esac
    n=$((n+1))
  else
    shift
  fi
done"#;

/// A fake slackdump. A dump writes the channel it names, or the thread as <channel>:<ts>, to
/// <channel>.json or <channel>-<ts>.json from dump-<that name> beside the fake, else from dump.json. A search writes slackdump.sqlite with a SEARCH_MESSAGE table as slackdump's, its rows
/// from search.sql beside the fake when there is one. A list users writes users-T0000000.json in the
/// folder it runs in, from users.json beside the fake, else no users. Each call adds its arguments to
/// slackdump-calls.
pub const FAKE_SLACKDUMP: &str = r#"dir="${0%/*}" cmd="$1"
printf '%s\n' "$*" >> "$dir/slackdump-calls"
if [ "$cmd" = list ]; then
  if [ -f "$dir/users.json" ]; then cp "$dir/users.json" users-T0000000.json; else echo '[]' > users-T0000000.json; fi
  exit 0
fi
while [ $# -gt 1 ]; do [ "$1" = -o ] && out="$2"; shift; done
mkdir -p "$out"
if [ "$cmd" = search ]; then
  sqlite3 "$out/slackdump.sqlite" "CREATE TABLE SEARCH_MESSAGE (ID INTEGER PRIMARY KEY, CHUNK_ID INTEGER NOT NULL DEFAULT 1, CHANNEL_ID TEXT NOT NULL, CHANNEL_NAME TEXT, TS TEXT NOT NULL, TXT TEXT, IDX INTEGER NOT NULL DEFAULT 0, DATA BLOB NOT NULL);" || exit 1
  [ ! -f "$dir/search.sql" ] || sqlite3 "$out/slackdump.sqlite" < "$dir/search.sql"
  sqlite3 "$out/slackdump.sqlite" "PRAGMA journal_mode=WAL;" > /dev/null || exit 1
else
  name=$(printf %s "$1" | tr : -)
  if [ -f "$dir/dump-$name.json" ]; then cp "$dir/dump-$name.json" "$out/$name.json"
  else cp "$dir/dump.json" "$out/$name.json"; fi
fi"#;

pub const CONFIG: &str = r#"
[user]
name = "Sam"
github_login = "sam-example"

[github]
orgs = ["example-org", "sample-org"]
review_bots = [{ login = "ci-review-bot", label = "the CI review bot" }]

[slack]
workspace_url = "https://example.slack.com"
user_id = "U0000000000"
ask_channel = "C0000000001"
slackdump_workspace = "example"

[jobs]
review = "claude"
poll = "claude"

[agents.claude]
review_model = "review-model"
poll_model = "poll-model"
budget_usd = 15

[agents.devin]
review_model = "devin-review-model"
poll_model = "devin-poll-model"

[review]
timeout_minutes = 45
# One session, so a test runs one review agent unless it sets more (tests/blackbox/sessions.rs).
sessions = 1
skills = ["review-skill", "language-skill"]
# Keeps no review's sandbox for its follow-ups, so a test's provider is empty once its review
# ended, unless it sets one (tests/blackbox/kept.rs).
sandbox_keep_minutes = 0

# Skills from the home folder only, so no test fetches the public skills repository.
[skills]
repo = ""
local_dir = "~/.claude/skills"

# A round polls once: none of its reviews runs the 15 minutes a check beside them waits for, and a test
# that needs one moves <state>/next-check.
[schedule]
interval_minutes = 15
start = "00:00"
end = "23:59"
days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
notify = "notify.sh"

# No fix agent starts after a review unless a test turns it on (tests/blackbox/auto_fixes.rs).
[fixes]
auto = false

[repos."example-org/example-repo"]
notes = "notes.md"

[repos."sample-org/plain-repo"]
"#;

pub struct Whooper {
    /// The throwaway folder, kept only so TempDir deletes it when the test drops the Whooper.
    #[allow(dead_code)]
    pub tmp: tempfile::TempDir,
    /// The commands' TMPDIR, beside the throwaway folder rather than in it, as the user's is: a round
    /// deletes old go-build folders there. Spelled as the system spells it, /private/var/... on macOS,
    /// as the folder is, so go names a file there by its shorter path from a folder in the throwaway
    /// folder, ../../../../.tmpX/..., as it does a review's tmp/ from head/.
    pub temp: tempfile::TempDir,
    pub fakes: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub home: PathBuf,
    limit: TimeLimit,
}

/// How long a black-box test may run, from its Whooper::new, before TimeLimit kills its processes;
/// WHOOPER_TEST_SECONDS sets another. The slowest tests took up to 41 seconds with 4 test threads at
/// a load average near 25 (ask_provider, env_reviews, gaps; 2026-12-23), so 300 leaves room for a
/// loaded Mac and still stops a hang long before the 17 minutes one ask_provider test once waited.
const TEST_SECONDS: u64 = 300;

/// A black-box test's time limit. libtest has none, so one test waiting on a process that never ends
/// would stall the whole run. Past the limit, a thread kills each process whose command line or
/// environment names the test's folder, which ends the test's waits on them, and says so in the
/// test's output; dropping the Whooper then fails the test. Other tests go on. It cannot stop a test
/// that waits on no process, such as a loop of its own, nor kill what running_in cannot see.
struct TimeLimit {
    done: Option<mpsc::Sender<()>>,
    passed: Arc<AtomicBool>,
    seconds: u64,
}

impl TimeLimit {
    fn start(root: &Path) -> TimeLimit {
        let seconds = std::env::var("WHOOPER_TEST_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(TEST_SECONDS);
        let (done, wait) = mpsc::channel::<()>();
        let passed = Arc::new(AtomicBool::new(false));
        let (root, flag) = (root.to_path_buf(), passed.clone());
        // Named for the test, so its output, which libtest captures, says which test ran out.
        let test = std::thread::current()
            .name()
            .unwrap_or("the test")
            .to_string();
        std::thread::spawn(move || {
            if wait.recv_timeout(Duration::from_secs(seconds))
                != Err(mpsc::RecvTimeoutError::Timeout)
            {
                return;
            }
            flag.store(true, Ordering::SeqCst);
            eprintln!("{test} ran past its {seconds}-second limit; killing its processes:");
            for _ in 0..10 {
                let left = running_in(&root);
                if left.is_empty() {
                    break;
                }
                let pids: Vec<String> = left.iter().map(i32::to_string).collect();
                if let Ok(named) = Command::new("ps")
                    .args(["-ww", "-o", "pid=,command=", "-p", &pids.join(",")])
                    .output_locked()
                {
                    eprint!("{}", String::from_utf8_lossy(&named.stdout));
                }
                for pid in left {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        TimeLimit {
            done: Some(done),
            passed,
            seconds,
        }
    }

    /// Ends the limit, and says whether the test ran past it.
    fn end(&mut self) -> bool {
        self.done.take();
        self.passed.load(Ordering::SeqCst)
    }
}

/// Writes body as an executable shell script at path. On macOS, /bin/sh only starts bash in its POSIX
/// mode, so the script starts bash --posix itself, which saves a program start: on a Mac whose security
/// software checks each program that starts, a call to a fake takes about 9 ms instead of 26. The
/// script goes in a file of its own that replaces path whole: Linux refuses to start a program whose
/// file is open for writing, and to open one for writing while it runs ("Text file busy"), as a
/// test that changes a fake while Whooper runs it would.
pub fn script(path: &Path, body: &str) {
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    let file = tempfile::Builder::new()
        .prefix(".script-")
        .permissions(fs::Permissions::from_mode(0o755))
        .tempfile_in(folder)
        .unwrap()
        .into_temp_path();
    fs::write(&file, format!("#!/bin/bash --posix\n{body}\n")).unwrap();
    file.persist(path).unwrap();
}

/// What each agent CLI prints for --version, as the real one does, at the oldest version eevee runs,
/// which reads it before every run.
const VERSIONS: [(&str, &str); 3] = [
    ("claude", "2.1.314 (Claude Code)"),
    ("codex", "codex-cli 0.162.1"),
    ("devin", "devin 3000.11.234 (0123abc)"),
];

/// body for the fake name: an agent CLI's answers --version first.
fn stand_in(name: &str, body: &str) -> String {
    match VERSIONS.iter().find(|(cli, _)| *cli == name) {
        Some((_, version)) => {
            format!("if [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n{body}")
        }
        None => body.to_string(),
    }
}

/// A stand-in for `devin -p` that runs as Devin 3000.11.234 does for each command in fakes/commands:
/// first its config's PreToolUse hooks, where one that exits 2 refuses the call and the run goes on;
/// then a command a deny rule names ends the run with no answer, and one an allow rule names runs;
/// and else its PermissionRequest hooks, where one that exits 2 refuses it, or the run ends with no
/// answer, as no one is there to approve it. It writes fakes/calls, one line a call, saves its
/// config in fakes/config.json, and answers with fakes/devin-answer in answer.md.
const DEVIN_PRINT: &str = r#"use strict;
use JSON::PP;
(my $fakes = $0) =~ s{/[^/]*$}{};
exit 0 if $ARGV[0] eq 'rm';
my %arg;
for my $i (0 .. $#ARGV - 1) { $arg{$ARGV[$i]} = $ARGV[$i + 1] if $ARGV[$i] =~ /\A--/ }
sub slurp { local $/; open my $f, '<', $_[0] or die "$_[0]: $!"; <$f> }
sub spew { open my $f, '>', $_[0] or die "$_[0]: $!"; print $f $_[1]; close $f }
my $text = slurp($arg{'--config'});
spew("$fakes/config.json", $text);
my $config = decode_json($text);
open my $calls, '>>', "$fakes/calls" or die;
$calls->autoflush(1);
sub hooks {
  my ($event, $input) = @_;
  for my $group (@{$config->{hooks}{$event} || []}) {
    # Perl's empty pattern is the last one that matched, so an empty matcher is tested apart.
    next unless $group->{matcher} eq '' || 'exec' =~ /$group->{matcher}/;
    for my $hook (@{$group->{hooks}}) {
      spew("$fakes/hook-in", encode_json({hook_event_name => $event, tool_name => 'exec', tool_input => $input}));
      system('sh', '-c', "{ $hook->{command}\n} < '$fakes/hook-in' 2> '$fakes/hook-err'");
      if ($? >> 8 == 2) { (my $why = slurp("$fakes/hook-err")) =~ s/\s+\z//; return $why }
    }
  }
  return undef;
}
sub names {
  my ($kind, $command) = @_;
  return grep { /\AExec\((.*)\)\z/ && index("$command ", "$1 ") == 0 } @{$config->{permissions}{$kind} || []};
}
for my $command (split /\n/, slurp("$fakes/commands")) {
  my $input = {command => $command};
  if (defined(my $why = hooks('PreToolUse', $input))) { print $calls "$command: refused: $why\n"; next }
  if (names('deny', $command)) { print $calls "$command: denied\n"; exit 0 }
  if (names('allow', $command)) { print $calls "$command: ran\n"; next }
  if (defined(my $why = hooks('PermissionRequest', $input))) { print $calls "$command: refused: $why\n"; next }
  print STDERR "warning: rejected a tool call that requires confirmation. Running in non-interactive mode.\n";
  exit 0;
}
spew('answer.md', slurp("$fakes/devin-answer"));
spew($arg{'--export'}, '{"session_id": "s1", "steps": []}');
"#;

/// The first line of a claude stand-in after fake_claude, which has a session run CLAUDE_SESSION.
pub const CLAUDE_SESSION_FIRST: &str = "case \" $* \" in *' --input-format '*) exec perl \"${0%/*}/claude-session.pl\" \"$@\" ;; esac\n";

/// A stand-in for Claude Code's session (`claude --print --input-format stream-json ...`), which a
/// review in a provider's sandbox runs as: it answers every control request, and each user message
/// with an init line, a Read of the run directory's diff.patch, then claude-review.sh beside it,
/// given the message's text on its stdin and Claude's arguments; then it writes result.json's structured_output, if any,
/// to findings.json in the run directory there, as the prompt asks, and ends the turn with the
/// rest of result.json. Its arguments go in claude-session-args beside it.
pub const CLAUDE_SESSION: &str = r#"use strict;
use JSON::PP;
$| = 1;
my $json = JSON::PP->new->canonical;
(my $fakes = $0) =~ s{/[^/]*$}{};
my $root = defined $ENV{FAKE_PROVIDER_ROOT} ? $ENV{FAKE_PROVIDER_ROOT} : '';
my ($sid) = map { /^--(?:session-id|resume)=(.*)/ ? $1 : () } @ARGV;
sub out { print $json->encode($_[0]) . "\n"; }
sub slurp { open(my $f, '<', $_[0]) or return ''; local $/; my $t = <$f>; return $t; }
open(my $args, '>', "$fakes/claude-session-args"); print $args join("\n", @ARGV) . "\n"; close $args;
while (my $line = <STDIN>) {
  my $m = eval { $json->decode($line) } or next;
  my $type = defined $m->{type} ? $m->{type} : '';
  if ($type eq 'control_request') {
    out({type => 'control_response', response => {subtype => 'success', request_id => $m->{request_id}, response => {}}});
    next;
  }
  next unless $type eq 'user';
  my $content = $m->{message}{content};
  my $text = ref $content ? join('', map { defined $_->{text} ? $_->{text} : '' } @$content) : $content;
  my $run = defined $ENV{WHOOPER_RUN} ? $ENV{WHOOPER_RUN} : '';
  out({type => 'system', subtype => 'init', session_id => $sid});
  out({type => 'assistant', parent_tool_use_id => undef, session_id => $sid,
       message => {role => 'assistant', content => [{type => 'tool_use', id => 'read-1', name => 'Read', input => {file_path => "$run/diff.patch"}}]}});
  open(my $sh, '|-', 'sh', "$fakes/claude-review.sh", @ARGV) or die "claude-review.sh: $!";
  print $sh $text;
  close $sh;
  my $result = $json->decode(slurp("$fakes/result.json"));
  my $found = delete $result->{structured_output};
  if (defined $found && length $run) {
    open(my $f, '>', "$root$run/findings.json") or die "findings.json: $!";
    print $f $json->encode($found);
    close $f;
  }
  $result->{result} = 'Done.';
  $result->{session_id} = $sid;
  out($result);
}
"#;

/// A stand-in for `codex app-server`: it answers initialize and thread/start, and each turn/start
/// with the turn's start, a command that reads the run directory's diff.patch, which runs
/// codex-review.sh beside it, then the command's end, 7 input and 3 output tokens, a message, and
/// the turn's end. Its arguments go in codex-args beside it.
pub const CODEX_APP_SERVER: &str = r#"use strict;
use JSON::PP;
$| = 1;
my $json = JSON::PP->new->canonical;
(my $fakes = $0) =~ s{/[^/]*$}{};
sub out { print $json->encode($_[0]) . "\n"; }
open(my $args, '>', "$fakes/codex-args"); print $args join("\n", @ARGV) . "\n"; close $args;
my $n = 0;
while (my $line = <STDIN>) {
  my $m = eval { $json->decode($line) } or next;
  my $method = defined $m->{method} ? $m->{method} : '';
  if ($method eq 'initialize') {
    out({id => $m->{id}, result => {userAgent => 'codex-cli/0.162.1', platformFamily => 'unix', platformOs => 'linux', codexHome => '/codex'}});
  } elsif ($method eq 'thread/start') {
    out({id => $m->{id}, result => {thread => {id => 'thread-1', status => {type => 'idle'}, turns => []}, model => 'm', cwd => '/'}});
  } elsif ($method eq 'turn/start') {
    $n++;
    my %at = (threadId => 'thread-1', turnId => "turn-$n");
    my $turn = {id => "turn-$n", items => [], status => 'inProgress'};
    out({method => 'turn/started', params => {threadId => 'thread-1', turn => $turn}});
    out({id => $m->{id}, result => {turn => $turn}});
    my $read = {type => 'commandExecution', id => "read-$n", command => "/bin/bash -lc 'cat $ENV{WHOOPER_RUN}/diff.patch'",
                commandActions => [], cwd => '/', status => 'inProgress'};
    out({method => 'item/started', params => {%at, item => $read}});
    system('sh', "$fakes/codex-review.sh");
    out({method => 'item/completed', params => {%at, item => {%$read, status => 'completed', exitCode => 0}}});
    out({method => 'thread/tokenUsage/updated', params => {%at, tokenUsage => {
      last => {inputTokens => 7, cachedInputTokens => 0, outputTokens => 3},
      total => {inputTokens => 7, cachedInputTokens => 0, outputTokens => 3}}}});
    out({method => 'item/completed', params => {%at, item => {type => 'agentMessage', id => "message-$n", text => 'Done.'}}});
    out({method => 'turn/completed', params => {threadId => 'thread-1', turn => {%$turn, status => 'completed'}}});
  } elsif ($method eq 'model/list') {
    # The thread's model, m, with the efforts a session checks a turn's against.
    out({id => $m->{id}, result => {nextCursor => undef, data => [{model => 'm', defaultReasoningEffort => 'medium',
      supportedReasoningEfforts => [map { {reasoningEffort => $_} } qw(low medium high xhigh)]}]}});
  } elsif (defined $m->{id} && $method ne '') {
    out({id => $m->{id}, result => {}});
  }
}
"#;

/// item without the asked_at a queued item carries, for tests that check the rest of it.
pub fn without_asked(mut item: Value) -> Value {
    if let Some(object) = item.as_object_mut() {
        object.remove("asked_at");
    }
    item
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap()
}

impl Whooper {
    pub fn new() -> Whooper {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let fakes = root.join("bin");
        for name in ["gh", "slackdump", "devin", "claude", "curl"] {
            script(&fakes.join(name), &stand_in(name, "exit 1"));
        }
        let config = root.join("config/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, CONFIG).unwrap();
        fs::write(root.join("config/notes.md"), "Run `make test`.").unwrap();
        script(
            &root.join("config/notify.sh"),
            &format!(
                "printf '%s | %s\\n' \"$1\" \"$2\" >> '{}'",
                root.join("notifications.log").display()
            ),
        );
        let home = root.join("home");
        for skill in ["review-skill", "language-skill", "frontend-review"] {
            let folder = home.join(".claude/skills").join(skill);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("SKILL.md"), format!("# {skill}\n")).unwrap();
        }
        // Go's telemetry off, as go telemetry off leaves it, so go starts no telemetry process that
        // outlives it and still writes in home as the test deletes it.
        let mode = home.join("Library/Application Support/go/telemetry/mode");
        fs::create_dir_all(mode.parent().unwrap()).unwrap();
        fs::write(mode, "off").unwrap();
        Whooper {
            limit: TimeLimit::start(&root),
            state: root.join("whooper"),
            tmp,
            temp: tempfile::tempdir().unwrap(),
            fakes,
            config,
            home,
        }
    }

    pub fn root(&self) -> PathBuf {
        self.state.parent().unwrap().to_path_buf()
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whooper"));
        command
            .args(args)
            // In the test's folder, not the repository's: a review's image checks the repository out
            // at /workspace/head, which the fakes that tell a review's run by its folder would take
            // for a review's checkout.
            .current_dir(self.root())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.fakes.display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("WHOOPER_CONFIG", &self.config)
            .env("XDG_STATE_HOME", self.root())
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .env("HOME", &self.home)
            .env("TMPDIR", fs::canonicalize(self.temp.path()).unwrap())
            .env("GIT_CONFIG_GLOBAL", self.home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Sam")
            .env("GIT_AUTHOR_EMAIL", "sam@example.com")
            .env("GIT_COMMITTER_NAME", "Sam")
            .env("GIT_COMMITTER_EMAIL", "sam@example.com")
            .env("GOTELEMETRY", "off")
            .env("GOCACHE", go_cache())
            // Waits that give up on a process too slow to answer, such as whooper ask --stop's for the
            // ask's record, last 4 times as long, so a loaded machine doesn't run them out.
            .env("WHOOPER_WAIT_SCALE", "4")
            .env_remove("WHOOPER_RUN")
            // The settings a review-local-work or swarm run lays over the config reach its agents, which
            // may run these tests; each test reads only its own config.
            .env_remove("WHOOPER_SETTINGS")
            // Any agent Whooper started that runs these tests has it, which the confirmed actions
            // refuse.
            .env_remove("EEVEE_CHAT_AGENT")
            // The confirmed actions run --expect only when Prompting Time is their parent; a debug
            // build lets the tests stand in for it.
            .env(prompting_time_plugin::confirm::TEST_CONFIRM_VAR, "1")
            .env_remove("DEVIN_SESSIONS_DIR")
            .env_remove("XDG_DATA_HOME");
        command
    }

    /// Starts whooper with args as a Started, its output in the file log.
    pub fn start(&self, args: &[&str], log: &Path) -> Started {
        let out = fs::File::create(log).unwrap();
        Started::spawn(
            self.command(args)
                .stdout(out.try_clone().unwrap())
                .stderr(out),
        )
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output_locked().unwrap()
    }

    /// Runs args and returns stdout, failing the test unless it exits 0.
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// whooper status with --reviews, which adds every review of the last 30 days that the page
    /// reads elsewhere (whooper reviews, show --versions) and these tests check.
    pub fn status(&self) -> Value {
        serde_json::from_str(&self.ok(&["status", "--reviews"])).unwrap()
    }

    pub fn fake(&self, name: &str, body: &str) {
        script(&self.fakes.join(name), &stand_in(name, body));
    }

    /// Fakes name, claude, devin, or codex, as eevee's stand-in for its sessions (eevee::fake), which
    /// a chat's turns run on, after prelude: shell lines that run in the session's working folder each
    /// time the CLI starts, such as a capture's agent saving its frames there.
    pub fn session_stand_in(&self, name: &str, prelude: &str) {
        let stand_ins = eevee::fake::stand_ins(&self.root().join("stand-ins")).unwrap();
        let script = match name {
            "claude" => stand_ins.claude_session,
            "devin" => stand_ins.acp_agent,
            "codex" => stand_ins.codex_app_server,
            _ => panic!("eevee has no stand-in for {name}"),
        };
        self.fake(
            name,
            &format!("{prelude}\nexec python3 '{}' \"$@\"", script.display()),
        );
    }

    /// Fakes a go that is Go local, such as 1.99.1, and finds the toolchains cached, such as go1.21.5,
    /// as the real go finds the toolchains in its module cache, and returns the file where it writes the
    /// GOTOOLCHAIN and arguments of each call. It answers which Go it is and runs everything else with
    /// the real go and GOTOOLCHAIN=local.
    pub fn fake_go(&self, local: &str, cached: &[&str]) -> PathBuf {
        let real = std::env::var("PATH")
            .unwrap()
            .split(':')
            .map(|f| Path::new(f).join("go"))
            .find(|g| g.is_file() && !g.starts_with(&self.fakes))
            .expect("go is on PATH");
        let calls = self.root().join("go-calls");
        let known: Vec<&str> = ["local"]
            .into_iter()
            .chain(cached.iter().copied())
            .collect();
        self.fake(
            "go",
            &format!(
                "toolchain=${{GOTOOLCHAIN:-local}}\necho \"$toolchain $*\" >> '{calls}'\ncase \"$toolchain\" in\n  {known}) ;;\n  *) echo \"go: download $toolchain for darwin/arm64: toolchain not available\" >&2; exit 1 ;;\nesac\nversion=$toolchain\n[ \"$version\" = local ] && version=go{local}\ncase \"$*\" in\n  'env GOWORK GOVERSION') GOTOOLCHAIN=local '{real}' env GOWORK; echo \"$version\"; exit ;;\n  'env GOVERSION') echo \"$version\"; exit ;;\nesac\nGOTOOLCHAIN=local exec '{real}' \"$@\"",
                calls = calls.display(),
                known = known.join("|"),
                real = real.display(),
            ),
        );
        calls
    }

    pub fn set_config(&self, from: &str, to: &str) {
        let text = fs::read_to_string(&self.config).unwrap();
        assert!(text.contains(from));
        fs::write(&self.config, text.replacen(from, to, 1)).unwrap();
    }

    /// Has claude answer a review run, which alone passes --json-schema, by running review, a line of
    /// sh, then printing a result with findings; and any other run with "It stopped.". A review as a
    /// session, in a provider's sandbox, runs CLAUDE_SESSION instead, with review.
    pub fn fake_claude(&self, review: &str) {
        let result = json!({"type": "result", "subtype": "success", "total_cost_usd": 0, "duration_ms": 0,
            "num_turns": 1, "structured_output": {"status": "reviewed", "skip_reason": "", "findings": [],
            "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}}});
        fs::write(self.fakes.join("result.json"), result.to_string()).unwrap();
        fs::write(self.fakes.join("claude-session.pl"), CLAUDE_SESSION).unwrap();
        fs::write(self.fakes.join("claude-review.sh"), review).unwrap();
        self.fake(
            "claude",
            &format!(
                "{CLAUDE_SESSION_FIRST}case \"$*\" in\n  *--json-schema*) {review}\n    cat \"${{0%/*}}/result.json\" ;;\n  *) echo '{{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"It stopped.\"}}' ;;\nesac"
            ),
        );
    }

    /// Has codex answer a review run by running review, a line of sh beside it as codex-review.sh,
    /// which writes the findings: `codex exec` with its events, and `codex app-server`, which a
    /// review in a provider's sandbox runs as a session, as CODEX_APP_SERVER.
    pub fn fake_codex(&self, review: &str) {
        fs::write(self.fakes.join("codex-app-server.pl"), CODEX_APP_SERVER).unwrap();
        fs::write(self.fakes.join("codex-review.sh"), review).unwrap();
        self.fake(
            "codex",
            r#"fakes="${0%/*}"
case "$1" in app-server) exec perl "$fakes/codex-app-server.pl" "$@" ;; esac
cat > /dev/null
sh "$fakes/codex-review.sh"
echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'"#,
        );
    }

    /// Has `devin acp` answer a review run as a session, as at review_level full: it saves its
    /// arguments in fakes/args, its config in fakes/config.json, the mode eevee sets in fakes/mode,
    /// and each line eevee sends in fakes/received; each prompt runs prompt, a line of sh, reads
    /// diff.patch, as an ACP tool call says, copies fakes/findings.json to the run's findings, and
    /// ends its turn, as Devin's agent_stopped says, at 1.25 ACUs and 3 agent messages. `devin rm`
    /// saves its arguments in fakes/removed.
    pub fn fake_devin_acp(&self, prompt: &str) {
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
        self.fake(
            "devin",
            &format!(
                r#"fakes="${{0%/*}}"
case "$1" in rm) echo "$@" >> "$fakes/removed"; exit 0 ;; esac
printf '%s\n' "$@" > "$fakes/args"
while [ $# -gt 1 ]; do case "$1" in --config) cp "$2" "$fakes/config.json"; cp "${{2%/*}}/devin-reject.pl" "$fakes/" 2>/dev/null ;; esac; shift; done
reply() {{ printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$1" "$2"; }}
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$fakes/received"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply "$id" '{{"protocolVersion":1}}' ;;
    *'"method":"session/new"'*) reply "$id" '{{"sessionId":"s1"}}' ;;
    *'"method":"session/set_mode"'*) printf '%s\n' "$line" > "$fakes/mode"; reply "$id" null ;;
    *'"method":"session/prompt"'*)
      {prompt}
      printf '%s\n' '{read}'
      cp "$fakes/findings.json" "$WHOOPER_RUN/findings.json"
      printf '%s\n' '{stopped}'
      reply "$id" '{{"stopReason":"end_turn"}}' ;;
  esac
done"#
            ),
        );
    }

    /// Has `devin -p` run as DEVIN_PRINT: each of commands, then answer as its answer.
    pub fn fake_devin_print(&self, commands: &[&str], answer: &str) {
        fs::write(self.fakes.join("devin-print.pl"), DEVIN_PRINT).unwrap();
        fs::write(self.fakes.join("commands"), commands.join("\n")).unwrap();
        fs::write(self.fakes.join("devin-answer"), answer).unwrap();
        self.fake("devin", r#"exec perl "${0%/*}/devin-print.pl" "$@""#);
    }

    /// Runs git in folder with the tests' environment and returns its output, failing the test unless
    /// it exits 0.
    pub fn git(&self, folder: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.args(args).current_dir(folder);
        for (k, v) in self.command(&[]).get_envs() {
            match v {
                Some(v) => command.env(k, v),
                None => command.env_remove(k),
            };
        }
        let out = command.output_locked().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Makes PR 12 of sample-org/plain-repo in a local origin, which changes files from base to head,
    /// and the cache's clone of it, and returns the work item's path and the merge base.
    pub fn pull_request(&self, base: &[(&str, &str)], head: &[(&str, &str)]) -> (PathBuf, String) {
        let origin = self.root().join("origin");
        fs::create_dir_all(&origin).unwrap();
        let write = |files: &[(&str, &str)]| {
            for (name, text) in files {
                let path = origin.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
        };
        self.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
        write(base);
        self.git(&origin, &["add", "."]);
        self.git(&origin, &["commit", "--quiet", "-m", "base"]);
        let merge_base = self.git(&origin, &["rev-parse", "HEAD"]);
        self.git(&origin, &["checkout", "--quiet", "-b", "pr-12"]);
        write(head);
        self.git(&origin, &["add", "--all"]);
        self.git(&origin, &["commit", "--quiet", "-m", "the PR"]);
        let sha = self.git(&origin, &["rev-parse", "HEAD"]);
        self.git(&origin, &["checkout", "--quiet", "main"]);
        let clone = self
            .root()
            .join("cache/whooper/repos/sample-org-plain-repo");
        fs::create_dir_all(clone.parent().unwrap()).unwrap();
        self.git(
            &self.root(),
            &[
                "clone",
                "--quiet",
                "--no-checkout",
                origin.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let item = self.root().join("item.json");
        fs::write(
            &item,
            work_item("sample-org/plain-repo", 12, &sha).to_string(),
        )
        .unwrap();
        (item, merge_base)
    }

    /// A review run's directory for PR 12, which changes base's files to head's, as review leaves it
    /// when the run ends: run.json, diff.patch, and the worktrees head and base.
    pub fn run_dir(&self, base: &[(&str, &str)], head: &[(&str, &str)]) -> PathBuf {
        let (_, merge_base) = self.pull_request(base, head);
        let origin = self.root().join("origin");
        let head_sha = self.git(&origin, &["rev-parse", "pr-12"]);
        let run = self.root().join("run");
        for (tree, commit) in [("head", head_sha.as_str()), ("base", merge_base.as_str())] {
            let path = run.join(tree);
            self.git(
                &origin,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--detach",
                    path.to_str().unwrap(),
                    commit,
                ],
            );
        }
        fs::write(
            run.join("run.json"),
            json!({"head_sha": head_sha, "merge_base": merge_base}).to_string(),
        )
        .unwrap();
        let mut command = Command::new("git");
        command
            .args(["diff", "--no-color", "--no-ext-diff", &merge_base, "HEAD"])
            .current_dir(run.join("head"));
        for (k, v) in self.command(&[]).get_envs() {
            match v {
                Some(v) => command.env(k, v),
                None => command.env_remove(k),
            };
        }
        fs::write(
            run.join("diff.patch"),
            command.output_locked().unwrap().stdout,
        )
        .unwrap();
        run
    }

    /// Runs whooper step name on run, within seconds when given, with env added, and returns its output.
    pub fn step(
        &self,
        name: &str,
        run: &Path,
        seconds: Option<f64>,
        env: &[(&str, &str)],
    ) -> Output {
        let mut args = vec![
            "step".to_string(),
            name.to_string(),
            run.display().to_string(),
        ];
        if let Some(s) = seconds {
            args.extend(["--seconds".to_string(), s.to_string()]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = self.command(&args);
        command.envs(env.iter().copied());
        command.output_locked().unwrap()
    }

    /// Runs step name on run as step does, failing the test unless it exits 0, and returns the JSON in
    /// file, or None when the step wrote none.
    pub fn step_file(
        &self,
        name: &str,
        run: &Path,
        file: &str,
        seconds: Option<f64>,
        env: &[(&str, &str)],
    ) -> Option<Value> {
        let out = self.step(name, run, seconds, env);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let path = run.join(file);
        path.exists().then(|| read_json(&path))
    }

    /// Starts a process whose command line names command, such as whooper-review, as `whooper review`,
    /// standing in for a live copy of it. It is sleep itself, under that name, so a kill ends it, where
    /// a script would leave its sleep running.
    pub fn holder(&self, command: &str) -> Holder {
        Holder(
            Command::new("sleep")
                .arg0(command.replacen('-', " ", 1))
                .arg("30")
                .spawn_locked()
                .unwrap(),
        )
    }

    pub fn hold(&self, lock: &Path, pid: u32) {
        fs::create_dir_all(lock).unwrap();
        fs::write(lock.join("pid"), format!("{pid}\n")).unwrap();
    }

    /// A finished review run of PR pr in repo, with run.json, findings.json, and diff.patch, by run ID.
    pub fn finished_run(&self, run_id: &str, repo: &str, pr: i64, findings: Value) -> PathBuf {
        let run = self.state.join("runs").join(run_id);
        fs::create_dir_all(&run).unwrap();
        let mut item = work_item(repo, pr, &"a".repeat(40));
        item["run_id"] = json!(run_id);
        item["agent"] = json!("claude");
        item["merge_base"] = json!("b".repeat(40));
        fs::write(run.join("run.json"), item.to_string()).unwrap();
        fs::write(run.join("findings.json"), findings.to_string()).unwrap();
        fs::write(
            run.join("diff.patch"),
            "diff --git a/app.go b/app.go\n--- a/app.go\n+++ b/app.go\n@@ -1,1 +1,2 @@\n one\n+two\n",
        )
        .unwrap();
        run
    }

    /// The intent whooper park left for repo's PR pr, {"state": "parked", "at": ...}, or null.
    pub fn intent(&self, repo: &str, pr: i64) -> Value {
        let path = self
            .state
            .join("prs")
            .join(format!("{}-{pr}", repo.replace('/', "-")))
            .join("intent.json");
        if path.exists() {
            read_json(&path)
        } else {
            Value::Null
        }
    }
}

/// The intent file of the PR of the run folder run, as whooper park writes it.
fn intent_of(run: &Path) -> PathBuf {
    let item = read_json(&run.join("run.json"));
    let state = run.parent().unwrap().parent().unwrap();
    state
        .join("prs")
        .join(format!(
            "{}-{}",
            item["repo"].as_str().unwrap().replace('/', "-"),
            item["pr"]
        ))
        .join("intent.json")
}

/// Parks the PR of the run folder run, as whooper park does.
pub fn park(run: &Path) {
    let path = intent_of(run);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, r#"{"state": "parked", "at": 1}"#).unwrap();
}

/// Takes the PR of the run folder run off the lists at the run's head, as whooper remove does.
pub fn remove(run: &Path) {
    let path = intent_of(run);
    let head = read_json(&run.join("run.json"))["head_sha"].clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let removed = serde_json::json!({"state": "removed", "head": head, "at": 1});
    fs::write(path, removed.to_string()).unwrap();
}

/// Unparks the PR of the run folder run, as whooper park --undo does.
pub fn unpark(run: &Path) {
    fs::remove_file(intent_of(run)).unwrap();
}

/// A stand-in for a live copy of a Whooper command, from Whooper::holder, which is killed when the test
/// drops it, even after a failed assertion.
pub struct Holder(Child);

impl std::ops::Deref for Holder {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Holder {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Whooper {
    /// Fails the test if it left a process running whose command line or environment names the
    /// throwaway folder, and kills it; then gives back write permission on the asks' read-only
    /// checkouts, without which TempDir could not delete them; then fails the test if it ran past its
    /// time limit (TimeLimit). A test may end while background commands it started still end on their
    /// own, as a swarm's asks do, so it waits for them up to 15 seconds: 3 was too few for a swarm's
    /// asks on a loaded Mac. Only a test that leaves a process waits that long.
    fn drop(&mut self) {
        let ran_out = self.limit.end();
        let root = self.root();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut left = running_in(&root);
        while !left.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            left = running_in(&root);
        }
        if !left.is_empty() {
            let pids: Vec<String> = left.iter().map(i32::to_string).collect();
            let named = Command::new("ps")
                .args(["-ww", "-o", "pid=,command=", "-p", &pids.join(",")])
                .output_locked()
                .unwrap();
            for &pid in &left {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            // A second panic while the test's own failure unwinds would abort every test.
            if !std::thread::panicking() {
                panic!(
                    "the test left processes running, now killed:\n{}",
                    String::from_utf8_lossy(&named.stdout)
                );
            }
        }
        let trees = self.root().join("cache/whooper/ask-trees");
        if trees.exists() {
            let _ = Command::new("chmod")
                .arg("-R")
                .arg("u+w")
                .arg(&trees)
                .status_locked();
        }
        if ran_out && !std::thread::panicking() {
            panic!(
                "the test ran past its {}-second limit, and its processes were killed",
                self.limit.seconds
            );
        }
    }
}

/// The processes still running whose command line or environment names folder: a whooper command
/// the test started has HOME=<folder>/home, and a fake runs as bash <folder>/bin/<name>. ps shows no
/// environment for macOS's own programs, such as a fake's sleep, so those go unseen there; Started's
/// process group stops them. The BSD form `axeww` shows the environment on both macOS and Linux, whose
/// procps refuses macOS's `-E`.
fn running_in(folder: &Path) -> Vec<i32> {
    let out = Command::new("ps")
        .args(["axeww", "-o", "pid=,command="])
        .output_locked()
        .unwrap();
    // A ps that refuses its flags would print nothing and so pass every test.
    assert!(
        out.status.success(),
        "ps: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mark = format!("{}/", folder.display());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.contains(&mark))
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .collect()
}

/// A long-running whooper command, such as whooper run or round, started by Started::spawn in a process
/// group of its own. Dropping it, when the test ends or an assertion fails first, sends the group a TERM,
/// so the command stops the groups it started, then a SIGKILL to what is left, so no test leaves a
/// whooper run polling. A restart in place keeps the process and its group.
///
/// A test process that ends without unwinding, as on a SIGKILL from a harness that timed it out or a
/// Ctrl-C, drops nothing, and its own group's signal misses the command's group. So a watchdog in a
/// group of its own (WATCHDOG) waits on a pipe that only this process writes, and stops the command's
/// group the same way once the pipe closes with this process. Dropping Started kills the watchdog
/// first, so it never signals a group whose ID the system may have given to another. On macOS, Rust
/// marks the pipe close-on-exec only after making it, so a process another test starts in that moment
/// can keep the pipe open, and the watchdog then waits until that process ends too.
pub struct Started(pub Child, Child);

/// The watchdog of a Started command whose process group $1 names: it waits for its input to close,
/// then sends the group a TERM, and a SIGKILL to what is left 8 seconds later, as Started's drop does.
const WATCHDOG: &str = r#"trap '' INT HUP TERM
read -r _
kill -TERM "-$1" 2>/dev/null
n=0
while kill -0 "-$1" 2>/dev/null && [ "$n" -lt 80 ]; do sleep 0.1; n=$((n + 1)); done
kill -KILL "-$1" 2>/dev/null"#;

impl Started {
    pub fn spawn(command: &mut Command) -> Started {
        let child = command.process_group(0).spawn_locked().unwrap();
        let watchdog = Command::new("sh")
            .args(["-c", WATCHDOG, "watchdog", &child.id().to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn_locked()
            .unwrap();
        Started(child, watchdog)
    }
}

impl std::ops::Deref for Started {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Started {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.1.kill();
        let _ = self.1.wait();
        let group = self.0.id() as i32;
        if self.0.try_wait().unwrap().is_none() {
            unsafe { libc::killpg(group, libc::SIGTERM) };
            ends(&mut self.0, 8);
        }
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// Waits up to seconds for child to end and returns its exit code, or None.
pub fn ends(child: &mut Child, seconds: u64) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The user's Go build cache, which every test shares so go builds the standard library once, not
/// once a test; a throwaway folder when there is no go. The first call fills it with what the tests'
/// Go code imports, test and coverage builds included, so a test that times a real go test, such as
/// a step's time limit, doesn't time building the standard library too: a review's environment
/// starts with none of the cache, which lies outside the /workspace its snapshot keeps.
pub fn go_cache() -> PathBuf {
    static CACHE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let cache = Command::new("go")
                .args(["env", "GOCACHE"])
                .output_locked()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from);
            let Some(cache) = cache else {
                return std::env::temp_dir().join("whooper-test-go-cache");
            };
            let module = tempfile::tempdir().unwrap();
            fs::write(module.path().join("go.mod"), "module warm\n\ngo 1.21\n").unwrap();
            fs::write(
                module.path().join("warm_test.go"),
                "package warm\n\nimport (\n\t\"encoding/json\"\n\t\"fmt\"\n\t\"os\"\n\t\"strconv\"\n\t\"testing\"\n\t\"time\"\n)\n\nfunc TestWarm(t *testing.T) {\n\t_, _ = json.Marshal(fmt.Sprint(os.Getpid(), strconv.Itoa(1), time.Second))\n}\n",
            )
            .unwrap();
            for cover in [&["-cover"][..], &[]] {
                let _ = Command::new("go")
                    .args(["test", "-count=1"])
                    .args(cover)
                    .arg(".")
                    .current_dir(module.path())
                    .env("GOCACHE", &cache)
                    .env("GOTOOLCHAIN", "local")
                    .env("GOTELEMETRY", "off")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status_locked();
            }
            cache
        })
        .clone()
}

/// A folder of this test process's own under Cargo's temporary folder for tests, for what tests
/// share, such as path_without's folders; it removes the folders of test processes that have ended.
fn shared_scratch() -> &'static Path {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOLDER.get_or_init(|| {
        let top = Path::new(env!("CARGO_TARGET_TMPDIR"));
        for entry in fs::read_dir(top).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(pid) = name.strip_prefix("blackbox-").and_then(|p| p.parse().ok())
                && !alive(pid)
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        let folder = top.join(format!("blackbox-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    })
}

/// PATH without an executable named any of names. A folder that holds one gives way to a folder of
/// links to its other programs, since it may hold the tools a test still needs: Homebrew's bin on the
/// Mac, or /usr/local/bin with git, go, and cargo in a review's image on Linux.
pub fn path_without(names: &[&str]) -> String {
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let runs = |path: &Path| {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    std::env::var("PATH")
        .unwrap()
        .split(':')
        .map(|folder| {
            let folder = Path::new(folder);
            if !names.iter().any(|name| runs(&folder.join(name))) {
                return folder.display().to_string();
            }
            let name = format!("without-{}-{}", names.join("-"), folder.display());
            let shadow = shared_scratch().join(name.replace('/', "%"));
            let _making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
            if !shadow.exists() {
                fs::create_dir(&shadow).unwrap();
                for entry in fs::read_dir(folder).unwrap().flatten() {
                    let name = entry.file_name();
                    if !names.iter().any(|n| name.to_str() == Some(*n)) {
                        std::os::unix::fs::symlink(entry.path(), shadow.join(&name)).unwrap();
                    }
                }
            }
            shadow.display().to_string()
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// A folder that holds only a link to the git on PATH, for a test that keeps the rest of PATH's
/// folders out: /usr/bin's git can be too old for Whooper, as Debian bookworm's 2.39 is in a review's
/// image, where the git Whooper needs is in /usr/local/bin.
pub fn git_alone() -> &'static Path {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = shared_scratch().join("git-alone");
        fs::create_dir(&folder).unwrap();
        let git = std::env::var("PATH")
            .unwrap()
            .split(':')
            .map(|f| Path::new(f).join("git"))
            .find(|g| g.is_file())
            .expect("git on PATH");
        std::os::unix::fs::symlink(git, folder.join("git")).unwrap();
        folder
    })
}

/// Whether the tests run as root, as a review's tests do in a provider's environment, where a
/// folder's missing write permission stops no write.
pub fn as_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// The process ID a test's program wrote to path. It waits up to 60 seconds for one: a shell's
/// `echo $$ > path` makes the file empty before it writes, so a test that waited for the file alone
/// can read it between the two.
pub fn pid_in(path: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let read = fs::read_to_string(path);
        if let Some(pid) = read.as_ref().ok().and_then(|t| t.trim().parse().ok()) {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "no process ID in {}: {read:?}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether process pid is still running (or not yet reaped).
pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Whether process pid still runs: alive and not a zombie, an ended process whose parent has not yet
/// read its status, as one whose parent just ended is until launchd or init reaps it.
pub fn running(pid: i32) -> bool {
    alive(pid)
        && Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output_locked()
            .is_ok_and(|out| {
                let stat = String::from_utf8_lossy(&out.stdout);
                !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
            })
}

/// Waits up to seconds for process pid to end, and returns whether it did.
pub fn ends_within(pid: i32, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while alive(pid) {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Waits up to 5 minutes for condition, failing the test with what otherwise. The bound only ends a
/// test whose condition never comes: a Mac at a load average of 100 or more, as when many agents run
/// at once, can take minutes to start a round's reviews.
pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// base's files with changes over them, in base's order and then the new ones.
pub fn over<'a>(
    base: &[(&'a str, &'a str)],
    changes: &[(&'a str, &'a str)],
) -> Vec<(&'a str, &'a str)> {
    let mut files: Vec<(&str, &str)> = base
        .iter()
        .map(|(p, t)| {
            (
                *p,
                changes.iter().find(|(c, _)| c == p).map_or(*t, |(_, t)| *t),
            )
        })
        .collect();
    files.extend(
        changes
            .iter()
            .filter(|(c, _)| !base.iter().any(|(p, _)| p == c)),
    );
    files
}

pub fn work_item(repo: &str, pr: i64, head: &str) -> Value {
    json!({"kind": "first_review", "repo": repo, "pr": pr, "head_sha": head, "base_ref": "main",
           "source": "github_request", "slack": null, "reason": "r"})
}

pub fn finding(id: &str, draft: &str) -> Value {
    json!({"id": id, "path": "app.go", "line": 2, "side": "RIGHT", "title": "A title", "draft": draft, "kind": "nit"})
}

pub fn findings(list: Vec<Value>, verdict: &str) -> Value {
    json!({"status": "reviewed", "skip_reason": "", "findings": list,
           "approval": {"verdict": verdict, "reason": "Because."}})
}

/// A pull request as queries/pr.graphql returns it.
pub fn pr(number: i64, requested: &[&str], reviews: Vec<Value>) -> Value {
    let requests: Vec<Value> = requested
        .iter()
        .map(|l| json!({"requestedReviewer": {"login": l}}))
        .collect();
    json!({"url": format!("https://github.com/example-org/example-repo/pull/{number}"), "number": number,
           "state": "OPEN", "author": {"login": "alice"}, "headRefOid": format!("{:0>40}", number),
           "baseRefName": "main", "repository": {"nameWithOwner": "example-org/example-repo"},
           "reviewRequests": {"totalCount": requests.len(), "nodes": requests},
           "reviews": {"totalCount": reviews.len(), "nodes": reviews},
           "reviewThreads": {"totalCount": 0, "nodes": []}})
}

/// The case of a fake gh's script that answers gh::pull_requests' query: each URL it asks about, an
/// argument u<i>=https://github.com/<owner>/<repo>/pull/<n>, is the PR saved beside the fake as
/// <owner>-<repo>-pull-<n>.json, and one without a file fails alone, with an error for its alias, as
/// GitHub answers a lookup it refuses. A query that asks about no URL, such as a review's, fails. Each
/// call adds a line to pr-queries, so a test can count them.
pub const GH_PULL_REQUESTS: &str = r#"  "api graphql "*u0=*)
    echo call >> "${0%/*}/pr-queries"
    out='' errs='' code=0
    for arg; do case "$arg" in u[0-9]*=https://github.com/*)
      i="${arg%%=*}"; i="${i#u}"; file="${arg#*=https://github.com/}"; file="${0%/*}/${file//\//-}.json"
      if [ -f "$file" ]; then out="$out${out:+,}\"p$i\":$(< "$file")"
      else out="$out${out:+,}\"p$i\":null"; errs="$errs${errs:+,}{\"path\":[\"p$i\"],\"message\":\"Could not resolve to a PullRequest\"}"; code=1; fi ;;
    esac; done
    printf '{"data":{%s}%s}\n' "$out" "${errs:+,\"errors\":[$errs]}"; exit $code ;;
"#;

/// A fake GitHub for stacks: github/pr/<owner>-<name>-<n>.json holds each PR as a request's read
/// gives it, and github/head and github/base list the open PRs of each head and base branch, a / in a
/// branch's name as %. It answers a request's lookups, aliased a0, a1, ..., and a sync's PRs, aliased
/// p0, p1, ..., with a rate limit, from those files. Each read goes to github/reads.log. A query with
/// no lookup it knows fails, as for a review's conversation read.
pub fn fake_github(w: &Whooper) {
    w.fake(
        "gh",
        r#"dir="${0%/*}/github"
mkdir -p "$dir"
if [ "$1" = api ] && [[ $2 =~ ^repos/([^/]+)/([^/]+)/stacks/([0-9]+)$ ]]; then
  f="$dir/stacks/${BASH_REMATCH[1]}-${BASH_REMATCH[2]}-${BASH_REMATCH[3]}.json"
  printf '%s\n' "$2" >> "$dir/stack-reads.log"
  [ -f "$f" ] && { cat "$f"; exit 0; }
  echo '{"message":"Not Found","documentation_url":"https://docs.github.com/rest","status":"404"}'
  echo 'gh: Not Found (HTTP 404)' >&2
  exit 1
fi
query=""
for a in "$@"; do case "$a" in query=*) query="${a#query=}" ;; esac; done
printf '%s\n---\n' "$query" >> "$dir/reads.log"
re='^  ([ap][0-9]+): repository\(owner: "([^"]*)", name: "([^"]*)"\) \{ (pullRequest\(number: ([0-9]+)\)|pullRequests\((head|base)RefName: "([^"]*)")'
out='{"data":{'
sep=''
case "$query" in *rateLimit*)
  out="$out\"rateLimit\":{\"limit\":5000,\"remaining\":4900,\"resetAt\":\"2031-07-27T02:00:00Z\",\"cost\":1}"; sep=',' ;;
esac
found=''
while IFS= read -r line; do
  if [[ $line =~ $re ]]; then
    found=1
    alias=${BASH_REMATCH[1]}; repo="${BASH_REMATCH[2]}-${BASH_REMATCH[3]}"
    if [ -n "${BASH_REMATCH[5]}" ]; then
      f="$dir/pr/$repo-${BASH_REMATCH[5]}.json"
      if [ -f "$f" ]; then val="{\"pullRequest\":$(cat "$f")}"; else val='{"pullRequest":null}'; fi
    else
      kind=${BASH_REMATCH[6]}; b=${BASH_REMATCH[7]}; b=${b//\//%}
      nodes=''
      for n in $(cat "$dir/$kind/$repo/$b" 2>/dev/null); do nodes="$nodes${nodes:+,}$(cat "$dir/pr/$repo-$n.json")"; done
      val="{\"pullRequests\":{\"nodes\":[$nodes]}}"
    fi
    out="$out$sep\"$alias\":$val"; sep=','
  fi
done <<< "$query"
[ -n "$found" ] || { echo "fake gh: unexpected call: gh $*" >&2; exit 1; }
printf '%s\n' "$out}}""#,
    );
}

pub struct Pr<'a> {
    pub number: i64,
    pub head: &'a str,
    pub base: &'a str,
    pub state: &'a str,
    pub body: &'a str,
}

pub fn head_of(number: i64) -> String {
    format!("{number:0>40}")
}

/// Puts each PR of repo in fake_github, by alice, titled "Change <n>", with main as the trunk.
pub fn github(w: &Whooper, repo: &str, prs: &[Pr]) {
    let dir = w.fakes.join("github");
    let dashed = repo.replace('/', "-");
    for pr in prs {
        let node = json!({"number": pr.number, "url": format!("https://github.com/{repo}/pull/{}", pr.number),
            "title": format!("Change {}", pr.number), "body": pr.body, "state": pr.state, "isDraft": false,
            "isCrossRepository": false, "baseRefName": pr.base, "headRefName": pr.head,
            "headRefOid": head_of(pr.number), "additions": pr.number, "deletions": 2, "changedFiles": 3,
            "author": {"login": "alice"},
            "repository": {"nameWithOwner": repo, "defaultBranchRef": {"name": "main"}}});
        let path = dir.join("pr").join(format!("{dashed}-{}.json", pr.number));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, node.to_string()).unwrap();
        if pr.state != "OPEN" {
            continue;
        }
        for (kind, branch) in [("head", pr.head), ("base", pr.base)] {
            let path = dir.join(kind).join(&dashed).join(branch.replace('/', "%"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let old = fs::read_to_string(&path).unwrap_or_default();
            fs::write(&path, format!("{old}{}\n", pr.number)).unwrap();
        }
    }
}

/// Makes numbers, PRs of repo that github put in fake_github, GitHub stack number, bottom first: the
/// stacks REST API's answer, and each PR's GraphQL stack field.
pub fn github_stack(w: &Whooper, repo: &str, number: i64, numbers: &[i64]) {
    let dir = w.fakes.join("github");
    let dashed = repo.replace('/', "-");
    let path = |n: i64| dir.join("pr").join(format!("{dashed}-{n}.json"));
    let nodes: Vec<Value> = numbers
        .iter()
        .map(|n| serde_json::from_str(&fs::read_to_string(path(*n)).unwrap()).unwrap())
        .collect();
    let entries: Vec<Value> = numbers
        .iter()
        .enumerate()
        .map(|(i, n)| json!({"position": i + 1, "pullRequest": {"number": n}}))
        .collect();
    for (n, node) in numbers.iter().zip(&nodes) {
        let mut node = node.clone();
        node["stack"] = json!({"number": number, "entries": {"nodes": entries}});
        fs::write(path(*n), node.to_string()).unwrap();
    }
    let prs: Vec<Value> = nodes
        .iter()
        .map(|p| {
            json!({"number": p["number"], "title": p["title"], "state": "open", "draft": false,
                   "head": {"ref": p["headRefName"], "sha": p["headRefOid"]},
                   "base": {"ref": p["baseRefName"], "sha": "0".repeat(40)}})
        })
        .collect();
    let rest =
        json!({"number": number, "base": {"ref": "main"}, "open": true, "pull_requests": prs});
    let file = dir.join("stacks").join(format!("{dashed}-{number}.json"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, rest.to_string()).unwrap();
}

pub fn open<'a>(number: i64, head: &'a str, base: &'a str) -> Pr<'a> {
    Pr {
        number,
        head,
        base,
        state: "OPEN",
        body: "",
    }
}

/// The rules of the reject hook in the Devin config the stand-in saved last, after the hook's
/// command (`exec perl '<script>'`), as `<command> -- 'rule' ...`. Its script is the file the
/// command names, which Whooper's own ACP client keeps beside its config in the ask's folder, or
/// eevee's devin-reject.pl beside a run's config, which the stand-in copies, as eevee removes its
/// own folder once the run ends.
pub fn reject_hook(w: &Whooper) -> String {
    let config = read_json(&w.fakes.join("config.json"));
    let hooks = config["hooks"]["PreToolUse"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let command = hooks
        .iter()
        .filter_map(|hook| hook["hooks"][0]["command"].as_str())
        .find(|command| command.starts_with("exec perl "))
        .unwrap_or_else(|| panic!("no reject hook in {config}"))
        .to_string();
    let script = command
        .strip_prefix("exec perl '")
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap_or_else(|| panic!("{command} names no script"));
    let file = fs::read_to_string(script)
        .or_else(|_| fs::read_to_string(w.fakes.join("devin-reject.pl")))
        .unwrap_or_else(|e| {
            panic!("{command}: no script, nor a devin-reject.pl the stand-in kept: {e}")
        });
    let rules = file
        .lines()
        .find_map(|line| line.strip_prefix("@ARGV = (")?.strip_suffix(");"))
        .unwrap_or_else(|| panic!("no rules in {file}"));
    format!(
        "{command} -- {}",
        rules.replace("', '", "' '").replacen("'", " '", 1)
    )
}
