//! The test-gaps step, test_gaps.json: which of the lines a review's diff adds to the head's Go,
//! JavaScript, and TypeScript code no test ran, measured before the review run starts, while the head's
//! worktree holds the head as committed; and the mutation step, which adds which of the changed Go lines
//! tests ran survived a small change, every test still passing, or were caught.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::connections::{committed, edited_files, find, find_go_tool, language_of, which};
use crate::diff::{diff_files, json_lines};
use crate::fsx::{self, Result, limit_text, listed, plural, read_object};
use crate::proc;
use eevee_os::spawn::Spawn;

/// How many packages go test builds and runs at once in the test-gaps step, as -p. go's default, one
/// per CPU, built and linked the coverage-instrumented test binaries of 7 large packages of a monorepo's
/// services at once, and the 16-CPU, 32 GiB provider sandbox, which MySQL and ClickHouse share,
/// died in that step three times in a row. Two at a time costs a big change wall time, not memory; on
/// this Mac, where other reviews and the user's own work run beside it, too.
const GO_TEST_PARALLEL: &str = "2";
/// The most Go source, in bytes of a package's non-test files, that the test-gaps step compiles with
/// coverage. A monorepo's GraphQL resolver package, 9.5 MB of mostly generated source in 399 files, took
/// 16 GB of memory to compile with coverage and 20 GB to compile again with its tests, which ran the
/// 32 GiB provider sandbox out of memory and restarted it, ending the review; nothing else in that run
/// took above 5 GB. A package past this is left out of go test, and limits says so.
const GO_COVER_MAX_BYTES: u64 = 4_000_000;
/// go downloads nothing and runs the Go installed on this Mac, for the questions Whooper asks go about a
/// folder. Tests run with the Go their module asks for instead (GoRoot::env), which a download never
/// fetches, so no step reaches the network.
const GO_OFFLINE: [(&str, &str); 2] = [("GOPROXY", "off"), ("GOTOOLCHAIN", "local")];
/// CI=true keeps Vitest and Jest from asking questions or writing new snapshots in the head's worktree,
/// and npm's offline setting keeps a package manager the tests start from installing anything.
const NODE_OFFLINE: [(&str, &str); 2] = [("CI", "true"), ("npm_config_offline", "true")];
/// The test runners a package's JavaScript and TypeScript tests run with, by the name a package.json
/// gives each, with the name a person reads.
const NODE_RUNNERS: [(&str, &str); 2] = [("vitest", "Vitest"), ("jest", "Jest")];
const CHECKED: &str =
    "A line that ran is not always checked: a test can run a line without checking what it does.";
const OWN_TESTS: &str = "Only the tests of the changed packages ran, so a test in another package that runs these lines does not count.";
const RELATED_TESTS: &str = "Only the tests that import the changed files, directly or through other files, ran, so a test that runs these lines without importing them does not count.";
const IMPORTING_TESTS: &str = "Only the tests that import the changed files, directly or through other files, ran, as their import lines and the package's tsconfig.json or jsconfig.json paths say, so a test that runs these lines without importing them, or imports them through a bundler's alias alone, does not count.";

/// The step's limit passed.
pub struct TimeLimit;

/// A word as a shell reads it, quoted as Python's shlex.quote quotes it.
pub fn quote(word: &str) -> String {
    if word.is_empty() {
        return "''".into();
    }
    if word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return word.into();
    }
    format!("'{}'", word.replace('\'', "'\"'\"'"))
}

pub fn shell_join(words: &[String]) -> String {
    words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
}

/// command, words a step runs in folder of the head's worktree, as a person would type them at the
/// worktree's root.
pub fn shown_command(folder: &str, command: &str) -> String {
    if folder.is_empty() || folder == "." {
        command.into()
    } else {
        format!("(cd {} && {command})", quote(folder))
    }
}

/// env as a person types it before a command.
fn shown_env(env: &[(&str, String)]) -> String {
    let words: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    words.join(" ")
}

/// env as Limit::run takes it.
pub fn pairs<'a>(env: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    env.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

/// A runner of commands within what is left of a step's limit, which notes how long each took
/// (Limit::timings).
pub struct Limit {
    deadline: Instant,
    times: std::sync::Mutex<Vec<String>>,
}

impl Limit {
    /// A limit of seconds from now; on a provider, from once the step's environment is ready, so
    /// restoring the review's snapshot and running the repo's start command, which can take
    /// minutes, leave the step's own commands their whole limit.
    pub fn new(seconds: f64) -> Limit {
        if let Some(remote) = crate::review::env_step::remote() {
            remote.ready();
        }
        Limit {
            deadline: Instant::now() + Duration::from_secs_f64(seconds),
            times: Default::default(),
        }
    }

    /// Notes a line for Limit::timings, such as what a command's output says of its own time.
    pub fn note(&self, line: String) {
        if let Ok(mut times) = self.times.lock() {
            times.push(line);
        }
    }

    /// One line a command this limit ran, with how many seconds it took and its exit code, and the
    /// lines noted, in order, for test-gaps.log: what a slow step spent its time on.
    pub fn timings(&self) -> String {
        self.times
            .lock()
            .map(|t| t.iter().map(|l| format!("{l}\n")).collect())
            .unwrap_or_default()
    }

    pub fn left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Runs program with args in folder with env added, in a session of its own, and returns its exit
    /// code, output, and error output, or TimeLimit once the step's limit passed, before it starts the
    /// command if none of it is left.
    pub fn run(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
    ) -> std::result::Result<(i32, String, String), TimeLimit> {
        let started = Instant::now();
        let ran = self.run_untimed(program, args, folder, env);
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        let words: Vec<&str> = args.iter().take(2).map(String::as_str).collect();
        self.note(format!(
            "{:.1}s {name} {}: {}",
            started.elapsed().as_secs_f64(),
            words.join(" "),
            match &ran {
                Ok((code, _, _)) => format!("exit {code}"),
                Err(TimeLimit) => "the step's time limit".into(),
            }
        ));
        ran
    }

    fn run_untimed(
        &self,
        program: &Path,
        args: &[String],
        folder: &Path,
        env: &[(&str, &str)],
    ) -> std::result::Result<(i32, String, String), TimeLimit> {
        // A step of a review on a provider runs its commands in an environment of its own.
        if let Some(remote) = crate::review::env_step::remote() {
            return remote
                .run(program, args, folder, env, self.deadline)
                .ok_or(TimeLimit);
        }
        let left = self.left();
        if left.is_zero() {
            return Err(TimeLimit);
        }
        let mut command = Command::new(program);
        command.args(args).current_dir(folder);
        for (k, v) in env {
            command.env(k, v);
        }
        match proc::run_captured(&mut command, Some(left)) {
            Ok(c) => match c.code {
                Some(code) => Ok((code, c.out, c.err)),
                None => Err(TimeLimit),
            },
            Err(e) => Ok((127, String::new(), e.to_string())),
        }
    }
}

/// The first line of the error that stopped go from building, from go test -json's events, or else from
/// its error output.
pub fn build_error(events: &[Value], err: &str) -> String {
    let mut lines: Vec<String> = events
        .iter()
        .filter(|e| e["Action"] == "build-output")
        .map(|e| e["Output"].as_str().unwrap_or("").trim().to_string())
        .collect();
    lines.extend(err.lines().map(str::to_string));
    lines
        .iter()
        .find(|l| !l.trim().is_empty() && !l.starts_with("# "))
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "go printed no error".into())
}

/// The first line of a panic or fatal error the tests of package printed, or None.
pub fn first_panic(events: &[Value], package: &Value) -> Option<String> {
    events
        .iter()
        .find(|e| {
            &e["Package"] == package
                && e["Action"] == "output"
                && e["Output"]
                    .as_str()
                    .is_some_and(|o| o.starts_with("panic: ") || o.starts_with("fatal error: "))
        })
        .map(|e| e["Output"].as_str().unwrap_or("").trim().to_string())
}

type Block = (String, i64, i64, i64, i64);

/// The blocks of a Go coverage profile, each with the highest count the profile gives it, since go test
/// writes a block once for each test binary that covers its package.
pub fn coverage_counts(profile: &str) -> HashMap<Block, i64> {
    let re = Regex::new(r"^(.+):(\d+)\.(\d+),(\d+)\.(\d+) \d+ (\d+)$").unwrap();
    let mut counts = HashMap::new();
    for line in profile.lines() {
        if let Some(m) = re.captures(line) {
            let n = |i: usize| m[i].parse::<i64>().unwrap_or(0);
            let key = (m[1].to_string(), n(2), n(3), n(4), n(5));
            let count = n(6);
            let entry = counts.entry(key).or_insert(0);
            *entry = (*entry).max(count);
        }
    }
    counts
}

/// The lines an LCov report lists for each source file, by its SF path, each with the highest count the
/// report gives it. A DA line may end in a checksum; only a newline ends a line.
pub fn lcov_counts(report: &str) -> Vec<(String, HashMap<i64, i64>)> {
    let da = Regex::new(r"^DA:(\d+),(\d+)(?:,.*)?$").unwrap();
    let mut counts: Vec<(String, HashMap<i64, i64>)> = vec![];
    let mut current: Option<usize> = None;
    for line in report.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(source) = line.strip_prefix("SF:") {
            current = Some(match counts.iter().position(|(s, _)| s == source) {
                Some(at) => at,
                None => {
                    counts.push((source.to_string(), HashMap::new()));
                    counts.len() - 1
                }
            });
        } else if line == "end_of_record" {
            current = None;
        } else if let (Some(at), Some(m)) = (current, da.captures(line)) {
            let (number, count) = (m[1].parse().unwrap_or(0), m[2].parse().unwrap_or(0));
            let entry = counts[at].1.entry(number).or_insert(0);
            *entry = (*entry).max(count);
        }
    }
    counts
}

/// path as a glob that matches only that path, for Vitest's and Jest's coverage settings.
pub fn glob_escape(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if "\\*?[]{}()!+@".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The arguments that run once, with runner, the package's tests related to files, which import them
/// directly or through other files, with coverage of globs, the same files as globs, all relative to the
/// package, as an LCov report in folder: those a person reads in the tool, and the rest. Vitest runs the
/// test files tests, which src/importers.rs found, by their paths, or, when no test imports files, files
/// themselves, which name no test file; Jest finds the related tests itself. Each also adds a file no
/// test loads, with every line not run, and passes when no test runs. Vitest writes no report when a
/// test fails unless told to; Jest runs without watchman, which would stay running after it.
fn node_arguments(
    runner: &str,
    files: &[String],
    tests: &[String],
    globs: &[String],
    folder: &Path,
) -> (Vec<String>, Vec<String>) {
    if runner == "vitest" {
        let mut shown = vec!["run".into()];
        shown.extend(if tests.is_empty() { files } else { tests }.iter().cloned());
        shown.extend([
            "--passWithNoTests".into(),
            "--coverage".into(),
            "--coverage.reporter=lcov".into(),
        ]);
        shown.extend(globs.iter().map(|f| format!("--coverage.include={f}")));
        (
            shown,
            vec![
                format!("--coverage.reportsDirectory={}", folder.display()),
                "--coverage.reportOnFailure".into(),
            ],
        )
    } else {
        let mut shown = vec!["--coverage".into(), "--coverageReporters=lcov".into()];
        shown.extend(globs.iter().map(|f| format!("--collectCoverageFrom={f}")));
        shown.push("--findRelatedTests".into());
        shown.extend(files.iter().cloned());
        (
            shown,
            vec![
                format!("--coverageDirectory={}", folder.display()),
                "--no-watchman".into(),
                "--passWithNoTests".into(),
            ],
        )
    }
}

fn dirname(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

type Changed = Vec<(String, Vec<i64>)>;

/// The lines patch adds to the code the test-gaps step measures, in commit, which the worktree head
/// holds, as the Go files and the JavaScript and TypeScript files each by path: lines that are not blank
/// or comments, of files that are not tests, and for Go not generated or in testdata either, and for
/// JavaScript and TypeScript not declaration files.
pub fn changed_code(head: &Path, commit: &str, patch: &str) -> (Changed, Changed) {
    let not_measured =
        Regex::new(r"(?:^|/)(?:__tests__|__mocks__)/|\.(?:test|spec)\.[cm]?[jt]sx?$|\.d\.[cm]?ts$")
            .unwrap();
    let package = Regex::new(r"(?m)^package\s").unwrap();
    let generated = Regex::new(r"(?m)^// Code generated .* DO NOT EDIT\.$").unwrap();
    let (mut go, mut js) = (vec![], vec![]);
    for f in diff_files(patch) {
        let language = language_of(&f.path);
        if f.added.is_empty() || !matches!(language, Some("go" | "javascript")) {
            continue;
        }
        let is_go = language == Some("go");
        let skip = if is_go {
            f.path.ends_with("_test.go") || f.path.split('/').any(|p| p == "testdata")
        } else {
            not_measured.is_match(&f.path)
        };
        if skip {
            continue;
        }
        let Some(text) = committed(head, commit, &f.path) else {
            continue;
        };
        if is_go {
            let top = match package.find(&text) {
                Some(m) => &text[..m.start()],
                None => &text[..],
            };
            if generated.is_match(top) {
                continue;
            }
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let comment: &[&str] = if is_go { &["//"] } else { &["//", "/*", "*"] };
        let code: Vec<i64> = f
            .added
            .iter()
            .copied()
            .filter(|&n| {
                n >= 1 && n as usize <= lines.len() && {
                    let line = lines[n as usize - 1].trim();
                    !line.is_empty() && !comment.iter().any(|c| line.starts_with(c))
                }
            })
            .collect();
        if !code.is_empty() {
            if is_go { &mut go } else { &mut js }.push((f.path.clone(), code));
        }
    }
    (go, js)
}

/// What one part of test_gaps.json measured.
struct Part {
    tools: Vec<String>,
    reason: Option<String>,
    missed: Option<String>,
    lines: Vec<(String, i64)>,
    ran: usize,
    limits: Vec<String>,
}

fn missed_part(tools: Vec<String>, reason: String, missed: String) -> Part {
    Part {
        tools,
        reason: Some(reason),
        missed: Some(missed),
        lines: vec![],
        ran: 0,
        limits: vec![],
    }
}

fn relative(path: &Path, base: &Path) -> String {
    match path.strip_prefix(base) {
        Ok(p) if p.as_os_str().is_empty() => ".".into(),
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// Where go runs for the Go code of a folder: the folder of the go.work that uses the folder's module,
/// or else of the module's go.mod, with GOWORK=off when a go.work above leaves the module out, as the
/// root go.work of a repo with nested modules can, since go would then build none of its packages; and
/// which Go runs there.
#[derive(PartialEq)]
struct GoRoot {
    folder: PathBuf,
    workspace_off: bool,
    toolchain: std::result::Result<String, MissingGo>,
}

/// The Go a folder's code asks for when the place the step runs, this Mac or the review's environment
/// on a provider, has neither it on PATH nor in the module cache, which is where go keeps the
/// toolchains it downloads, and Whooper downloads none.
#[derive(PartialEq, Clone, Debug)]
pub struct MissingGo {
    wanted: String,
    have: String,
    source: &'static str,
}

impl MissingGo {
    /// Why subject, such as "The Go code in svc", ran no tests, and how to fix it.
    pub fn needs(&self, subject: &str) -> String {
        let MissingGo {
            wanted,
            have,
            source,
        } = self;
        if on_provider() {
            // The environment reaches no download host, so only its image can hold that Go.
            format!(
                "{subject} needs Go {wanted}, as {source} says, and the review's environment on the provider has Go {have} but not Go {wanted}; the image the repository's environment file names needs it."
            )
        } else {
            format!(
                "{subject} needs Go {wanted}, as {source} says, and this Mac has Go {have} but not Go {wanted}, which Whooper does not download; `GOTOOLCHAIN=go{wanted} go version` downloads it once."
            )
        }
    }
}

/// Whether the step runs its commands in the review's environment on a provider, not on this Mac.
fn on_provider() -> bool {
    crate::review::env_step::remote().is_some()
}

impl GoRoot {
    /// What go runs with there: nothing downloaded, the Go the code asks for, and GOWORK=off when it is
    /// needed.
    fn env(&self) -> GoEnv {
        go_env(
            self.toolchain.as_deref().unwrap_or("local"),
            self.workspace_off,
        )
    }
}

/// The variables go runs with, as a step sets them.
pub type GoEnv = Vec<(&'static str, String)>;

fn go_env(toolchain: &str, workspace_off: bool) -> GoEnv {
    let mut env = vec![
        ("GOPROXY", "off".to_string()),
        ("GOTOOLCHAIN", toolchain.to_string()),
    ];
    if workspace_off {
        env.push(("GOWORK", "off".into()));
    }
    env
}

/// A Go version, such as 1.26.10, 1.26rc1, or the language version 1.26, as a key that sorts them as
/// go does: 1.26 before 1.26beta1 before 1.26rc1 before 1.26.0.
fn go_version_key(version: &str) -> Option<(u32, u32, u32, u32)> {
    let re = Regex::new(r"^(\d+)(?:\.(\d+))?(?:\.(\d+)|(beta|rc)(\d+))?$").unwrap();
    let m = re.captures(version)?;
    let n = |i: usize| m.get(i).map_or(Some(0), |x| x.as_str().parse().ok());
    let (major, minor) = (n(1)?, n(2)?);
    Some(match (m.get(3), m.get(4).map(|x| x.as_str())) {
        (Some(_), _) => (major, minor, 3, n(3)?),
        (None, Some("rc")) => (major, minor, 2, n(5)?),
        (None, Some(_)) => (major, minor, 1, n(5)?),
        (None, None) => (major, minor, 0, 0),
    })
}

/// The version a go.mod or go.work's line that starts with word gives, such as 1.26.10 for
/// `toolchain go1.26.10`, or None for none or `toolchain default`.
fn go_line(text: &str, word: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split("//").next()?.split_whitespace();
        if words.next()? != word {
            return None;
        }
        let value = words.next()?;
        let value = if word == "toolchain" {
            value.strip_prefix("go")?
        } else {
            value
        };
        go_version_key(value).map(|_| value.to_string())
    })
}

/// The Go the code governed by file, a go.mod or go.work, runs with: GOTOOLCHAIN=local when the Go on
/// this Mac is the one it asks for, else the toolchain it asks for when go finds it without a download,
/// or else MissingGo. The code asks for exactly the Go its file's toolchain line names, or else the
/// repository's .go-version, but never older than its go line; with neither, any Go at least as new as
/// its go line serves, as go itself decides. A newer Go than the one asked for can fail the tests,
/// as Go 1.27's unicode tables fail a package that checks them against Go 1.26's.
fn toolchain_for(
    go: &Path,
    file: &Path,
    local: &str,
    limit: &Limit,
) -> std::result::Result<std::result::Result<String, MissingGo>, TimeLimit> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let is_work = file.file_name().is_some_and(|n| n == "go.work");
    let floor = go_line(&text, "go");
    let pinned = go_line(&text, "toolchain")
        .map(|v| {
            (
                v,
                if is_work {
                    "its go.work's toolchain line"
                } else {
                    "its go.mod's toolchain line"
                },
            )
        })
        .or_else(|| {
            for folder in file.parent()?.ancestors() {
                if let Ok(text) = fs::read_to_string(folder.join(".go-version")) {
                    let v = text.trim().trim_start_matches("go").to_string();
                    return go_version_key(&v).map(|_| (v, "the repository's .go-version"));
                }
                if folder.join(".git").exists() {
                    break;
                }
            }
            None
        });
    let local_key = go_version_key(local);
    let (wanted, source, exact) = match (pinned, floor) {
        (Some((pin, _)), Some(floor)) if go_version_key(&floor) > go_version_key(&pin) => (
            floor,
            if is_work {
                "its go.work's go line"
            } else {
                "its go.mod's go line"
            },
            true,
        ),
        (Some((pin, source)), _) => (pin, source, true),
        (None, Some(floor)) => (
            floor,
            if is_work {
                "its go.work's go line"
            } else {
                "its go.mod's go line"
            },
            false,
        ),
        (None, None) => return Ok(Ok("local".into())),
    };
    let wanted_key = go_version_key(&wanted);
    let serves = if exact {
        // A language version, such as 1.26, takes any 1.26 release.
        wanted_key == local_key
            || wanted_key
                .zip(local_key)
                .is_some_and(|(w, l)| w.2 == 0 && w.3 == 0 && (w.0, w.1) == (l.0, l.1) && l.2 == 3)
    } else {
        local_key.is_some() && local_key >= wanted_key
    };
    if serves {
        return Ok(Ok("local".into()));
    }
    let name = format!("go{wanted}");
    let probe = [("GOPROXY", "off"), ("GOTOOLCHAIN", name.as_str())];
    let (code, out, _) = limit.run(
        go,
        &["env".to_string(), "GOVERSION".into()],
        file.parent().unwrap_or(Path::new("/")),
        &probe,
    )?;
    Ok(
        if code == 0 && out.split_whitespace().next() == Some(name.as_str()) {
            Ok(name)
        } else {
            Err(MissingGo {
                wanted,
                have: local.to_string(),
                source,
            })
        },
    )
}

/// The GoRoot of folder, or None when no go.work or go.mod is above it. When go env GOWORK names a
/// go.work, the folder's module counts as used when go work edit -json lists its folder, or when go
/// cannot read the go.work, so go reports the problem itself.
fn go_root(
    go: &Path,
    folder: &Path,
    limit: &Limit,
) -> std::result::Result<Option<GoRoot>, TimeLimit> {
    let module = folder
        .ancestors()
        .find(|f| f.join("go.mod").is_file())
        .map(Path::to_path_buf);
    let go_run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        limit.run(go, &args, folder, &GO_OFFLINE)
    };
    let (_, out, _) = go_run(&["env", "GOWORK", "GOVERSION"])?;
    let mut lines = out.lines();
    let work = lines.next().unwrap_or("").trim().to_string();
    let local = lines
        .next()
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("")
        .trim_start_matches("go")
        .to_string();
    let root = |folder: PathBuf,
                file: PathBuf,
                workspace_off: bool|
     -> std::result::Result<Option<GoRoot>, TimeLimit> {
        Ok(Some(GoRoot {
            folder,
            workspace_off,
            toolchain: toolchain_for(go, &file, &local, limit)?,
        }))
    };
    if work.is_empty() || work == "off" {
        return match module {
            Some(folder) => root(folder.clone(), folder.join("go.mod"), false),
            None => Ok(None),
        };
    }
    let work_folder = Path::new(&work)
        .parent()
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    let Some(module) = module else {
        return root(work_folder, PathBuf::from(&work), false);
    };
    let (code, out, _) = go_run(&["work", "edit", "-json", &work])?;
    let used = serde_json::from_str::<Value>(&out).unwrap_or_default();
    let module_path = real(&module);
    let lists = |u: &Value| {
        u["DiskPath"]
            .as_str()
            .is_some_and(|p| real(&work_folder.join(p)) == module_path)
    };
    if code != 0 || used["Use"].as_array().into_iter().flatten().any(lists) {
        root(work_folder, PathBuf::from(&work), false)
    } else {
        root(module.clone(), module.join("go.mod"), true)
    }
}

/// What go runs with in folder, for a step that runs it there: its GoRoot's env, or GO_OFFLINE alone when
/// no go.work or go.mod is above it; or the Go the folder's code asks for and this Mac lacks.
pub fn go_env_in(
    go: &Path,
    folder: &Path,
    limit: &Limit,
) -> std::result::Result<std::result::Result<GoEnv, MissingGo>, TimeLimit> {
    Ok(match go_root(go, folder, limit)? {
        None => Ok(go_env("local", false)),
        Some(root) => match &root.toolchain {
            Ok(_) => Ok(root.env()),
            Err(missing) => Err(missing.clone()),
        },
    })
}

/// The bytes of Go source of a package go list described: its GoFiles and CgoFiles, which leave out
/// test files and files its build leaves out.
fn go_source_bytes(package: &Value) -> u64 {
    let dir = Path::new(package["Dir"].as_str().unwrap_or(""));
    ["GoFiles", "CgoFiles"]
        .iter()
        .flat_map(|k| package[k].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter_map(|f| fs::metadata(dir.join(f)).ok())
        .map(|m| m.len())
        .sum()
}

/// How many packages the test-gaps step's warm-up (warm_go_build) compiles at once in the review's
/// sandbox, whose 16 CPUs go test's -p 2 leaves mostly idle while it compiles a cold build cache.
const GO_WARM_PARALLEL: &str = "8";
/// The most Go source, in bytes of its non-test files, of a package outside Go's standard library that
/// the warm-up compiles, eight at a time: compiling a 7.7 MB generated package took 14 to 20 GB, about
/// 2 GB a MB, so 8 at once stay within the sandbox's 32 GiB. Larger ones, and all that
/// import them, are left to go test, two at a time.
const GO_WARM_MAX_BYTES: u64 = 1_000_000;
/// The script that lists, for the warm-up, every package the go test of its arguments ($2 on) builds,
/// as `P<tab>ImportPath<tab>Standard<tab>Dir<tab>Imports`, or `E<tab>ImportPath` for one go can't
/// load, and then the bytes of each such folder's non-test Go files, `S<tab>bytes<tab>Dir`. go ($1)
/// lists them in one go list, into a file in the step's temporary folder, so the sizes, read with
/// wc -c, are those in the environment, where the module cache is.
const GO_WARM_LIST: &str = r#"go=$1; shift
f=$(mktemp) || exit 1
trap 'rm -f "$f"' EXIT
"$go" list -e -deps -test -f '{{if not .ForTest}}{{if or .Error .DepsErrors}}E	{{.ImportPath}}{{else}}P	{{.ImportPath}}	{{.Standard}}	{{.Dir}}	{{join .Imports " "}}{{end}}
{{range .GoFiles}}F	{{$.Dir}}/{{.}}
{{end}}{{range .CgoFiles}}F	{{$.Dir}}/{{.}}
{{end}}{{end}}' "$@" > "$f" || exit 1
grep '^[PE]	' "$f"
grep '^F	' "$f" | cut -f2- | sort -u | tr '\n' '\000' | xargs -0 wc -c 2>/dev/null |
  awk '{ n = $1; p = $0; sub(/^ *[0-9]+ /, "", p); if (p == "total") next; sub(/\/[^\/]*$/, "", p); s[p] += n }
    END { for (d in s) printf "S\t%d\t%s\n", s[d], d }'
"#;

/// Before the test-gaps step's go test in a review's sandbox, whose Go build cache starts empty,
/// compiles at GO_WARM_PARALLEL at once the packages its build needs that go test compiles just as
/// go build does, into the same cache, so go test, two at a time, compiles only what is left: the
/// changed packages, with coverage, those that import them, the packages past GO_WARM_MAX_BYTES and
/// those that import one, and its test binaries. It measures nothing: a package it can't list or
/// build is left to go test, which says why, and it runs only within the step's limit. go's own
/// packages that a coverage build adds (runtime/coverage) come with it.
fn warm_go_build(
    go: &Path,
    root: &GoRoot,
    tested: &[String],
    imports: &HashSet<String>,
    limit: &Limit,
) -> std::result::Result<(), TimeLimit> {
    let Ok(sh) = find("sh") else { return Ok(()) };
    let mut args = vec![
        "-c".to_string(),
        GO_WARM_LIST.to_string(),
        "sh".into(),
        go.display().to_string(),
        "runtime/coverage".into(),
    ];
    args.extend(tested.iter().cloned());
    let (code, out, _) = limit.run(&sh, &args, &root.folder, &pairs(&root.env()))?;
    if code != 0 {
        return Ok(());
    }
    let top = warm_packages(&out, imports);
    limit.note(format!("go build warms {} packages", top.len()));
    if top.is_empty() {
        return Ok(());
    }
    let mut args = vec!["build".to_string(), "-p".into(), GO_WARM_PARALLEL.into()];
    args.extend(top);
    limit.run(go, &args, &root.folder, &pairs(&root.env()))?;
    Ok(())
}

/// The packages warm_go_build hands go build, from GO_WARM_LIST's output: of those go can load that
/// neither are one of the changed packages (imports), nor outside Go's standard library and past
/// GO_WARM_MAX_BYTES, nor import such a one or one go can't load, directly or through others, those
/// no other of them imports, since go build builds what each imports.
fn warm_packages(listed: &str, changed: &HashSet<String>) -> Vec<String> {
    let mut sizes: HashMap<&str, u64> = HashMap::new();
    let mut packages: Vec<(&str, bool, &str, Vec<&str>)> = vec![];
    let mut blocked: HashSet<&str> = changed.iter().map(String::as_str).collect();
    for line in listed.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["S", bytes, dir] => {
                sizes.insert(dir, bytes.parse().unwrap_or(0));
            }
            ["E", path, ..] => {
                blocked.insert(path);
            }
            ["P", path, standard, dir, imports] => packages.push((
                path,
                *standard == "true",
                dir,
                imports.split(' ').filter(|i| !i.is_empty()).collect(),
            )),
            _ => {}
        }
    }
    for (path, standard, dir, _) in &packages {
        if !standard && sizes.get(dir).copied().unwrap_or(0) > GO_WARM_MAX_BYTES {
            blocked.insert(path);
        }
    }
    let graph: HashMap<&str, &Vec<&str>> = packages.iter().map(|(p, _, _, i)| (*p, i)).collect();
    // Whether a package can be built ahead, each package's answer kept, its imports first.
    let mut ok: HashMap<&str, bool> = HashMap::new();
    for (path, ..) in &packages {
        let mut stack = vec![(*path, false)];
        while let Some((at, done)) = stack.pop() {
            if ok.contains_key(at) {
                continue;
            }
            let imports = graph.get(at).map(|i| i.as_slice()).unwrap_or_default();
            if done {
                let fine = !blocked.contains(at)
                    && imports
                        .iter()
                        .all(|i| !blocked.contains(i) && ok.get(i).copied().unwrap_or(true));
                ok.insert(at, fine);
            } else {
                stack.push((at, true));
                stack.extend(
                    imports
                        .iter()
                        .filter(|i| graph.contains_key(*i) && !ok.contains_key(*i))
                        .map(|i| (*i, false)),
                );
            }
        }
    }
    let imported: HashSet<&str> = packages
        .iter()
        .filter(|(p, ..)| ok[p])
        .flat_map(|(_, _, _, i)| i.iter().copied())
        .collect();
    let mut top: Vec<String> = packages
        .iter()
        .filter(|(p, ..)| ok[p] && !imported.contains(p) && *p != "unsafe")
        .map(|(p, ..)| p.to_string())
        .collect();
    top.sort();
    top.dedup();
    top
}

/// Notes in limit how long go test's test binaries ran, from its events: what is left of its time
/// went to building them.
fn note_test_times(limit: &Limit, events: &[Value]) {
    let ends: Vec<(&str, f64)> = events
        .iter()
        .filter(|e| {
            matches!(e["Action"].as_str(), Some("pass" | "fail" | "skip"))
                && e["Test"].as_str().is_none_or(str::is_empty)
        })
        .map(|e| {
            (
                e["Package"].as_str().unwrap_or(""),
                e["Elapsed"].as_f64().unwrap_or(0.0),
            )
        })
        .collect();
    let longest = ends
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_default();
    limit.note(format!(
        "go test ran {} for {:.1}s in all, the longest {:.1}s ({})",
        plural(ends.len(), "test binary", "test binaries"),
        ends.iter().map(|e| e.1).sum::<f64>(),
        longest.1,
        longest.0
    ));
}

/// Why a tested package's tests measured nothing: it didn't build, with go's first error, or its
/// tests stopped before Go recorded what they ran, said as "as when a test panics: ...".
#[derive(Debug, PartialEq)]
enum Lost {
    Build(String),
    Stopped(String),
}

/// The packages of a go test -json run whose tests measured nothing, in the order go said so, each
/// with why: a build that failed, with what the sandbox's memory guard said of a compile it stopped
/// (src/review/go_lock.rs) when it did, or tests that ended without Go's coverage line, as when a
/// test panics or runs past go test's -timeout.
fn lost_packages(events: &[Value], err: &str) -> Vec<(String, Lost)> {
    let guard: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("whooper: "))
        .filter(|l| l.starts_with("the sandbox's memory guard stopped "))
        .collect();
    let failed_builds: HashSet<&str> = events
        .iter()
        .filter(|e| e["FailedBuild"].as_str().is_some_and(|f| !f.is_empty()))
        .filter_map(|e| e["Package"].as_str())
        .collect();
    // What the guard said of package's build: the line naming it, as a compile's does, or a link's,
    // which names none, when only that package didn't build.
    let guard_for = |package: &str| -> Option<String> {
        guard
            .iter()
            .find(|l| l.contains(&format!(" of {package} (")))
            .or_else(|| {
                guard
                    .iter()
                    .find(|l| l.starts_with("the sandbox's memory guard stopped link ("))
                    .filter(|_| failed_builds.len() <= 1)
            })
            .map(|l| l.to_string())
    };
    let no_test = |e: &Value| e["Test"].as_str().is_none_or(str::is_empty);
    let recorded: Vec<&Value> = events
        .iter()
        .filter(|e| {
            e["Action"] == "output"
                && no_test(e)
                && e["Output"]
                    .as_str()
                    .is_some_and(|o| o.contains("coverage: "))
        })
        .map(|e| &e["Package"])
        .collect();
    let mut lost: Vec<(String, Lost)> = vec![];
    for e in events {
        let failed_build = !matches!(
            e.get("FailedBuild"),
            None | Some(Value::Null) | Some(Value::Bool(false))
        ) && e["FailedBuild"] != "";
        let package = e["Package"].as_str().unwrap_or("").to_string();
        let why = if e["Action"] == "fail" && no_test(e) && failed_build {
            Lost::Build(guard_for(&package).unwrap_or_else(|| build_error(events, err)))
        } else if e["Action"] == "fail" && no_test(e) && !recorded.contains(&&e["Package"]) {
            // A test binary the guard stopped is named for its package's last element: calc.test.
            let binary = format!(
                "the sandbox's memory guard stopped {}.test (",
                package.rsplit('/').next().unwrap_or("")
            );
            let panic = first_panic(events, &e["Package"]);
            Lost::Stopped(
                match (guard.iter().find(|l| l.starts_with(&binary)), panic) {
                    (Some(l), _) => format!("as {l}"),
                    (None, Some(p)) => format!("as when a test panics: {p}"),
                    (None, None) => "as when a test panics".into(),
                },
            )
        } else {
            continue;
        };
        if !lost.iter().any(|(p, _)| *p == package) {
            lost.push((package, why));
        }
    }
    if lost.is_empty() && events.iter().any(|e| e["Action"] == "build-fail") {
        let package = events
            .iter()
            .find(|e| e["Action"] == "build-fail")
            .and_then(|e| e["ImportPath"].as_str())
            .unwrap_or("")
            .to_string();
        let why = guard_for(&package).unwrap_or_else(|| build_error(events, err));
        lost.push((package, Lost::Build(why)));
    }
    lost
}

/// go test's -timeout for the test-gaps step's test binaries, in seconds, with left of the step's
/// limit as go test starts: half of it, at least a minute and at most go's own 10 minutes, so a test
/// that hangs panics, and loses only its own package, before the step's limit ends the whole go test.
fn test_timeout(left: Duration) -> u64 {
    (left.as_secs() / 2).clamp(60, 600)
}

/// What the test-gaps step measures of the changed Go lines: go test runs the changed packages' own
/// tests with coverage of all of them, from their GoRoot, so a block counts as run when the tests of any
/// of those packages ran it. A changed file the build on this Mac leaves out is not measured, and limits
/// says so. A changed package that doesn't build, or whose test binary ends without recording what it
/// ran, as when a test panics or runs past go test's -timeout (test_timeout), measures nothing, and its
/// changed files aren't measured, while the other packages' are, and limits names each (lost_packages).
/// Nothing is measured, and reason says why, without the go command, when no changed package in any
/// module measures anything, and at the time limit; a test that fails still measures, and limits names
/// it. A package with more Go source than
/// GO_COVER_MAX_BYTES is left out of go test, and limits, or reason when no other is left, says so.
fn go_coverage(head: &Path, changed: &Changed, limit: &Limit, seconds: f64) -> Part {
    let mut tools: Vec<String> = vec![];
    let missed = |tools: &Vec<String>, reason: String| {
        let text = format!("Whooper did not measure the changed Go lines. {reason}");
        missed_part(tools.clone(), reason, text)
    };
    let go = match find("go") {
        Ok(go) => go,
        Err(not) => return missed(&tools, not.sentence("The go command is not on PATH.")),
    };
    let go_run = |root: &GoRoot, args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        limit.run(&go, &args, &root.folder, &pairs(&root.env()))
    };
    let folders: Vec<(String, PathBuf)> = changed
        .iter()
        .map(|(p, _)| (p.clone(), head.join(dirname(p))))
        .collect();
    let mut roots: Vec<(GoRoot, Vec<PathBuf>)> = vec![];
    let (mut unreachable, mut left_out, mut failed) = (vec![], vec![], vec![]);
    let mut huge: Vec<String> = vec![];
    // The tested packages, and those of them whose tests measured nothing, each with why, and the
    // reason nothing was measured when no package measured anything.
    let (mut packages_tested, mut lost): (usize, Vec<(String, String)>) = (0, vec![]);
    let mut first_reason: Option<String> = None;
    let mut keys: HashMap<String, String> = HashMap::new();
    let mut counts: HashMap<Block, i64> = HashMap::new();
    let body = (|| -> std::result::Result<Option<Part>, TimeLimit> {
        let mut seen = HashSet::new();
        for (_, folder) in &folders {
            if !seen.insert(folder.clone()) {
                continue;
            }
            if let Some(root) = go_root(&go, folder, limit)? {
                match roots.iter_mut().find(|(r, _)| *r == root) {
                    Some((_, members)) => members.push(folder.clone()),
                    None => roots.push((root, vec![folder.clone()])),
                }
            }
        }
        for (path, folder) in &folders {
            if !roots.iter().any(|(_, m)| m.contains(folder)) {
                unreachable.push(path.clone());
            }
        }
        for (root, members) in &roots {
            if let Err(missing) = &root.toolchain {
                let subject = match relative(&root.folder, head).as_str() {
                    "." => "The Go code at the repository's root".to_string(),
                    folder => format!("The Go code in {folder}"),
                };
                return Ok(Some(missed(&tools, missing.needs(&subject))));
            }
            let pattern = |folder: &PathBuf| {
                if *folder == root.folder {
                    ".".to_string()
                } else {
                    format!("./{}", relative(folder, &root.folder))
                }
            };
            let mut args = vec!["list", "-e", "-json=ImportPath,Dir,GoFiles,CgoFiles"];
            let patterns: Vec<String> = members.iter().map(pattern).collect();
            args.extend(patterns.iter().map(String::as_str));
            let (code, out, err) = go_run(root, &args)?;
            if code != 0 {
                return Ok(Some(missed(
                    &tools,
                    format!(
                        "go list did not list the changed packages: {}",
                        build_error(&[], &err)
                    ),
                )));
            }
            let mut packages: HashMap<PathBuf, Value> = HashMap::new();
            for package in serde_json::Deserializer::from_str(&out)
                .into_iter::<Value>()
                .flatten()
            {
                let dir = PathBuf::from(package["Dir"].as_str().unwrap_or(""));
                packages.insert(fs::canonicalize(&dir).unwrap_or(dir), package);
            }
            let mut tested = std::collections::BTreeSet::new();
            let mut imports = HashSet::new();
            for (path, folder) in &folders {
                if !members.contains(folder) {
                    continue;
                }
                let canonical = fs::canonicalize(folder).unwrap_or(folder.clone());
                let package = packages.get(&canonical).cloned().unwrap_or(Value::Null);
                let name = basename(path);
                let files: Vec<&str> = ["GoFiles", "CgoFiles"]
                    .iter()
                    .flat_map(|k| package[k].as_array().into_iter().flatten())
                    .filter_map(Value::as_str)
                    .collect();
                let bytes = go_source_bytes(&package);
                if files.contains(&name) && bytes > GO_COVER_MAX_BYTES {
                    let text = format!(
                        "Whooper did not measure {}: it has {:.1} MB of Go source, and compiling that much with coverage can take about 20 GB of memory.",
                        match relative(folder, head).as_str() {
                            "." => "the package at the repository's root".to_string(),
                            folder => folder.to_string(),
                        },
                        bytes as f64 / 1e6
                    );
                    if !huge.contains(&text) {
                        huge.push(text);
                    }
                } else if files.contains(&name) {
                    keys.insert(
                        path.clone(),
                        format!("{}/{name}", package["ImportPath"].as_str().unwrap_or("")),
                    );
                    tested.insert(pattern(folder));
                    imports.insert(package["ImportPath"].as_str().unwrap_or("").to_string());
                } else {
                    left_out.push(path.clone());
                }
            }
            if tested.is_empty() {
                continue;
            }
            let tested: Vec<String> = tested.into_iter().collect();
            let coverpkg = format!("-coverpkg={}", tested.join(","));
            let mut shown = vec![
                "go".to_string(),
                "test".into(),
                "-count=1".into(),
                "-p".into(),
                GO_TEST_PARALLEL.into(),
                coverpkg.clone(),
            ];
            shown.extend(tested.iter().cloned());
            tools.push(shown_command(
                &relative(&root.folder, head),
                &format!("{} {}", shown_env(&root.env()), shell_join(&shown)),
            ));
            if on_provider() {
                warm_go_build(&go, root, &tested, &imports, limit)?;
            }
            let scratch = tempfile::tempdir().map_err(|_| TimeLimit)?;
            let profile_path = scratch.path().join("coverage.out");
            let mut args: Vec<String> = vec![
                "test".into(),
                "-json".into(),
                "-count=1".into(),
                "-p".into(),
                GO_TEST_PARALLEL.into(),
                coverpkg,
            ];
            args.push(format!("-coverprofile={}", profile_path.display()));
            args.push(format!("-timeout={}s", test_timeout(limit.left())));
            args.extend(tested.iter().cloned());
            let (code, out, err) = limit.run(&go, &args, &root.folder, &pairs(&root.env()))?;
            let profile = fsx::read_text(&profile_path).unwrap_or_default();
            let events = json_lines(&out);
            note_test_times(limit, &events);
            if events.is_empty() && code != 0 {
                return Ok(Some(missed(
                    &tools,
                    format!("go test did not run: {}", build_error(&[], &err)),
                )));
            }
            // A package that didn't build, or whose tests stopped before Go recorded what they
            // ran, measures nothing; the rest still do, and limits says which didn't.
            let here = lost_packages(&events, &err);
            // When no package here measured anything, the first one's why is the step's reason if no
            // other module measures anything either.
            if here.len() >= tested.len() && first_reason.is_none() {
                let (package, why) = &here[0];
                first_reason = Some(match why {
                    Lost::Build(error) => {
                        format!("The Go code at the head does not build: {error}")
                    }
                    Lost::Stopped(detail) => format!(
                        "The tests of {package} stopped before Go recorded what they ran, {detail}."
                    ),
                });
            }
            packages_tested += tested.len().max(here.len());
            for (package, why) in here {
                let why = match why {
                    Lost::Build(error) => format!("{package} did not build: {error}"),
                    Lost::Stopped(detail) => format!(
                        "the tests of {package} stopped before Go recorded what they ran, {detail}"
                    ),
                };
                lost.push((package, why));
            }
            for e in &events {
                if e["Action"] == "fail"
                    && !lost.iter().any(|(p, _)| e["Package"] == p.as_str())
                    && let Some(test) = e["Test"]
                        .as_str()
                        .filter(|t| !t.is_empty() && !t.contains('/'))
                {
                    failed.push(format!("{test} in {}", e["Package"].as_str().unwrap_or("")));
                }
            }
            for (block, count) in coverage_counts(&profile) {
                let entry = counts.entry(block).or_insert(0);
                *entry = (*entry).max(count);
            }
        }
        Ok(None)
    })();
    match body {
        Err(TimeLimit) => {
            return missed(
                &tools,
                format!(
                    "The tests ran past Whooper's {} limit.",
                    limit_text(seconds)
                ),
            );
        }
        Ok(Some(part)) => return part,
        Ok(None) => {}
    }
    if packages_tested > 0 && lost.len() >= packages_tested {
        return missed(&tools, first_reason.unwrap_or_default());
    }
    if tools.is_empty() && !huge.is_empty() {
        return missed(&tools, huge.join(" "));
    }
    if tools.is_empty() {
        let all: Vec<String> = left_out.iter().chain(unreachable.iter()).cloned().collect();
        return missed(
            &tools,
            format!(
                "Whooper found no package go test can run for the changed Go files: {}.",
                listed(&all, 5)
            ),
        );
    }
    // Each block's lines: an end at column 1 holds none of its line.
    let mut spans: HashMap<String, Vec<(i64, i64, i64)>> = HashMap::new();
    for ((file, start, _, end, end_column), count) in &counts {
        spans.entry(file.clone()).or_default().push((
            *start,
            if *end_column > 1 { *end } else { end - 1 },
            *count,
        ));
    }
    let (mut ran, mut not_run) = (0, vec![]);
    let mut unmeasured: Vec<String> = vec![];
    for (path, lines) in changed {
        let Some(key) = keys.get(path) else { continue };
        if lost
            .iter()
            .any(|(package, _)| key.rsplit_once('/').map(|(p, _)| p) == Some(package))
        {
            unmeasured.push(path.clone());
            continue;
        }
        for &n in lines {
            let found: Vec<i64> = spans
                .get(key)
                .into_iter()
                .flatten()
                .filter(|(s, e, _)| *s <= n && n <= *e)
                .map(|(_, _, c)| *c)
                .collect();
            if let Some(&most) = found.iter().max() {
                if most > 0 {
                    ran += 1;
                } else {
                    not_run.push((path.clone(), n));
                }
            }
        }
    }
    let mut limits = vec![
        "Go counts a line as run when any part of it ran: in `a && b`, the line counts as run even when b never ran.".to_string(),
        CHECKED.into(),
        OWN_TESTS.into(),
    ];
    if !failed.is_empty() {
        let they = if failed.len() == 1 { "it" } else { "they" };
        limits.push(format!(
            "{} failed: {}. Go recorded the lines {they} ran before {they} failed, so they count as run.",
            plural(failed.len(), "test", "tests"),
            listed(&failed, 5)
        ));
    }
    if !lost.is_empty() {
        let whys: Vec<String> = lost.iter().map(|(_, why)| why.clone()).collect();
        limits.push(format!(
            "Whooper measured the tests of {} of {} packages: {}. So it did not measure {}{}, and the other changed lines count only the tests that ran.",
            packages_tested - lost.len(),
            packages_tested,
            whys.join("; "),
            plural(unmeasured.len(), "changed Go file", "changed Go files"),
            if unmeasured.is_empty() {
                String::new()
            } else {
                format!(" ({})", listed(&unmeasured, 5))
            }
        ));
    }
    limits.extend(huge);
    if !left_out.is_empty() {
        limits.push(format!(
            "The build {} leaves out {}, so Whooper did not measure {}: {}.",
            if on_provider() {
                "in the review's environment"
            } else {
                "on this Mac"
            },
            plural(left_out.len(), "changed Go file", "changed Go files"),
            if left_out.len() == 1 { "it" } else { "them" },
            listed(&left_out, 5)
        ));
    }
    if !unreachable.is_empty() {
        limits.push(format!(
            "Whooper found no Go module for {}, so it did not measure {}: {}.",
            plural(unreachable.len(), "changed Go file", "changed Go files"),
            if unreachable.len() == 1 { "it" } else { "them" },
            listed(&unreachable, 5)
        ));
    }
    Part {
        tools,
        reason: None,
        missed: None,
        lines: not_run,
        ran,
        limits,
    }
}

/// path made absolute and without . and .. parts, and with its links resolved where it exists.
fn real(path: &Path) -> PathBuf {
    if let Ok(p) = fs::canonicalize(path) {
        return p;
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// A path relative to base, as os.path.relpath writes it.
fn relpath(path: &Path, base: &Path) -> String {
    let (p, b): (Vec<_>, Vec<_>) = (path.components().collect(), base.components().collect());
    let common = p.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = vec!["..".into(); b.len() - common];
    parts.extend(
        p[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

/// What the test-gaps step measures of the changed JavaScript and TypeScript lines, one part for each
/// package: the folder of the package.json nearest above a file. A package's tests run once when its
/// package.json names Vitest or Jest, in its test script first and then in its dependencies, and its
/// dependencies are installed, which in the head's worktree only the repo's setup script does, with
/// coverage of the package's changed files as an LCov report.
fn node_coverage(
    head: &Path,
    commit: &str,
    changed: &Changed,
    limit: &Limit,
    seconds: f64,
) -> Vec<Part> {
    let mut packages: Vec<(Option<String>, Vec<String>)> = vec![];
    for (path, _) in changed {
        let mut folder = Some(dirname(path).to_string());
        while let Some(f) = &folder {
            if head.join(f).join("package.json").is_file() {
                break;
            }
            folder = if f.is_empty() {
                None
            } else {
                Some(dirname(f).to_string())
            };
        }
        match packages.iter_mut().find(|(f, _)| *f == folder) {
            Some((_, paths)) => paths.push(path.clone()),
            None => packages.push((folder, vec![path.clone()])),
        }
    }
    let ansi = Regex::new(r"\x1b\[[0-9;]*m").unwrap();
    let lines_of: HashMap<&String, &Vec<i64>> = changed.iter().map(|(p, l)| (p, l)).collect();
    // Each package's part when its tests can't run, or what its run takes. Every package is ready
    // before any runs, so the tests Vitest runs can be capped across all of them.
    let mut ready: Vec<std::result::Result<Ready, Part>> = vec![];
    for (folder, paths) in packages {
        let them = if paths.len() == 1 { "it" } else { "them" };
        let missed = |why: &str| node_missed(folder.as_deref(), &paths, vec![], why);
        let Some(folder_name) = folder.clone() else {
            ready.push(Err(missed("")));
            continue;
        };
        let top = head.join(&folder_name);
        let manifest = match fs::read_to_string(top.join("package.json")) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) => v,
                Err(e) => {
                    ready.push(Err(missed(&format!(
                        "its package.json cannot be read: {e}"
                    ))));
                    continue;
                }
            },
            Err(e) => {
                ready.push(Err(missed(&format!(
                    "its package.json cannot be read: {e}"
                ))));
                continue;
            }
        };
        let script = manifest["scripts"]["test"].as_str().unwrap_or("");
        let depends: HashSet<&str> = ["dependencies", "devDependencies"]
            .iter()
            .filter_map(|k| manifest[k].as_object())
            .flat_map(|o| o.keys().map(String::as_str))
            .collect();
        let runner = NODE_RUNNERS
            .iter()
            .find(|(name, _)| {
                Regex::new(&format!(r"\b{name}\b"))
                    .unwrap()
                    .is_match(script)
            })
            .or_else(|| NODE_RUNNERS.iter().find(|(name, _)| depends.contains(name)));
        let Some((runner, name)) = runner else {
            ready.push(Err(missed(
                "its package.json names neither Vitest nor Jest",
            )));
            continue;
        };
        let program = top
            .ancestors()
            .filter(|f| f.starts_with(head))
            .find_map(|f| {
                use std::os::unix::fs::PermissionsExt;
                let bin = f.join("node_modules/.bin").join(runner);
                match crate::review::env_step::remote() {
                    Some(remote) => remote.is_executable(&bin),
                    None => fs::metadata(&bin).is_ok_and(|m| m.permissions().mode() & 0o111 != 0),
                }
                .then_some(bin)
            });
        let Some(program) = program else {
            ready.push(Err(missed(&format!("its dependencies are not installed: Whooper found no node_modules/.bin/{runner} there or in a folder above it, which the repo's setup script would install"))));
            continue;
        };
        if let Err(not) = find("node") {
            ready.push(Err(missed(&not.or("the node command is not on PATH"))));
            continue;
        }
        let Ok(scratch) = tempfile::tempdir() else {
            ready.push(Err(missed("Whooper could not make a temporary folder")));
            continue;
        };
        let prefix = format!("{folder_name}/");
        let files: Vec<String> = paths
            .iter()
            .map(|p| {
                if folder_name.is_empty() {
                    p.clone()
                } else {
                    p.strip_prefix(&prefix).unwrap_or(p).to_string()
                }
            })
            .collect();
        let globs: Vec<String> = files.iter().map(|f| glob_escape(f)).collect();
        let found = if *runner == "vitest" {
            match crate::importers::importers(head, commit, &folder_name, &paths) {
                Ok(found) => Some(found),
                Err(e) => {
                    ready.push(Err(missed(&format!(
                        "Whooper could not find the tests that import {them}: {e}"
                    ))));
                    continue;
                }
            }
        } else {
            None
        };
        ready.push(Ok(Ready {
            folder: folder_name,
            paths,
            top,
            runner,
            name,
            program,
            scratch,
            files,
            globs,
            found,
        }));
    }
    let mut found: Vec<&mut crate::importers::Importers> = ready
        .iter_mut()
        .filter_map(|r| r.as_mut().ok()?.found.as_mut())
        .collect();
    crate::importers::cap_in_all(&mut found);
    let mut parts = vec![];
    for r in ready {
        let Ready {
            folder: folder_name,
            paths,
            top,
            runner,
            name,
            program,
            scratch,
            files,
            globs,
            found,
        } = match r {
            Ok(r) => r,
            Err(part) => {
                parts.push(part);
                continue;
            }
        };
        let them = if paths.len() == 1 { "it" } else { "them" };
        let mut tools = vec![];
        let missed = |tools: &Vec<String>, why: &str| {
            node_missed(Some(&folder_name), &paths, tools.clone(), why)
        };
        let prefix = format!("{folder_name}/");
        let of_package = |p: &String| p.strip_prefix(&prefix).unwrap_or(p).to_string();
        let (tests, farther, capped, cut) = match &found {
            Some(f) => (
                f.tests.iter().map(of_package).collect(),
                f.farther,
                f.capped,
                f.cut,
            ),
            None => (vec![], 0, 0, 0),
        };
        let (shown, rest) = node_arguments(runner, &files, &tests, &globs, scratch.path());
        let mut words = vec![relpath(&program, &top)];
        words.extend(shown.iter().cloned());
        tools.push(shown_command(
            &folder_name,
            &format!("CI=true npm_config_offline=true {}", shell_join(&words)),
        ));
        let args: Vec<String> = shown.iter().chain(rest.iter()).cloned().collect();
        let (code, out, err) = match limit.run(&program, &args, &top, &NODE_OFFLINE) {
            Ok(r) => r,
            Err(TimeLimit) => {
                parts.push(missed(
                    &tools,
                    &format!("its tests ran past Whooper's {} limit", limit_text(seconds)),
                ));
                continue;
            }
        };
        let Some(report) = fsx::read_text(&scratch.path().join("lcov.info")) else {
            let printed = ansi.replace_all(&format!("{err}\n{out}"), "").into_owned();
            let first = printed
                .split('\n')
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string())
                .unwrap_or_else(|| format!("it exited with code {code}"));
            parts.push(missed(
                &tools,
                &format!("{name} wrote no coverage report: {first}"),
            ));
            continue;
        };
        let mut counts: HashMap<String, HashMap<i64, i64>> = HashMap::new();
        for (source, lines) in lcov_counts(&report) {
            let file = real(&top.join(&source));
            if let Ok(rel) = file.strip_prefix(head) {
                counts.insert(rel.to_string_lossy().into_owned(), lines);
            }
        }
        let absent: Vec<String> = paths
            .iter()
            .filter(|p| !counts.contains_key(*p))
            .cloned()
            .collect();
        if absent.len() == paths.len() {
            parts.push(missed(
                &tools,
                &format!("{name}'s report covers none of {them}, as when the package's coverage settings leave {them} out"),
            ));
            continue;
        }
        let (mut ran, mut not_run) = (0, vec![]);
        for path in &paths {
            let Some(lines) = counts.get(path) else {
                continue;
            };
            for n in lines_of[path].iter() {
                if let Some(&c) = lines.get(n) {
                    if c > 0 {
                        ran += 1;
                    } else {
                        not_run.push((path.clone(), *n));
                    }
                }
            }
        }
        let where_ = if folder_name.is_empty() {
            "the root package".to_string()
        } else {
            folder_name.clone()
        };
        let mut limits = vec![
            "Vitest and Jest count a line as run when a statement that starts on it ran: in `a && b`, the line counts as run even when b never ran, and the other lines of a statement that spans several lines do not count.".to_string(),
            CHECKED.into(),
            if runner == "vitest" { IMPORTING_TESTS } else { RELATED_TESTS }.into(),
        ];
        if capped > 0 || cut > 0 {
            let most = match cut {
                0 => format!("at most {} a package", crate::importers::MOST_TESTS),
                _ => format!(
                    "at most {} a package and {} across the PR's packages",
                    crate::importers::MOST_TESTS,
                    crate::importers::MOST_IN_ALL
                ),
            };
            limits.push(format!(
                "Whooper ran {} of the {} test files in {where_} that import the changed files, directly or through other files, the nearest first, as it runs {most} so one change's tests fit the step's time limit.",
                tests.len(),
                tests.len() + farther,
            ));
        } else if farther > 0 {
            limits.push(format!(
                "Whooper ran the {} in {where_} nearest the changed files and left out {farther} more that import them only through more files, as one change can reach most of a large package's tests that way.",
                plural(tests.len(), "test file", "test files"),
            ));
        }
        if code != 0 {
            limits.push(format!("{name} exited with code {code} in {where_}, as it does when a test fails; the lines the tests ran count as run."));
        }
        if !absent.is_empty() {
            let it = if absent.len() == 1 { "it" } else { "them" };
            limits.push(format!(
                "{name}'s report in {where_} covers none of {}, as when the package's coverage settings leave {it} out, so Whooper did not measure {it}: {}.",
                plural(absent.len(), "changed file", "changed files"),
                listed(&absent, 5)
            ));
        }
        parts.push(Part {
            tools,
            reason: None,
            missed: None,
            lines: not_run,
            ran,
            limits,
        });
    }
    parts
}

/// A package whose tests can run, and what its run takes, as node_coverage finds it.
struct Ready {
    folder: String,
    paths: Vec<String>,
    top: PathBuf,
    runner: &'static str,
    name: &'static str,
    program: PathBuf,
    scratch: tempfile::TempDir,
    files: Vec<String>,
    globs: Vec<String>,
    found: Option<crate::importers::Importers>,
}

/// The part of the package at folder, None when no package.json is above its changed paths, that
/// Whooper did not measure, since why.
fn node_missed(folder: Option<&str>, paths: &[String], tools: Vec<String>, why: &str) -> Part {
    let files = listed(paths, 5);
    let count = plural(paths.len(), "changed file", "changed files");
    let them = if paths.len() == 1 { "it" } else { "them" };
    let text = match folder {
        None => format!(
            "Whooper did not measure {count}, since no package.json is above {them}: {files}."
        ),
        Some(f) => format!(
            "Whooper did not measure {count} in {}, since {why}: {files}.",
            if f.is_empty() { "the root package" } else { f }
        ),
    };
    missed_part(tools, text.clone(), text)
}

fn order_of(patch: &str) -> HashMap<String, usize> {
    let mut order = HashMap::new();
    for (i, f) in diff_files(patch).into_iter().enumerate() {
        order.entry(f.path).or_insert(i);
    }
    order
}

/// Whether the test-gaps step measures any of run's diff: whether it adds lines to the Go,
/// JavaScript, or TypeScript code the step measures (changed_code). Without, the step saves no file.
pub fn measures(run: &Path) -> bool {
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let Ok((head, _)) = crate::checkouts::worktrees(run) else {
        return false;
    };
    let (go, node) = changed_code(&head, fsx::str_of(&item, "head_sha").unwrap_or(""), &patch);
    !go.is_empty() || !node.is_empty()
}

/// whooper step test-gaps: writes test_gaps.json in run. The changed Go lines and each package's
/// changed JavaScript and TypeScript lines are each a part, measured in that order within one limit, and
/// the file holds them all. It is measured when a part is, and otherwise not, with the first part's
/// reason. A PR whose diff adds no such line gets no file.
pub fn test_gaps_within(run: &Path, seconds: f64) -> Result<()> {
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let (head, _) = crate::checkouts::worktrees(run)?;
    let (go, node) = changed_code(&head, fsx::str_of(&item, "head_sha").unwrap_or(""), &patch);
    // In a review's sandbox the step's Go goes before the agent's, which reads what it saves: it
    // holds the sandbox's Go lock from before its first go command until its go test ends.
    if !go.is_empty() {
        crate::review::env_step::hold_go(seconds);
    }
    crate::review::env_step::said_go_lock();
    if go.is_empty() && node.is_empty() {
        return Ok(());
    }
    let limit = Limit::new(seconds);
    let mut parts = vec![];
    if !go.is_empty() {
        parts.push(go_coverage(&head, &go, &limit, seconds));
        crate::review::env_step::release_go();
    }
    let commit = fsx::str_of(&item, "head_sha").unwrap_or("");
    parts.extend(node_coverage(&head, commit, &node, &limit, seconds));
    let measured: Vec<&Part> = parts.iter().filter(|p| p.reason.is_none()).collect();
    let missed: Vec<&Part> = parts.iter().filter(|p| p.reason.is_some()).collect();
    let order = order_of(&patch);
    let mut lines: Vec<(String, i64)> = measured.iter().flat_map(|p| p.lines.clone()).collect();
    lines.sort_by_key(|(p, n)| (order.get(p).copied().unwrap_or(usize::MAX), *n));
    let ran: usize = measured.iter().map(|p| p.ran).sum();
    let mut limits: Vec<String> = measured.iter().flat_map(|p| p.limits.clone()).collect();
    let skip = if measured.is_empty() { 1 } else { 0 };
    limits.extend(missed.iter().skip(skip).filter_map(|p| p.missed.clone()));
    let others: Vec<String> = diff_files(&patch)
        .into_iter()
        .filter(|f| {
            !f.added.is_empty() && !matches!(language_of(&f.path), None | Some("go" | "javascript"))
        })
        .map(|f| f.path)
        .collect();
    if !others.is_empty() {
        limits.push(format!(
            "Whooper measures only Go, JavaScript, and TypeScript code so far, so it left out {}: {}.",
            plural(others.len(), "changed file in another language", "changed files in other languages"),
            listed(&others, 5)
        ));
    }
    let mut unique = vec![];
    for l in limits {
        if !unique.contains(&l) {
            unique.push(l);
        }
    }
    let tools: Vec<String> = parts.iter().flat_map(|p| p.tools.clone()).collect();
    let tool = if tools.is_empty() {
        if go.is_empty() { "" } else { "go test" }.to_string()
    } else {
        tools.join("; ")
    };
    let gaps = json!({
        "measured": !measured.is_empty(),
        "reason": if measured.is_empty() { json!(missed[0].reason) } else { Value::Null },
        "tool": tool,
        "lines": lines.iter().map(|(p, n)| json!({"path": p, "line": n, "status": "not_run"})).collect::<Vec<_>>(),
        "summary": {"changed_lines": ran + lines.len(), "run": ran, "not_run": lines.len()},
        "limits": unique,
    });
    eevee_os::fs::write_atomic(
        &run.join("test_gaps.json"),
        fsx::pretty(&gaps).as_bytes(),
        0o600,
    )?;
    // How long each command took, for a step that takes long; nothing reads it but a person.
    let _ = eevee_os::fs::write_atomic(
        &run.join("test-gaps.log"),
        limit.timings().as_bytes(),
        0o600,
    );
    Ok(())
}

pub const MUTATION_SECONDS: f64 = 900.0;
/// test_gaps.json shows at most this many survived or caught lines a file.
const MUTATION_LINES_PER_FILE: usize = 7;
/// gremlins gives each changed line's tests its coverage run's time times this: each change compiles its
/// package again in a copy, so gremlins' own 3 ran out on every change in a small package, and 10 did not.
const MUTATION_TIMEOUT_COEFFICIENT: u32 = 10;
const MUTATION_WORKERS: u32 = 2;

/// What gremlins 0.6.0 changes each operator to, by the name its report gives each kind of change.
fn mutations(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "ARITHMETIC_BASE" => &[("+", "-"), ("-", "+"), ("*", "/"), ("/", "*"), ("%", "*")],
        "CONDITIONALS_BOUNDARY" => &[(">", ">="), (">=", ">"), ("<", "<="), ("<=", "<")],
        "CONDITIONALS_NEGATION" => &[
            ("==", "!="),
            ("!=", "=="),
            (">", "<="),
            (">=", "<"),
            ("<", ">="),
            ("<=", ">"),
        ],
        "INCREMENT_DECREMENT" => &[("++", "--"), ("--", "++")],
        "INVERT_NEGATIVES" => &[("-", "+")],
        _ => &[],
    }
}

/// git settings for the git diff gremlins runs to find the changed lines, which win over the run's own:
/// paths relative to the folder it starts in, no lines around each change, since gremlins takes a hunk's
/// lines as one range from its first added line, and no color, which gremlins cannot read; the rest keep
/// the user's git config from changing the patch's shape.
const MUTATION_GIT: [(&str, &str); 20] = [
    ("diff.relative", "true"),
    ("diff.context", "0"),
    ("color.diff", "false"),
    ("diff.interHunkContext", "0"),
    ("diff.algorithm", "myers"),
    ("diff.indentHeuristic", "true"),
    ("diff.suppressBlankEmpty", "false"),
    ("diff.renames", "true"),
    ("diff.renameLimit", "1000"),
    ("diff.orderFile", "/dev/null"),
    ("core.quotePath", "true"),
    ("core.bigFileThreshold", "512m"),
    ("core.attributesFile", "/dev/null"),
    ("diff.ignoreSubmodules", "none"),
    ("diff.submodule", "short"),
    ("diff.noprefix", "false"),
    ("diff.srcPrefix", "a/"),
    ("diff.dstPrefix", "b/"),
    ("diff.mnemonicPrefix", "false"),
    ("core.abbrev", "12"),
];

/// How gremlins runs in a review's environment on a provider: `sh -c ON_PROVIDER sh <merge base>
/// <gremlins> <args>`, with a git and a go first on PATH that answer two of its commands, and run every
/// other as it is. The environment's repository holds the head and the merge base without their
/// history, where git finds no merge base, so gremlins' `git diff --merge-base <merge base>` runs as
/// `git diff <merge base>`, the same diff, since the merge base is Whooper's own (gremlins 0.7's
/// `git -C <folder> diff --relative --merge-base <merge base>` too). And the setup fetched
/// the modules there, with no network since, whose zips it may have deleted, which only `go mod
/// download` reads; so gremlins' `go mod download`, which it runs only so the download's time stays out
/// of its coverage run's, does nothing, and a module the build lacks fails its tests instead. gremlins
/// gets GOROOT, the Go that go runs in the folder it starts in: it tests each change in a copy of the
/// module in a temporary folder, where an image's go that picks its Go by the nearest .go-version, as
/// Whooper's review images' does, finds none and runs its default Go, unless given a GOROOT.
const ON_PROVIDER: &str = r#"base=$1
shift
git=$(command -v git) || { echo "ERROR: git is not on PATH" >&2; exit 127; }
go=$(command -v go) || { echo "ERROR: go is not on PATH" >&2; exit 127; }
fail() { echo "ERROR: Whooper could not make the git and go it runs gremlins with" >&2; exit 125; }
goroot=$("$go" env GOROOT) && [ -n "$goroot" ] || fail
shim=$(mktemp -d) || fail
trap 'rm -rf "$shim"' EXIT
cat > "$shim/git" <<'SHIM' || fail
#!/bin/sh
n=$#
while [ "$n" -gt 0 ]; do
  a=$1
  shift
  n=$((n - 1))
  if [ "$a" = --merge-base ] && [ "$n" -gt 0 ] && [ "$1" = "$WHOOPER_MERGE_BASE" ]; then
    continue
  fi
  set -- "$@" "$a"
done
exec "$WHOOPER_GIT" "$@"
SHIM
cat > "$shim/go" <<'SHIM' || fail
#!/bin/sh
if [ "$#" = 2 ] && [ "$1" = mod ] && [ "$2" = download ]; then
  exit 0
fi
exec "$WHOOPER_GO" "$@"
SHIM
chmod +x "$shim/git" "$shim/go" || fail
GOROOT=$goroot WHOOPER_MERGE_BASE=$base WHOOPER_GIT=$git WHOOPER_GO=$go PATH=$shim:$PATH "$@""#;

/// What gremlins changed at line and column, a byte offset counted from 1, of text, in a change of kind,
/// in words, such as `>` to `>=`, or the kind's name when Whooper does not know what it changes there.
pub fn mutation_change(text: &str, line: i64, column: i64, kind: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let at = if line > 0 && line as usize <= lines.len() {
        let bytes = lines[line as usize - 1].as_bytes();
        let from = ((column - 1).max(0) as usize).min(bytes.len());
        String::from_utf8_lossy(&bytes[from..]).into_owned()
    } else {
        String::new()
    };
    let mut table: Vec<&(&str, &str)> = mutations(kind).iter().collect();
    table.sort_by_key(|(op, _)| std::cmp::Reverse(op.len()));
    match table.iter().find(|(op, _)| at.starts_with(op)) {
        Some((op, to)) => format!("`{op}` to `{to}`"),
        None => format!("gremlins's {kind} change at column {column}"),
    }
}

/// The folders gremlins runs in: each of folders but one inside another in the same module.
fn outermost(head: &Path, folders: Vec<String>) -> Vec<String> {
    // gremlins in a folder changes the lines of the folders below it too, but runs only the tests of
    // its own module, so a folder below in another module, one with a go.mod of its own, runs on its own.
    let module_of = |f: &str| {
        head.join(f)
            .ancestors()
            .find(|a| a.join("go.mod").is_file())
            .map(Path::to_path_buf)
    };
    let all: Vec<(String, Option<PathBuf>)> =
        folders.iter().map(|f| (f.clone(), module_of(f))).collect();
    all.iter()
        .filter(|(f, m)| {
            !all.iter()
                .any(|(o, n)| o != f && (o.is_empty() || f.starts_with(&format!("{o}/"))) && n == m)
        })
        .map(|(f, _)| f.clone())
        .collect()
}

/// whooper step mutation: adds to test_gaps.json which of the changed Go lines tests ran gremlins
/// changed in one small way with the tests of the line's package passing all the same, survived, or one
/// failing, caught. gremlins runs once in the folder of each changed Go file, but for one inside another
/// such folder, with --diff at the merge base, which on a provider reaches it through ON_PROVIDER, so it
/// changes only lines the diff adds and its own coverage run finds a test runs; first the Go files the
/// run changed or added in the head's worktree get their committed text back, or go. A line shows one
/// change, a surviving one first, and a file at most MUTATION_LINES_PER_FILE lines. Without a
/// test_gaps.json that measured lines, or without changed Go lines, it changes nothing. A folder with a
/// package past GO_COVER_MAX_BYTES in it or below is left out, and limits says so.
pub fn mutation_within(run: &Path, seconds: f64) -> Result<()> {
    let Some(mut gaps) = read_object(&run.join("test_gaps.json")) else {
        return Ok(());
    };
    if gaps.get("measured") != Some(&Value::Bool(true)) {
        return Ok(());
    }
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let (head, _) = crate::checkouts::worktrees(run)?;
    let commit = fsx::str_of(&item, "head_sha").unwrap_or("").to_string();
    let merge_base = fsx::str_of(&item, "merge_base").unwrap_or("").to_string();
    let (changed, node_changed) = changed_code(&head, &commit, &patch);
    if changed.is_empty() {
        return Ok(());
    }
    let (program, missing) = find_go_tool("gremlins");
    let mut folders: Vec<String> = changed
        .iter()
        .map(|(p, _)| dirname(p).to_string())
        .collect();
    folders.sort();
    folders.dedup();
    let (mut tools, mut problems, mut results, mut skipped) = (vec![], vec![], vec![], vec![]);
    // find_go_tool finds gremlins only with go on PATH.
    if let (Some(program), Some(go)) = (&program, which("go")) {
        for edited in edited_files(&head, &[".go"]).unwrap_or_default() {
            let out = Command::new("git")
                .arg("-C")
                .arg(&head)
                .args([
                    "--no-lazy-fetch",
                    "cat-file",
                    "blob",
                    &format!("{commit}:{edited}"),
                ])
                .output_locked()?;
            if out.status.success() {
                fs::write(head.join(&edited), out.stdout)?;
            } else {
                let _ = fs::remove_file(head.join(&edited));
            }
        }
        let limit = Limit::new(seconds);
        // The git config entries the environment holds stay.
        let count: usize = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let mut git_env: Vec<(String, String)> = vec![(
            "GIT_CONFIG_COUNT".into(),
            (count + MUTATION_GIT.len()).to_string(),
        )];
        for (i, (key, value)) in MUTATION_GIT.iter().enumerate() {
            git_env.push((format!("GIT_CONFIG_KEY_{}", count + i), key.to_string()));
            git_env.push((format!("GIT_CONFIG_VALUE_{}", count + i), value.to_string()));
        }
        let options = [
            "--workers".to_string(),
            MUTATION_WORKERS.to_string(),
            "--timeout-coefficient".into(),
            MUTATION_TIMEOUT_COEFFICIENT.to_string(),
        ];
        // gremlins builds every package in its folder and below with coverage (go test ./<folder>/...)
        // before it changes a line, so a folder with a package past GO_COVER_MAX_BYTES there is left
        // out, as the test-gaps step leaves that package out, and a changed folder below it with none
        // still runs on its own.
        let mut kept = vec![];
        for folder in &folders {
            let Ok(Ok(go_env)) = go_env_in(&go, &head.join(folder), &limit) else {
                kept.push(folder.clone());
                continue;
            };
            let args: Vec<String> = ["list", "-e", "-json=Dir,GoFiles,CgoFiles", "./..."]
                .map(String::from)
                .into();
            let out = match limit.run(&go, &args, &head.join(folder), &pairs(&go_env)) {
                Ok((_, out, _)) => out,
                Err(TimeLimit) => String::new(),
            };
            let huge = serde_json::Deserializer::from_str(&out)
                .into_iter::<Value>()
                .flatten()
                .map(|p| (go_source_bytes(&p), p))
                .find(|(bytes, _)| *bytes > GO_COVER_MAX_BYTES);
            let Some((bytes, package)) = huge else {
                kept.push(folder.clone());
                continue;
            };
            let at = |f: &Path| match relative(f, &head).as_str() {
                "." => "the repository's root".to_string(),
                f => f.to_string(),
            };
            let dir = PathBuf::from(package["Dir"].as_str().unwrap_or(""));
            let (place, package) = (at(&head.join(folder)), at(&dir));
            let which = if place == package {
                "it has".to_string()
            } else {
                format!("{package}, below it, has")
            };
            skipped.push(format!(
                "Whooper did not run gremlins in {place}: {which} {:.1} MB of Go source, and building that much with coverage can take about 20 GB of memory.",
                bytes as f64 / 1e6
            ));
        }
        folders = outermost(&head, kept);
        let scratch = tempfile::tempdir()?;
        for (i, folder) in folders.iter().enumerate() {
            let place = if folder.is_empty() {
                "the repository's root".to_string()
            } else {
                folder.clone()
            };
            let late = format!(
                "gremlins ran past Whooper's {} limit, so Whooper has no survived or caught lines in {place}.",
                limit_text(seconds)
            );
            let go_env = match go_env_in(&go, &head.join(folder), &limit) {
                Ok(Ok(env)) => env,
                Ok(Err(missing)) => {
                    problems.push(format!(
                        "Whooper did not run gremlins in {place}. {}",
                        missing.needs("Its Go code")
                    ));
                    continue;
                }
                Err(TimeLimit) => {
                    problems.push(late);
                    continue;
                }
            };
            // On this Mac gremlins finds first on PATH the go of the GOROOT go runs in the folder: it
            // tests each change in a copy of the module in a temporary folder, where a version
            // manager's go (asdf's, mise's, goenv's), which picks its Go by the nearest .go-version
            // or .tool-versions, finds none and runs its default Go, which GOTOOLCHAIN=local then
            // keeps. A plain go is the same go either way. ON_PROVIDER gives gremlins GOROOT instead.
            let mut path = None;
            if !on_provider() {
                let args = ["env".to_string(), "GOROOT".into()];
                match limit.run(&go, &args, &head.join(folder), &pairs(&go_env)) {
                    Ok((0, out, _)) if !out.trim().is_empty() => {
                        let bin = Path::new(out.trim()).join("bin");
                        let inherited = std::env::var_os("PATH").unwrap_or_default();
                        let folders = std::iter::once(bin).chain(std::env::split_paths(&inherited));
                        path = std::env::join_paths(folders)
                            .ok()
                            .map(|p| p.to_string_lossy().into_owned());
                    }
                    // gremlins then runs the go PATH finds, as it did before.
                    Ok(_) => {}
                    Err(TimeLimit) => {
                        problems.push(late);
                        continue;
                    }
                }
            }
            let env: Vec<(&str, &str)> = pairs(&go_env)
                .into_iter()
                .chain(git_env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .chain(path.as_deref().map(|p| ("PATH", p)))
                .collect();
            let report = scratch.path().join(format!("{i}.json"));
            let mut shown = vec![
                "gremlins".to_string(),
                "unleash".into(),
                "--diff".into(),
                merge_base.clone(),
            ];
            shown.extend(options.iter().cloned());
            tools.push(shown_command(
                folder,
                &format!("{} {}", shown_env(&go_env), shell_join(&shown)),
            ));
            let mut args = vec![
                "unleash".to_string(),
                "--diff".into(),
                merge_base.clone(),
                "--output".into(),
            ];
            args.push(report.display().to_string());
            args.extend(options.iter().cloned());
            // On a provider gremlins gets the merge base Whooper knows, and no download.
            let (run_program, run_args) = if on_provider() {
                let mut given = vec![
                    "-c".to_string(),
                    ON_PROVIDER.to_string(),
                    "sh".into(),
                    merge_base.clone(),
                    program.display().to_string(),
                ];
                given.extend(args.iter().cloned());
                (PathBuf::from("/bin/sh"), given)
            } else {
                (program.clone(), args.clone())
            };
            let (code, out, err) =
                match limit.run(&run_program, &run_args, &head.join(folder), &env) {
                    Ok(r) => r,
                    Err(TimeLimit) => {
                        problems.push(late);
                        continue;
                    }
                };
            match fs::read_to_string(&report) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // gremlins writes no report when it finds nothing to change.
                    if code != 0 {
                        let error = err
                            .split('\n')
                            .rev()
                            .find_map(|l| l.strip_prefix("ERROR: ").map(str::to_string))
                            .or_else(|| {
                                format!("{out}\n{err}")
                                    .split('\n')
                                    .rev()
                                    .find(|l| !l.trim().is_empty())
                                    .map(|l| l.trim().to_string())
                            })
                            .unwrap_or_else(|| format!("it exited with code {code}"));
                        // The failing test, or else the failing package, as when its TestMain
                        // exits or its test binary crashes.
                        let lines = || out.split('\n');
                        let failed = lines()
                            .find(|l| l.starts_with("--- FAIL: "))
                            .map(|l| l.trim().to_string())
                            .or_else(|| {
                                lines()
                                    .find(|l| l.starts_with("FAIL\t"))
                                    .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                            })
                            .map(|l| format!(" ({l})"))
                            .unwrap_or_default();
                        problems.push(format!(
                            "gremlins stopped in {place} before it changed a line: {error}{failed}."
                        ));
                    }
                }
                Err(e) => problems.push(format!(
                    "Whooper could not read gremlins's report for {place}: {e}."
                )),
                Ok(text) => match serde_json::from_str::<Value>(&text) {
                    Ok(found) if found["files"].is_array() => {
                        for file in found["files"].as_array().unwrap() {
                            let name = file["file_name"].as_str().unwrap_or("");
                            let path = normalize(&if folder.is_empty() {
                                name.to_string()
                            } else {
                                format!("{folder}/{name}")
                            });
                            for mutant in file["mutations"].as_array().into_iter().flatten() {
                                results.push((path.clone(), mutant.clone()));
                            }
                        }
                    }
                    Ok(_) => problems.push(format!(
                        "Whooper could not read gremlins's report for {place}: 'files'."
                    )),
                    Err(e) => problems.push(format!(
                        "Whooper could not read gremlins's report for {place}: {e}."
                    )),
                },
            }
        }
    }
    let added: HashMap<String, std::collections::BTreeSet<i64>> = diff_files(&patch)
        .into_iter()
        .map(|f| (f.path, f.added))
        .collect();
    let not_run: HashSet<(String, i64)> = gaps
        .get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| Some((l["path"].as_str()?.to_string(), l["line"].as_i64()?)))
        .collect();
    let changed_paths: HashSet<&String> = changed.iter().map(|(p, _)| p).collect();
    let mut texts: HashMap<String, String> = HashMap::new();
    type Best<'s> = ((bool, i64), &'s str, String);
    let mut best: Vec<((String, i64), Best)> = vec![];
    for (path, mutant) in &results {
        let line = mutant["line"].as_i64();
        let status = match mutant["status"].as_str() {
            Some("LIVED") => "survived",
            Some("KILLED") => "caught",
            _ => continue,
        };
        let Some(line) = line else { continue };
        if !changed_paths.contains(path)
            || !added.get(path).is_some_and(|a| a.contains(&line))
            || not_run.contains(&(path.clone(), line))
        {
            continue;
        }
        let column = mutant["column"].as_i64().unwrap_or(0);
        let rank = (status != "survived", column);
        let at = best.iter().position(|(k, _)| *k == (path.clone(), line));
        if at.is_none_or(|i| rank < best[i].1.0) {
            let text = texts
                .entry(path.clone())
                .or_insert_with(|| committed(&head, &commit, path).unwrap_or_default());
            let change = mutation_change(text, line, column, mutant["type"].as_str().unwrap_or(""));
            let value = (rank, status, change);
            match at {
                Some(i) => best[i].1 = value,
                None => best.push(((path.clone(), line), value)),
            }
        }
    }
    type Entry<'s> = (bool, i64, &'s str, String);
    let mut by_file: Vec<(String, Vec<Entry>)> = vec![];
    for ((path, line), (rank, status, change)) in best {
        let entry = (rank.0, line, status, change);
        match by_file.iter_mut().find(|(p, _)| *p == path) {
            Some((_, list)) => list.push(entry),
            None => by_file.push((path, vec![entry])),
        }
    }
    let (mut lines, mut limits): (Vec<Value>, Vec<String>) = (vec![], vec![]);
    for (path, mut entries) in by_file {
        entries.sort();
        for (_, line, status, change) in entries.iter().take(MUTATION_LINES_PER_FILE) {
            lines.push(json!({"path": path, "line": line, "status": status, "change": change}));
        }
        if entries.len() > MUTATION_LINES_PER_FILE {
            limits.push(format!(
                "Whooper shows at most {MUTATION_LINES_PER_FILE} survived or caught lines a file, survived first, so it left out {} of {path}.",
                plural(entries.len() - MUTATION_LINES_PER_FILE, "line", "lines")
            ));
        }
    }
    if let Some(missing) = missing {
        limits.push(format!("{missing}, so Whooper did not change the changed Go lines on purpose to see whether a test catches the change (mutation testing)."));
    } else if problems.len() < folders.len() {
        limits.insert(0, "Whooper changed each changed Go line that tests ran with gremlins, one small change at a time, such as `>` to `>=`, and ran the tests of the line's package again: survived when every test still passed, caught when one failed. gremlins changes only arithmetic, comparisons, increments, and negative signs, so other lines, and lines only another package's tests run, show neither.".into());
    }
    if !node_changed.is_empty() {
        limits.push("Whooper changes only Go lines on purpose, so JavaScript and TypeScript lines show neither survived nor caught.".into());
    }
    let order = order_of(&patch);
    let survived = lines.iter().filter(|l| l["status"] == "survived").count();
    let caught = lines.iter().filter(|l| l["status"] == "caught").count();
    let mut all_lines: Vec<Value> = gaps
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    all_lines.extend(lines);
    all_lines.sort_by_key(|l| {
        (
            l["path"]
                .as_str()
                .and_then(|p| order.get(p).copied())
                .unwrap_or(order.len()),
            l["line"].as_i64().unwrap_or(0),
        )
    });
    gaps.insert("lines".into(), Value::Array(all_lines));
    let tool = match gaps
        .get("tool")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        Some(t) => std::iter::once(t.to_string())
            .chain(tools)
            .collect::<Vec<_>>()
            .join("; "),
        None => tools.join("; "),
    };
    gaps.insert("tool".into(), json!(tool));
    let mut summary = gaps
        .get("summary")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    summary.insert("survived".into(), json!(survived));
    summary.insert("caught".into(), json!(caught));
    gaps.insert("summary".into(), Value::Object(summary));
    let mut all_limits: Vec<Value> = gaps
        .get("limits")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    all_limits.extend(
        limits
            .into_iter()
            .chain(problems)
            .chain(skipped)
            .map(Value::String),
    );
    gaps.insert("limits".into(), Value::Array(all_limits));
    eevee_os::fs::write_atomic(
        &run.join("test_gaps.json"),
        fsx::pretty(&Value::Object(gaps)).as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// A relative path without . and .. parts, as posixpath.normpath writes it.
pub fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_the_memory_guard_stopped_or_whose_tests_crashed_is_lost_and_says_why() {
        let events: Vec<Value> = [
            r#"{"ImportPath":"ex/big [ex/big.test]","Action":"build-output","Output":"ex/big: compile: signal: killed\n"}"#,
            r#"{"ImportPath":"ex/big [ex/big.test]","Action":"build-fail"}"#,
            r#"{"Action":"fail","Package":"ex/big","FailedBuild":"ex/big [ex/big.test]"}"#,
            r#"{"Action":"output","Package":"ex/ok","Output":"coverage: 50.0% of statements in ex/big, ex/ok\n"}"#,
            r#"{"Action":"fail","Package":"ex/ok","Test":"TestA"}"#,
            r#"{"Action":"fail","Package":"ex/ok"}"#,
            r#"{"Action":"output","Package":"ex/hang","Output":"panic: test timed out after 5m0s\n"}"#,
            r#"{"Action":"fail","Package":"ex/hang"}"#,
        ]
        .iter()
        .map(|e| serde_json::from_str(e).unwrap())
        .collect();
        let err = "whooper: the sandbox's memory guard stopped compile of ex/big (12000 MiB), as the sandbox used 29000 of its 32768 MiB, which past its limit would stop the whole sandbox\n";
        assert_eq!(
            lost_packages(&events, err),
            vec![
                ("ex/big".to_string(), Lost::Build("the sandbox's memory guard stopped compile of ex/big (12000 MiB), as the sandbox used 29000 of its 32768 MiB, which past its limit would stop the whole sandbox".into())),
                ("ex/hang".to_string(), Lost::Stopped("as when a test panics: panic: test timed out after 5m0s".into())),
            ]
        );
        // Without the guard's line, go's own first error says why.
        assert_eq!(
            lost_packages(&events[..3], "")[0].1,
            Lost::Build("ex/big: compile: signal: killed".into())
        );
        // A line naming another package's compile isn't this one's, when two didn't build.
        let mut two = events[..3].to_vec();
        two.push(
            serde_json::from_str(
                r#"{"Action":"fail","Package":"ex/two","FailedBuild":"ex/two [ex/two.test]"}"#,
            )
            .unwrap(),
        );
        let lost = lost_packages(&two, err);
        assert!(
            matches!(&lost[0].1, Lost::Build(w) if w.contains("of ex/big (")),
            "{lost:?}"
        );
        assert_eq!(
            lost[1].1,
            Lost::Build("ex/big: compile: signal: killed".into())
        );
        // A test binary the guard stopped is its package's, and a link line isn't another's.
        let hang = [
            serde_json::from_str::<Value>(r#"{"Action":"fail","Package":"ex/calc"}"#).unwrap(),
            serde_json::from_str::<Value>(r#"{"Action":"fail","Package":"ex/app","FailedBuild":"ex/app [ex/app.test]"}"#).unwrap(),
            serde_json::from_str::<Value>(r#"{"ImportPath":"ex/app [ex/app.test]","Action":"build-output","Output":"app/app.go:3:1: syntax error\n"}"#).unwrap(),
        ];
        let test_stop = "whooper: the sandbox's memory guard stopped calc.test (3000 MiB), as the sandbox used 29000 of its 32768 MiB, which past its limit would stop the whole sandbox\n";
        let lost = lost_packages(&hang, test_stop);
        assert!(
            matches!(&lost[0].1, Lost::Stopped(w) if w.starts_with("as the sandbox's memory guard stopped calc.test (")),
            "{lost:?}"
        );
        assert_eq!(
            lost[1].1,
            Lost::Build("app/app.go:3:1: syntax error".into())
        );
        // A link's line names no package; it is the one failed build's.
        let link = "whooper: the sandbox's memory guard stopped link (3000 MiB), as the sandbox used 29000 of its 32768 MiB, which past its limit would stop the whole sandbox\n";
        assert!(
            matches!(&lost_packages(&events[..3], link)[0].1, Lost::Build(w) if w.starts_with("the sandbox's memory guard stopped link (")),
        );
        assert_eq!(test_timeout(Duration::from_secs(30)), 60);
        assert_eq!(test_timeout(Duration::from_secs(900)), 450);
        assert_eq!(test_timeout(Duration::from_secs(3000)), 600);
    }

    #[test]
    fn the_warm_up_builds_the_packages_go_test_compiles_as_go_build_does_and_no_large_one() {
        // app is changed; lib imports nothing but fmt; gen is large, and api imports it; util imports
        // app; broken go can't load, and uses imports it; runtime is large, but Go's own.
        let listed = [
            "P\tfmt\ttrue\t/go/src/fmt\tio runtime",
            "P\tio\ttrue\t/go/src/io\t",
            "P\truntime\ttrue\t/go/src/runtime\tunsafe",
            "P\tunsafe\ttrue\t/go/src/unsafe\t",
            "P\truntime/coverage\ttrue\t/go/src/runtime/coverage\tio",
            "P\tex/lib\tfalse\t/m/lib\tfmt",
            "P\tex/gen\tfalse\t/m/gen\tfmt",
            "P\tex/api\tfalse\t/m/api\tex/gen ex/lib",
            "P\tex/app\tfalse\t/m/app\tex/lib",
            "P\tex/util\tfalse\t/m/util\tex/app",
            "E\tex/broken",
            "P\tex/uses\tfalse\t/m/uses\tex/broken io",
            "S\t3000000\t/go/src/runtime",
            "S\t1000001\t/m/gen",
            "S\t1000000\t/m/lib",
            "S\t10\t/m/app",
        ]
        .join("\n");
        let changed = HashSet::from(["ex/app".to_string()]);
        assert_eq!(
            warm_packages(&listed, &changed),
            ["ex/lib", "runtime/coverage"]
        );
        assert!(warm_packages("", &changed).is_empty());
    }

    #[test]
    fn go_source_bytes_counts_the_files_go_list_names_and_not_the_tests() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.go"), "x".repeat(300)).unwrap();
        fs::write(dir.path().join("c.go"), "x".repeat(20)).unwrap();
        fs::write(dir.path().join("a_test.go"), "x".repeat(5000)).unwrap();
        let package = json!({"Dir": dir.path(), "GoFiles": ["a.go"], "CgoFiles": ["c.go"],
                             "TestGoFiles": ["a_test.go"]});
        assert_eq!(go_source_bytes(&package), 320);
    }

    #[test]
    fn coverage_and_lcov_keep_the_highest_count() {
        let counts = coverage_counts("mode: set\nm/p.go:3.1,5.2 1 0\nm/p.go:3.1,5.2 1 1\n");
        assert_eq!(counts[&("m/p.go".to_string(), 3, 1, 5, 2)], 1);
        let lcov = lcov_counts("SF:a.ts\nDA:1,0\nDA:1,2,abc\nend_of_record\nDA:9,9\n");
        assert_eq!(lcov, vec![("a.ts".to_string(), HashMap::from([(1, 2)]))]);
    }

    #[test]
    fn words_are_quoted_and_globs_escaped_for_a_person_to_type() {
        assert_eq!(
            shell_join(&["go".into(), "a b".into(), "it's".into(), String::new()]),
            "go 'a b' 'it'\"'\"'s' ''"
        );
        assert_eq!(shown_command("pkg", "go test"), "(cd pkg && go test)");
        assert_eq!(
            glob_escape("routes/[id]/page.tsx"),
            "routes/\\[id\\]/page.tsx"
        );
        assert_eq!(normalize("a/./b/../c"), "a/c");
    }

    #[test]
    fn go_versions_sort_as_go_sorts_them_and_go_mod_lines_give_them() {
        let key = |v| go_version_key(v).unwrap();
        assert!(key("1.26") < key("1.26beta1"));
        assert!(key("1.26beta1") < key("1.26rc1"));
        assert!(key("1.26rc1") < key("1.26.0"));
        assert!(key("1.26.2") < key("1.26.10"));
        assert!(key("1.26.10") < key("1.27.2"));
        assert_eq!(go_version_key("1.26.x"), None);
        let text = "module m\n\ngo 1.26.10 // the floor\n\ntoolchain go1.27.2\n";
        assert_eq!(go_line(text, "go").as_deref(), Some("1.26.10"));
        assert_eq!(go_line(text, "toolchain").as_deref(), Some("1.27.2"));
        assert_eq!(go_line("module m\ntoolchain default\n", "toolchain"), None);
    }

    #[test]
    fn a_mutation_names_the_operator_gremlins_changed() {
        assert_eq!(
            mutation_change("if a >= b {", 1, 6, "CONDITIONALS_BOUNDARY"),
            "`>=` to `>`"
        );
        assert_eq!(
            mutation_change("x", 1, 1, "OTHER"),
            "gremlins's OTHER change at column 1"
        );
    }
}
