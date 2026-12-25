//! The user's config file, ~/.config/wooper/config.toml: where it is, what it holds, the checks every
//! command runs on it, the schedule, and the settings a settings form reads and saves.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::civil::{Date, DateTime, Time};
use serde_json::{Map, Value, json};
use toml_edit::{DocumentMut, Item};

use crate::agent::Agent;
use crate::fail;
use crate::fsx::{self, Object, Result};
use eevee_os::settings::Settings;

/// The jobs the config's [jobs] may run on an AI of their own, instead of the one `ai` names for every
/// job (Wooper::agent). A request's resolution runs on the reviews' AI.
pub const JOBS: [&str; 5] = ["review", "ask", "poll", "rewrite_places", "swarm"];
/// What the settings form shows for a job that [jobs] leaves to `ai`.
const SAME_AI: &str = "Same as above";
pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
/// wooper-poll's time limit when the config's [poll] leaves out timeout_minutes.
pub const POLL_TIMEOUT_MINUTES: i64 = 10;
/// wooper-review's time limit when the config's [review] leaves out timeout_minutes.
pub const REVIEW_TIMEOUT_MINUTES: i64 = 45;
/// The least and most [review] timeout_minutes may be: 3 seconds, and far past any review, about 69
/// days, which a deadline (an Instant) can still add.
const MIN_REVIEW_MINUTES: f64 = 0.05;
const MAX_REVIEW_MINUTES: f64 = 100_000.0;

/// wooper-ask's time limit when the config's [ask] leaves out timeout_minutes.
pub const ASK_TIMEOUT_MINUTES: i64 = 30;
/// The most [ask] timeout_minutes may be. Prompting Time kills ask, explain-code, and request at
/// their manifest timeout_seconds, 5400, with SIGKILL to their process group, which misses the agent
/// each starts in a session of its own, so the agent would keep running. This limit keeps each one
/// stopping its agent itself first, with 30 minutes left for its checkout, stack reads, and cleanup.
pub const MAX_ASK_MINUTES: f64 = 60.0;
/// How many days wooper clean leaves a review's setup snapshot on its provider, for the review's
/// asks there, when the config's [ask] leaves out provider_snapshot_days (src/clean.rs).
pub const PROVIDER_SNAPSHOT_DAYS: i64 = 14;
/// How long an ask conversation's session on a provider waits for its next message before eevee
/// pauses it, deleting its environment (src/ask_chat.rs), when the config's [ask] leaves out
/// provider_idle_minutes.
pub const PROVIDER_IDLE_MINUTES: f64 = 15.0;
/// How long a review's sandbox on a provider stays after the review for its follow-ups, without
/// one, when the config's [review] leaves out sandbox_keep_minutes (src/kept.rs); 0 keeps none.
pub const SANDBOX_KEEP_MINUTES: f64 = 10.0;
/// The most [review] sandbox_keep_minutes may be: a kept sandbox lives kept::KEEP_LIFETIME at most.
pub const MAX_SANDBOX_KEEP_MINUTES: f64 = 120.0;
/// The CPUs and memory of a sandbox `wooper sandbox run` opens (src/sandbox_check.rs) when the
/// config's [check] leaves out resources.
pub const CHECK_CPU: &str = "8";
pub const CHECK_MEMORY: &str = "16Gi";
/// A fix agent's time limit (wooper fixes) when the config's [fixes] leaves out timeout_minutes.
pub const FIXES_TIMEOUT_MINUTES: f64 = 30.0;
/// The test-gaps step's time limit (src/gaps.rs) when the config's [review] leaves out
/// test_gaps_minutes: the Go tests rarely took past 77 s, but a large frontend PR's related tests did,
/// such as 36 Vitest files that took 187 s at 16 CPUs.
pub const TEST_GAPS_MINUTES: f64 = 10.0;
/// The most [review] test_gaps_minutes may be: twice the 14.6 minutes one large Go repo's tests took with
/// one heavy Go build at a time. A step's own environment on a provider lives for the longest step
/// (src/review/env_step.rs's LIFETIME); the review's sandbox lives past its deadline by the step's
/// limit (src/review/env_place.rs), so the review's own timeout_minutes need not exceed it.
pub const MAX_TEST_GAPS_MINUTES: f64 = 30.0;
/// How long a review may show no activity before its watchdog calls it stalled (src/watch.rs), when
/// the config's [review] leaves out stall_minutes.
pub const REVIEW_STALL_MINUTES: f64 = 10.0;
/// How many reviews a round runs at once on this Mac when the config's [review] leaves out
/// local_parallel, and the most it may set: each review holds two worktrees and its setup script's
/// services, such as databases, and its steps start language servers and test runs.
pub const REVIEW_PARALLEL: i64 = 3;
pub const MAX_REVIEW_PARALLEL: i64 = 8;
/// How many reviews a round runs at once when they run on a provider and the config's [review] leaves
/// out provider_parallel, and the most it may set. The provider's environments hold the setup and the
/// agents, so the Mac keeps only each review's fetch, checkouts, GitHub reads, and connections step;
/// each review still holds a setup environment, then the agent's and one for each step that runs the
/// PR's code, each at its environment file's resources, 8 CPUs by default: 12 such environments
/// at once fit the author's CoreWeave team (2026-12-20), so 5 reviews do, and a quota refusal holds
/// the rest (src/round.rs). 32 bounds what the Mac's side of the reviews still runs at once.
pub const PROVIDER_PARALLEL: i64 = 5;
pub const MAX_PROVIDER_PARALLEL: i64 = 32;
/// How many sessions of the review agent each review runs at once, when the config's [review] leaves
/// out sessions, and the most it may set (src/sessions.rs). Two sessions of one model catch findings a
/// single bad session leaks; each extra session holds its own two worktrees and setup script's services.
pub const REVIEW_SESSIONS: i64 = 2;
pub const MAX_REVIEW_SESSIONS: i64 = 4;
/// The 1-minute load average per CPU core above which a round starts at most LIGHT_PARALLEL reviews at
/// once, when the config's [review] leaves out busy_load_per_cpu. 2.5 sits above the 1.5 to 2 a core
/// a Mac running a few reviews and a language server usually shows, so the rule holds a round only on
/// an unusually busy Mac; 1.5 held it most of the day.
pub const BUSY_LOAD_PER_CPU: f64 = 2.5;
/// How often wooper run syncs the reviews' PRs with GitHub when the config's [sync] leaves out
/// interval_minutes: often, since a sync within the [schedule] hours starts the re-reviews it queues,
/// and cheap, about 7 of GitHub's 5,000 GraphQL points an hour for 25 PRs, so 84 an hour.
pub const SYNC_INTERVAL_MINUTES: i64 = 5;
/// How long a PR stays quiet before a re-review or follow-up a sync queued for it starts, when the
/// config's [sync] leaves out settle_minutes (src/settle.rs).
pub const SETTLE_MINUTES: i64 = 5;
/// The size in GB (1024^3 bytes) above which each round trims the reviews' Go build cache, when the
/// config's [review] leaves out go_cache_gb (src/clean.rs). Reviews build Go on their provider, so the
/// cache holds only what fix agents and asks on this Mac build.
pub const GO_CACHE_GB: f64 = 8.0;
/// The size in GB (1024^3 bytes) above which each round trims the node_modules folders the checkout
/// folders keep from one review to the next, when the config's [review] leaves out node_modules_gb
/// (src/clean.rs). One frontend install of a large repo takes about 3 GB, and a folder unused for a day
/// loses its installs anyway (clean::trim_idle).
pub const NODE_MODULES_GB: f64 = 8.0;
/// How many days of each repo's default branch wooper backfill fills in the clone's file contents
/// for, when the config's [cache] leaves out history_days (src/backfill.rs).
pub const HISTORY_DAYS: i64 = 365;
/// The size in GB above which wooper backfill drops the file contents a repo's clone fetched, when
/// the config's [cache] leaves out clone_gb (src/backfill.rs).
pub const CLONE_GB: f64 = 2.0;

/// Wooper's folder: the program's own folder's parent, which holds schemas/, prompts/, queries/,
/// examples/, and lib/.
pub fn root() -> PathBuf {
    // Unit tests run from wherever Cargo puts test binaries, which newer Cargo nests deeper.
    if cfg!(test) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    }
    let exe = env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(p).ok())
        .unwrap_or_default();
    // bin/wooper, or target/<profile>/wooper while developing.
    let bin = exe.parent().unwrap_or(Path::new("."));
    let up = bin.parent().unwrap_or(Path::new("."));
    if up.file_name().is_some_and(|n| n == "target")
        || up
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == "target")
    {
        let mut folder = up.to_path_buf();
        while folder.file_name().is_some_and(|n| n != "target") {
            folder.pop();
        }
        folder.pop();
        return folder;
    }
    up.to_path_buf()
}

/// $WOOPER_CONFIG, else wooper/config.toml under $XDG_CONFIG_HOME (default ~/.config).
pub fn config_path() -> PathBuf {
    if let Some(path) = env::var_os("WOOPER_CONFIG").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    base("XDG_CONFIG_HOME", ".config")
        .join("wooper")
        .join("config.toml")
}

/// An XDG base folder: $variable, else ~/default.
pub fn base(variable: &str, default: &str) -> PathBuf {
    env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(default))
}

/// Wooper's folder under an XDG base folder, such as $XDG_STATE_HOME/wooper.
pub fn xdg_dir(variable: &str, default: &str) -> PathBuf {
    base(variable, default).join("wooper")
}

/// The state folder, $XDG_STATE_HOME/wooper (default ~/.local/state/wooper), as eevee-os finds a
/// program's state folder for every product (eevee_os::dirs).
pub fn state_dir() -> Result<PathBuf> {
    eevee_os::dirs::state_dir("wooper", None).map_err(|e| fsx::Exit::new(1, format!("wooper: {e}")))
}

/// The folder of the repos' clones, wooper/repos under $XDG_CACHE_HOME (default ~/.cache).
pub fn repos_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache").join("repos")
}

/// The partial clone of repo that reviews check out from: <owner>-<name> in repos_dir.
pub fn repo_clone(repo: &str) -> PathBuf {
    repos_dir().join(repo.replace('/', "-"))
}

/// The config, read as JSON values, with the folder it is in.
pub struct Config {
    pub values: Object,
    pub dir: PathBuf,
}

/// A TOML document's values as JSON, keeping integers and floats apart.
pub fn to_json(item: &Item) -> Value {
    match item {
        Item::None => Value::Null,
        Item::Value(value) => value_json(value),
        Item::Table(table) => Value::Object(
            table
                .iter()
                .map(|(k, v)| (k.to_string(), to_json(v)))
                .collect(),
        ),
        Item::ArrayOfTables(tables) => Value::Array(
            tables
                .iter()
                .map(|t| {
                    Value::Object(t.iter().map(|(k, v)| (k.to_string(), to_json(v))).collect())
                })
                .collect(),
        ),
    }
}

fn value_json(value: &toml_edit::Value) -> Value {
    use toml_edit::Value as V;
    match value {
        V::String(s) => json!(s.value()),
        V::Integer(i) => json!(*i.value()),
        V::Float(f) => json!(*f.value()),
        V::Boolean(b) => json!(*b.value()),
        V::Datetime(d) => json!(d.value().to_string()),
        V::Array(a) => Value::Array(a.iter().map(value_json).collect()),
        V::InlineTable(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.to_string(), value_json(v)))
                .collect(),
        ),
    }
}

fn parse(text: &str, path: &Path) -> Result<Object> {
    let document: DocumentMut = text
        .parse()
        .map_err(|e| fsx::Exit::new(1, format!("wooper: {} is not TOML: {e}", path.display())))?;
    match to_json(document.as_item()) {
        Value::Object(map) => Ok(map),
        _ => Ok(Map::new()),
    }
}

/// The config file's text, or "" when there is none, so Wooper runs on its defaults until the first
/// settings set writes the file.
fn read_config(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => fail!("wooper: can't read {}: {e}", path.display()),
    }
}

/// Reads the config, without checking it.
pub fn load() -> Result<Config> {
    let path = config_path();
    let values = parse(&read_config(&path)?, &path)?;
    Ok(Config {
        values,
        dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
    })
}

/// The environment variable whose JSON object, when set, lies over the config's values for this
/// command and every command it starts, such as {"review": {"sessions": 1}}: how wooper
/// review-local-work and wooper swarm apply their options to the review and the asks they start.
/// Each table merges key by key; any other value replaces the config's.
pub const OVERLAY: &str = "WOOPER_SETTINGS";

/// Lays overlay over values, table by table.
pub fn lay_over(values: &mut Object, overlay: &Object) {
    for (key, value) in overlay {
        match (values.get_mut(key), value) {
            (Some(Value::Object(table)), Value::Object(over)) => lay_over(table, over),
            _ => {
                values.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Reads the config, with OVERLAY's settings over it, and runs the checks every command runs as it
/// starts (check), so an overlay's settings must pass them too.
pub fn load_checked() -> Result<(Config, Limits)> {
    let mut config = load()?;
    if let Ok(text) = std::env::var(OVERLAY) {
        let Ok(Value::Object(overlay)) = serde_json::from_str::<Value>(&text) else {
            fail!("wooper: {OVERLAY} holds no JSON object: {text}")
        };
        lay_over(&mut config.values, &overlay);
    }
    let limits = check(&config.values)?;
    Ok((config, limits))
}

/// A table of the config, or an empty one.
pub fn table<'a>(values: &'a Object, key: &str) -> &'a Object {
    static EMPTY: std::sync::OnceLock<Object> = std::sync::OnceLock::new();
    values
        .get(key)
        .and_then(Value::as_object)
        .unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

/// [user] github_login, the login Wooper reads and posts to GitHub as, or "" when the config has none.
pub fn github_login(values: &Object) -> String {
    table(values, "user")
        .get("github_login")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The AI reviews run on, when its reviews need [agents.<ai>] review_model and it has none: Claude
/// Code's and Devin's do, and Codex runs on its own default.
pub fn review_model_missing(values: &Object) -> Option<Agent> {
    let agent = Agent::from_name(&job_agent(values, "review"))?;
    let has = table(table(values, "agents"), agent.name()).contains_key("review_model");
    (agent != Agent::Codex && !has).then_some(agent)
}

/// A string the config must hold, such as [user] github_login.
pub fn required<'a>(values: &'a Object, section: &str, key: &str) -> Result<&'a str> {
    match table(values, section).get(key).and_then(Value::as_str) {
        Some(value) => Ok(value),
        None => fail!(
            "wooper: the config's [{section}] has no {key}; see {}",
            config_path().display()
        ),
    }
}

/// The time limits of the commands that run agents, in minutes, and how many reviews a round runs at
/// once.
pub struct Limits {
    pub poll: i64,
    pub review: f64,
    pub ask: f64,
    /// [review] test_gaps_minutes: the test-gaps step's time limit.
    pub test_gaps: f64,
    /// [review] stall_minutes.
    pub review_stall: f64,
    /// [ask] provider_snapshot_days: how many days wooper clean leaves a review's setup snapshot on
    /// its provider for its asks.
    pub provider_snapshot_days: i64,
    /// [ask] provider_idle_minutes: how long an ask conversation's session on a provider waits for
    /// its next message before it pauses.
    pub provider_idle: f64,
    /// [review] local_parallel and provider_parallel: how many reviews a round runs at once on this
    /// Mac, and on a provider (round::parallel_for).
    pub local_parallel: usize,
    pub provider_parallel: usize,
    /// [review] sessions: the review agent's sessions per review, merged by code (src/sessions.rs).
    pub sessions: usize,
    /// [review] sandbox_keep_minutes: how long a review's sandbox on a provider stays for its
    /// follow-ups without one (src/kept.rs); 0 keeps none.
    pub sandbox_keep: f64,
    /// [check] resources: the CPUs and memory of a sandbox `wooper sandbox run` opens.
    pub check_resources: eevee_sandbox::types::Resources,
    /// [swarm] agents, angles, and timeout_minutes: how many agents wooper swarm starts, the angles
    /// it gives them, in order, and each agent's time limit, else [ask] timeout_minutes.
    pub swarm_agents: usize,
    pub swarm_angles: Vec<String>,
    pub swarm_timeout: Option<f64>,
    /// [fixes] timeout_minutes: a fix agent's time limit (src/fixes.rs).
    pub fixes_timeout: f64,
    /// [local]: what wooper review-local-work does unless its options say otherwise.
    pub local: LocalSettings,
    /// [review] skip: the steps of STEPS a review of a PR leaves out.
    pub review_skip: Vec<String>,
    pub busy_load_per_cpu: f64,
    pub go_cache_gb: f64,
    pub node_modules_gb: f64,
    pub history_days: i64,
    pub clone_gb: f64,
}

/// How much a review's agent may do without asking, [agents.<agent>] review_level, and a fix
/// agent's, fixes_level: auto, the CLI's own safe mode, which refuses what it doesn't allow since
/// nobody answers; ask, where each approval the agent asks for waits on the review's page for the
/// user's answer; or full, everything allowed but what Wooper's deny list names on this Mac (agent::deny), which
/// eevee runs on this Mac only because the setting, or its default, says so. Left out, each runs at
/// the level that asks the user nothing (review_default, fixes_default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewLevel {
    Auto,
    Ask,
    Full,
}

impl ReviewLevel {
    const NAMES: [(&str, ReviewLevel); 3] = [
        ("auto", ReviewLevel::Auto),
        ("ask", ReviewLevel::Ask),
        ("full", ReviewLevel::Full),
    ];

    /// Its name in the config, as eevee names the level too: auto, ask, or full.
    pub fn name(self) -> &'static str {
        ReviewLevel::NAMES
            .iter()
            .find(|(_, level)| *level == self)
            .map_or("auto", |(name, _)| name)
    }

    fn from_name(name: &str) -> Option<ReviewLevel> {
        ReviewLevel::NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, level)| *level)
    }

    /// The level agent's reviews run at when its table names none: full on Devin, whose smart mode
    /// asks about the scripts and compound commands a review routinely runs, with the deny list
    /// refusing what would harm; auto on Claude Code and Codex, which ask nothing there.
    pub fn review_default(agent: &str) -> ReviewLevel {
        match agent {
            "devin" => ReviewLevel::Full,
            _ => ReviewLevel::Auto,
        }
    }

    /// The level agent's fix agent runs at when its table names none: full on Devin and Claude Code,
    /// with the deny list, since their auto modes ask or refuse the installs, tests, and commits fixes
    /// need; auto on Codex, which can't deny a command by name, whose workspace-write sandbox runs
    /// those in the fix's checkout without asking and refuses writes outside it.
    pub fn fixes_default(agent: &str) -> ReviewLevel {
        match agent {
            "devin" | "claude" => ReviewLevel::Full,
            _ => ReviewLevel::Auto,
        }
    }
}

/// Fails for a review_level or fixes_level an agent's table names that Wooper can't run
/// (ReviewLevel).
fn review_levels(values: &Object) -> Result<()> {
    for agent in Agent::ALL {
        for key in ["review_level", "fixes_level"] {
            let Some(given) = table(table(values, "agents"), agent.name()).get(key) else {
                continue;
            };
            let name = agent.name();
            let Some(level) = given.as_str().and_then(ReviewLevel::from_name) else {
                fail!(
                    "wooper: [agents.{name}] {key} is {}; it takes auto, ask, or full; see {}",
                    shown(given),
                    config_path().display()
                )
            };
            // eevee runs a one-shot Claude (run_once) at full only on a provider, and a Claude
            // session takes no answer schema, which the review's findings need. A fix agent answers
            // in text, so it runs as a session at any level.
            if agent == Agent::Claude && key == "review_level" && level != ReviewLevel::Auto {
                fail!(
                    "wooper: [agents.claude] review_level is {}, but Claude Code reviews run only at auto on this Mac: a Claude review returns its findings as a structured answer, which only a one-shot run gives, and eevee runs a one-shot Claude only at auto here; see {}",
                    given.as_str().unwrap_or_default(),
                    config_path().display()
                )
            }
        }
    }
    Ok(())
}

/// The permission-rule lists an agent's table may hold, in its CLI's syntax, each with the flag that
/// drops Wooper's defaults: Devin's rules a review at auto allows, and Devin's and Claude Code's
/// rules a review or fix agent is denied (agent::deny). Codex has no rules by name.
const RULE_LISTS: [(&str, &str, &str); 4] = [
    ("devin", "review_allow", "Exec(docker compose ps)"),
    ("devin", "review_deny", "Exec(terraform apply)"),
    ("devin", "fixes_deny", "Exec(terraform apply)"),
    ("claude", "fixes_deny", "Bash(terraform apply *)"),
];

/// Fails unless each of RULE_LISTS an agent's table holds is a list of rules, none empty or with
/// spaces around it, and its _replace flag true or false.
fn rule_lists(values: &Object) -> Result<()> {
    for (agent, key, example) in RULE_LISTS {
        let settings = table(table(values, "agents"), agent);
        if let Some(rules) = settings.get(key).filter(|v| {
            !v.as_array().is_some_and(|rules| {
                rules
                    .iter()
                    .all(|r| r.as_str().is_some_and(|r| !r.is_empty() && r.trim() == r))
            })
        }) {
            fail!(
                "wooper: [agents.{agent}] {key} is {}; it takes a list of {} permission rules, such as [\"{example}\"], none empty or with spaces around it; see {}",
                shown(rules),
                Agent::from_name(agent).map_or(agent, Agent::label),
                config_path().display()
            );
        }
        let flag = format!("{key}_replace");
        if let Some(replace) = settings.get(&flag).filter(|v| !v.is_boolean()) {
            fail!(
                "wooper: [agents.{agent}] {flag} is {}; it takes true or false; see {}",
                shown(replace),
                config_path().display()
            );
        }
    }
    Ok(())
}

/// An integer, not a float or a bool, as the whole-number settings take.
fn whole(value: Option<&Value>) -> Option<i64> {
    value.filter(|v| v.is_i64()).and_then(Value::as_i64)
}

/// The text a config value shows as in a message: a string in quotes, anything else as JSON.
fn shown(value: &Value) -> String {
    match value {
        Value::String(s) => format!("'{s}'"),
        other => other.to_string(),
    }
}

/// A setting Wooper reads, as the known-keys check (known) walks the config.
enum Known {
    /// A value, whatever its type, which check's own checks judge.
    Value,
    /// A table holding only these keys.
    Table(&'static [(&'static str, Known)]),
    /// A list of tables, each holding only these keys, such as [[review.skill_sets]].
    Tables(&'static [(&'static str, Known)]),
    /// A table of tables keyed by name, each holding only these keys, such as [repos."owner/repo"].
    Each(&'static [(&'static str, Known)]),
}

use Known::Value as V;

/// The keys of the model and level settings every agent's table may hold.
macro_rules! agent_keys {
    ($($extra:literal),*) => {
        &[
            ("review_model", V),
            ("ask_model", V),
            ("swarm_model", V),
            ("fixes_model", V),
            ("poll_model", V),
            ("review_level", V),
            ("fixes_level", V),
            $(($extra, V),)*
        ]
    };
}

/// Every key the config may hold: each one some part of Wooper reads. Anything else, such as a key
/// an older Wooper read, a typo, or a setting that moved to eevee's config, fails the check, naming
/// the key and the file, rather than reading as left out. schemas/settings.json, the settings form's
/// part of it, holds none outside this (tests::the_settings_schema_names_only_known_keys).
const KNOWN: &[(&str, Known)] = &[
    ("ai", V),
    ("user", Known::Table(&[("name", V), ("github_login", V)])),
    (
        "github",
        Known::Table(&[
            ("orgs", V),
            ("review_bots", Known::Tables(&[("login", V), ("label", V)])),
        ]),
    ),
    (
        "slack",
        Known::Table(&[
            ("workspace_url", V),
            ("user_id", V),
            ("ask_channel", V),
            ("slackdump_workspace", V),
        ]),
    ),
    (
        "jobs",
        Known::Table(&[
            ("review", V),
            ("ask", V),
            ("poll", V),
            ("rewrite_places", V),
            ("swarm", V),
        ]),
    ),
    (
        "agents",
        Known::Table(&[
            (
                "claude",
                Known::Table(agent_keys!(
                    "effort",
                    "budget_usd",
                    "fixes_deny",
                    "fixes_deny_replace"
                )),
            ),
            (
                "devin",
                Known::Table(agent_keys!(
                    "sessions",
                    "review_allow",
                    "review_allow_replace",
                    "review_deny",
                    "review_deny_replace",
                    "fixes_deny",
                    "fixes_deny_replace"
                )),
            ),
            ("codex", Known::Table(agent_keys!("effort"))),
        ]),
    ),
    ("poll", Known::Table(&[("timeout_minutes", V)])),
    (
        "review",
        Known::Table(&[
            ("timeout_minutes", V),
            ("stall_minutes", V),
            ("test_gaps_minutes", V),
            ("local_parallel", V),
            ("provider_parallel", V),
            ("sessions", V),
            ("sandbox_keep_minutes", V),
            ("busy_load_per_cpu", V),
            ("go_cache", V),
            ("go_cache_gb", V),
            ("node_modules_gb", V),
            ("default_image", V),
            ("auto_environment", V),
            ("skip", V),
            ("skills", V),
            ("skill_sets", Known::Tables(&[("paths", V), ("skills", V)])),
        ]),
    ),
    (
        "check",
        Known::Table(&[("resources", Known::Table(&[("cpu", V), ("memory", V)]))]),
    ),
    (
        "cache",
        Known::Table(&[("history_days", V), ("clone_gb", V)]),
    ),
    (
        "skills",
        Known::Table(&[("repo", V), ("ref", V), ("local_dir", V)]),
    ),
    (
        "ask",
        Known::Table(&[
            ("timeout_minutes", V),
            ("provider_snapshot_days", V),
            ("provider_idle_minutes", V),
        ]),
    ),
    (
        "swarm",
        Known::Table(&[("agents", V), ("angles", V), ("timeout_minutes", V)]),
    ),
    (
        "local",
        Known::Table(&[("base", V), ("uncommitted", V), ("skip", V), ("swarm", V)]),
    ),
    (
        "fixes",
        Known::Table(&[("auto", V), ("timeout_minutes", V)]),
    ),
    (
        "schedule",
        Known::Table(&[
            ("interval_minutes", V),
            ("start", V),
            ("end", V),
            ("days", V),
            ("notify", V),
        ]),
    ),
    (
        "sync",
        Known::Table(&[("interval_minutes", V), ("settle_minutes", V)]),
    ),
    (
        "repos",
        Known::Each(&[("setup", V), ("teardown", V), ("notes", V)]),
    ),
];

/// Fails at the first key of values, the config's, that isn't one of KNOWN, naming it as the file
/// does, such as [repos."owner/repo"] environment, and the file. A key known as a table that holds
/// something else is left to the check of what it holds.
fn known(values: &Object) -> Result<()> {
    fn table(given: &Object, keys: &[(&str, Known)], at: &str) -> Result<()> {
        for (key, value) in given {
            let Some((_, kind)) = keys.iter().find(|(name, _)| name == key) else {
                let named = match at {
                    "" => key.clone(),
                    _ => format!("[{at}] {key}"),
                };
                fail!(
                    "wooper: {} has {named}, which is no setting Wooper reads; delete it",
                    config_path().display()
                )
            };
            let inner = |name: &str| match at {
                "" => name.to_string(),
                _ => format!("{at}.{name}"),
            };
            match (kind, value) {
                (Known::Table(keys), Value::Object(given)) => table(given, keys, &inner(key))?,
                (Known::Tables(keys), Value::Array(list)) => {
                    for given in list.iter().filter_map(Value::as_object) {
                        table(given, keys, &format!("[{}]", inner(key)))?;
                    }
                }
                (Known::Each(keys), Value::Object(each)) => {
                    for (name, given) in each {
                        if let Value::Object(given) = given {
                            table(given, keys, &format!("{}.{name:?}", inner(key)))?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    table(values, KNOWN, "")
}

/// Fails unless the config's `ai`, when it has one, and each AI its [jobs] names for one of JOBS, is
/// one Wooper runs, and each of [poll],
/// [review], and [ask] timeout_minutes is a time limit its command can use, [review] local_parallel
/// a whole number from 1 to
/// MAX_REVIEW_PARALLEL, [review] provider_parallel one from 1 to MAX_PROVIDER_PARALLEL, [review]
/// busy_load_per_cpu a number, 0 or more,
/// [review] test_gaps_minutes a number of minutes above 0, at most MAX_TEST_GAPS_MINUTES,
/// [review] go_cache a folder's path, [review] go_cache_gb and node_modules_gb numbers above 0,
/// [cache] history_days a
/// whole number, 0 or more, [cache] clone_gb a number above 0, each [[review.skill_sets]] a
/// rule Wooper can use (skills::check), and [skills] a source Wooper can use (skill_source::check);
/// and that the config holds no key Wooper doesn't read (known). A whole-number setting typed as a float,
/// such as 45.0, is refused: the page sends whole numbers, so only a hand edit writes one.
pub fn check(values: &Object) -> Result<Limits> {
    known(values)?;
    let runs = |value: &Value| value.as_str().and_then(Agent::from_name).is_some();
    if let Some(ai) = values.get("ai").filter(|ai| !runs(ai)) {
        fail!(
            "wooper: ai names {}, which Wooper cannot run; it takes {}; see {}",
            shown(ai),
            crate::agent::names(),
            config_path().display()
        );
    }
    let jobs = table(values, "jobs");
    for job in JOBS {
        if let Some(agent) = jobs.get(job).filter(|agent| !runs(agent)) {
            fail!(
                "wooper: [jobs] {job} names {}, which Wooper cannot run; it takes {}; see {}",
                shown(agent),
                crate::agent::names(),
                config_path().display()
            );
        }
    }
    if let Some(sessions) = table(table(values, "agents"), "devin")
        .get("sessions")
        .filter(|v| {
            !v.as_str()
                .is_some_and(|s| crate::agent::DEVIN_SESSIONS.contains(&s))
        })
    {
        fail!(
            "wooper: [agents.devin] sessions names {}; it takes {}; see {}",
            shown(sessions),
            fsx::joined(&crate::agent::DEVIN_SESSIONS, "or"),
            config_path().display()
        );
    }
    rule_lists(values)?;
    let poll = match table(values, "poll").get("timeout_minutes") {
        None => Some(POLL_TIMEOUT_MINUTES),
        given => whole(given),
    };
    let Some(poll) = poll.filter(|&n| n >= 5) else {
        fail!(
            "wooper: [poll] timeout_minutes takes a whole number of minutes, at least 5; see {}",
            config_path().display()
        )
    };
    // Fractions of a minute let a test end a review at its limit in seconds.
    let review = match table(values, "review").get("timeout_minutes") {
        None => Some(REVIEW_TIMEOUT_MINUTES as f64),
        given => given.and_then(Value::as_f64),
    };
    let Some(review) = review.filter(|&n| (MIN_REVIEW_MINUTES..=MAX_REVIEW_MINUTES).contains(&n))
    else {
        fail!(
            "wooper: [review] timeout_minutes takes a number of minutes from {MIN_REVIEW_MINUTES} to {MAX_REVIEW_MINUTES}; see {}",
            config_path().display()
        )
    };
    let ask = match table(values, "ask").get("timeout_minutes") {
        None => Some(ASK_TIMEOUT_MINUTES as f64),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(ask) = ask.filter(|&n| n > 0.0 && n <= MAX_ASK_MINUTES) else {
        fail!(
            "wooper: [ask] timeout_minutes takes a number of minutes above 0, at most {MAX_ASK_MINUTES}; see {}",
            config_path().display()
        )
    };
    let provider_snapshot_days = match table(values, "ask").get("provider_snapshot_days") {
        None => Some(PROVIDER_SNAPSHOT_DAYS),
        given => whole(given),
    };
    let Some(provider_snapshot_days) = provider_snapshot_days.filter(|&n| n >= 1) else {
        fail!(
            "wooper: [ask] provider_snapshot_days takes a whole number of days, at least 1; see {}",
            config_path().display()
        )
    };
    let provider_idle = match table(values, "ask").get("provider_idle_minutes") {
        None => Some(PROVIDER_IDLE_MINUTES),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(provider_idle) = provider_idle.filter(|&n| n > 0.0 && n <= 1440.0) else {
        fail!(
            "wooper: [ask] provider_idle_minutes takes a number of minutes above 0, at most 1440 (a day); see {}",
            config_path().display()
        )
    };
    let review_table = table(values, "review");
    let local_parallel = match review_table.get("local_parallel") {
        None => Some(REVIEW_PARALLEL),
        given => whole(given),
    };
    let Some(local_parallel) = local_parallel.filter(|n| (1..=MAX_REVIEW_PARALLEL).contains(n))
    else {
        fail!(
            "wooper: [review] local_parallel takes a whole number of reviews from 1 to {MAX_REVIEW_PARALLEL}; see {}",
            config_path().display()
        )
    };
    let provider_parallel = match review_table.get("provider_parallel") {
        None => Some(PROVIDER_PARALLEL),
        given => whole(given),
    };
    let Some(provider_parallel) =
        provider_parallel.filter(|n| (1..=MAX_PROVIDER_PARALLEL).contains(n))
    else {
        fail!(
            "wooper: [review] provider_parallel takes a whole number of reviews from 1 to {MAX_PROVIDER_PARALLEL}; see {}",
            config_path().display()
        )
    };
    let sessions = match table(values, "review").get("sessions") {
        None => Some(REVIEW_SESSIONS),
        given => whole(given),
    };
    let Some(sessions) = sessions.filter(|n| (1..=MAX_REVIEW_SESSIONS).contains(n)) else {
        fail!(
            "wooper: [review] sessions takes a whole number of sessions from 1 to {MAX_REVIEW_SESSIONS}; see {}",
            config_path().display()
        )
    };
    let sandbox_keep = match table(values, "review").get("sandbox_keep_minutes") {
        None => Some(SANDBOX_KEEP_MINUTES),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(sandbox_keep) =
        sandbox_keep.filter(|&n| (0.0..=MAX_SANDBOX_KEEP_MINUTES).contains(&n))
    else {
        fail!(
            "wooper: [review] sandbox_keep_minutes takes a number of minutes from 0 (keep none) to {MAX_SANDBOX_KEEP_MINUTES}; see {}",
            config_path().display()
        )
    };
    let check_resources = check_resources(table(table(values, "check"), "resources"))?;
    let busy = match table(values, "review").get("busy_load_per_cpu") {
        None => Some(BUSY_LOAD_PER_CPU),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(busy_load_per_cpu) = busy.filter(|&n| n >= 0.0) else {
        fail!(
            "wooper: [review] busy_load_per_cpu takes a number, 0 or more; see {}",
            config_path().display()
        )
    };
    if table(values, "review")
        .get("go_cache")
        .is_some_and(|v| !v.as_str().is_some_and(|s| !s.is_empty()))
    {
        fail!(
            "wooper: [review] go_cache takes the path of a folder for the reviews' Go build cache; see {}",
            config_path().display()
        )
    }
    let go_cache = match table(values, "review").get("go_cache_gb") {
        None => Some(GO_CACHE_GB),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(go_cache_gb) = go_cache.filter(|&n| n > 0.0) else {
        fail!(
            "wooper: [review] go_cache_gb takes a number of GB above 0; see {}",
            config_path().display()
        )
    };
    let node_modules = match table(values, "review").get("node_modules_gb") {
        None => Some(NODE_MODULES_GB),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(node_modules_gb) = node_modules.filter(|&n| n > 0.0) else {
        fail!(
            "wooper: [review] node_modules_gb takes a number of GB above 0; see {}",
            config_path().display()
        )
    };
    let history_days = match table(values, "cache").get("history_days") {
        None => Some(HISTORY_DAYS),
        given => whole(given),
    };
    let Some(history_days) = history_days.filter(|&n| n >= 0) else {
        fail!(
            "wooper: [cache] history_days takes a whole number of days, 0 or more; see {}",
            config_path().display()
        )
    };
    let clone_gb = match table(values, "cache").get("clone_gb") {
        None => Some(CLONE_GB),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(clone_gb) = clone_gb.filter(|&n| n > 0.0) else {
        fail!(
            "wooper: [cache] clone_gb takes a number of GB above 0; see {}",
            config_path().display()
        )
    };
    let review_stall = match table(values, "review").get("stall_minutes") {
        None => Some(REVIEW_STALL_MINUTES),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(review_stall) = review_stall.filter(|&n| n > 0.0) else {
        fail!(
            "wooper: [review] stall_minutes takes a number of minutes above 0; see {}",
            config_path().display()
        )
    };
    // Fractions of a minute let a test stop the step in seconds.
    let test_gaps = match table(values, "review").get("test_gaps_minutes") {
        None => Some(TEST_GAPS_MINUTES),
        Some(v) if v.is_number() => v.as_f64(),
        Some(_) => None,
    };
    let Some(test_gaps) = test_gaps.filter(|&n| n > 0.0 && n <= MAX_TEST_GAPS_MINUTES) else {
        fail!(
            "wooper: [review] test_gaps_minutes takes a number of minutes above 0, at most {MAX_TEST_GAPS_MINUTES}; see {}",
            config_path().display()
        )
    };
    read_sync(values)?;
    crate::skills::check(values)?;
    crate::skill_source::check(values)?;
    let swarm = table(values, "swarm");
    let swarm_angles: Vec<String> = match swarm.get("angles") {
        None => crate::swarm::ANGLES
            .iter()
            .map(|a| a.id.to_string())
            .collect(),
        Some(given) => given
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|v| v.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default(),
    };
    let known = |id: &String| crate::swarm::angle(id).is_some();
    let unique = swarm_angles
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == swarm_angles.len();
    if swarm_angles.is_empty() || !swarm_angles.iter().all(known) || !unique {
        fail!(
            "wooper: [swarm] angles takes a list of angles, each once, from {}; see {}",
            crate::swarm::ANGLES.map(|a| a.id).join(", "),
            config_path().display()
        )
    }
    // Each agent takes an angle of its own, so agents left out starts one per angle, up to the default.
    let swarm_agents = match swarm.get("agents") {
        None => Some(crate::swarm::DEFAULT_AGENTS.min(swarm_angles.len()) as i64),
        given => whole(given),
    };
    let Some(swarm_agents) =
        swarm_agents.filter(|&n| n >= 1 && n as usize <= crate::swarm::ANGLES.len())
    else {
        fail!(
            "wooper: [swarm] agents takes a whole number of agents from 1 to {}; see {}",
            crate::swarm::ANGLES.len(),
            config_path().display()
        )
    };
    let minutes = |section: &str| match table(values, section).get("timeout_minutes") {
        None => Ok(None),
        Some(v) => match v
            .as_f64()
            .filter(|&n| v.is_number() && n > 0.0 && n <= MAX_ASK_MINUTES)
        {
            Some(n) => Ok(Some(n)),
            None => Err(fsx::Exit::new(
                1,
                format!(
                    "wooper: [{section}] timeout_minutes takes a number of minutes above 0, at most {MAX_ASK_MINUTES}; see {}",
                    config_path().display()
                ),
            )),
        },
    };
    let swarm_timeout = minutes("swarm")?;
    let fixes_timeout = minutes("fixes")?.unwrap_or(FIXES_TIMEOUT_MINUTES);
    let local = local_settings(values)?;
    review_levels(values)?;
    fixes_auto(values)?;
    if table(values, "review")
        .get("default_image")
        .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
    {
        fail!(
            "wooper: [review] default_image takes a registry reference, the image the environment files Wooper writes name; see {}",
            config_path().display()
        )
    }
    if table(values, "review")
        .get("auto_environment")
        .is_some_and(|v| !matches!(v.as_str(), Some("asked" | "all")))
    {
        fail!(
            "wooper: [review] auto_environment takes \"asked\", which sets up a repo without a table for the reviews you ask for, or \"all\", for every review request too; see {}",
            config_path().display()
        )
    }
    let review_skip = steps("review", table(values, "review").get("skip"), &REVIEW_SKIP)?;
    for (table, agents) in [
        ("[swarm] agents", swarm_agents as usize),
        ("[local] swarm", local.swarm),
    ] {
        if agents > swarm_angles.len() {
            fail!(
                "wooper: {table} starts {agents} agents, and [swarm] angles chooses only {}, while each agent takes an angle of its own; see {}",
                swarm_angles.len(),
                config_path().display()
            )
        }
    }
    Ok(Limits {
        poll,
        review,
        ask,
        test_gaps,
        review_stall,
        provider_snapshot_days,
        provider_idle,
        local_parallel: local_parallel as usize,
        provider_parallel: provider_parallel as usize,
        sessions: sessions as usize,
        sandbox_keep,
        check_resources,
        swarm_agents: swarm_agents as usize,
        swarm_angles,
        swarm_timeout,
        fixes_timeout,
        local,
        review_skip,
        busy_load_per_cpu,
        go_cache_gb,
        node_modules_gb,
        history_days,
        clone_gb,
    })
}

/// [check] resources, `{cpu = "8", memory = "16Gi"}`, as Kubernetes quantities: either left out
/// takes its default (CHECK_CPU, CHECK_MEMORY).
fn check_resources(given: &Object) -> Result<eevee_sandbox::types::Resources> {
    let quantity = |key: &str, default: &str| -> Result<String> {
        match given.get(key) {
            None => Ok(default.to_string()),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
            Some(Value::Number(n)) => Ok(n.to_string()),
            Some(_) => fail!(
                "wooper: [check] resources' {key} takes a Kubernetes quantity, such as \"{default}\"; see {}",
                config_path().display()
            ),
        }
    };
    Ok(eevee_sandbox::types::Resources {
        cpu: quantity("cpu", CHECK_CPU)?,
        memory: quantity("memory", CHECK_MEMORY)?,
    })
}

/// The steps of a review that a setting may leave out: [review] skip for reviews of PRs, and
/// [local] skip and --skip for local reviews.
pub const STEPS: [&str; 5] = ["setup", "gaps", "connections", "examples", "mutation"];
/// The steps a review of a PR leaves out when the config's [review] leaves out skip: untested lines,
/// whose frontend runs mostly ran out of time while the agent waited for them, and mutation, which
/// needs their Go results (README.md, How a review run works).
const REVIEW_SKIP: [&str; 2] = ["gaps", "mutation"];

/// The steps of STEPS the config's [name] skip lists, or default when it has none.
fn steps(name: &str, value: Option<&Value>, default: &[&str]) -> Result<Vec<String>> {
    match value {
        None => Ok(default.iter().map(|s| s.to_string()).collect()),
        Some(Value::Array(list))
            if list
                .iter()
                .all(|v| v.as_str().is_some_and(|s| STEPS.contains(&s))) =>
        {
            Ok(list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect())
        }
        Some(_) => fail!(
            "wooper: [{name}] skip takes a list of steps from {}; see {}",
            STEPS.join(", "),
            config_path().display()
        ),
    }
}

/// The config's [fixes] auto: whether fix agents start on their own after each review; true unless
/// set, and false starts them only from Generate fixes.
fn fixes_auto(values: &Object) -> Result<bool> {
    match table(values, "fixes").get("auto") {
        None => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => fail!(
            "wooper: [fixes] auto takes true or false; see {}",
            config_path().display()
        ),
    }
}

/// [review] default_image: the image the environment files Wooper writes name (src/env_init.rs),
/// or None, which leaves a placeholder in a file wooper env init writes and writes none on its own.
pub fn default_image(values: &Object) -> Option<&str> {
    table(values, "review")
        .get("default_image")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// [review] auto_environment: which PRs of a repo without a [repos] table Wooper takes while it
/// writes environments (generates_environments), whose first review writes the repo's environment
/// file and table (src/env_init.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEnvironment {
    /// "asked", the default: only a review the user or a colleague asked for, a wooper request,
    /// a rerun, or a Slack ask (crate::select::asked_for), not a plain GitHub review request.
    Asked,
    /// "all": any, a GitHub review request too.
    All,
}

impl AutoEnvironment {
    pub fn of(values: &Object) -> AutoEnvironment {
        match table(values, "review")
            .get("auto_environment")
            .and_then(Value::as_str)
        {
            Some("all") => AutoEnvironment::All,
            _ => AutoEnvironment::Asked,
        }
    }
}

/// The repos Wooper reviews: each one the config's [repos] names, and, while eevee's config runs
/// reviews on a provider and [review] default_image names an image, any other for the reviews
/// [review] auto_environment takes, whose first review writes its environment file and its [repos]
/// table (src/env_init.rs).
#[derive(Clone)]
pub struct Reviewed {
    pub table: Object,
    /// Which reviews of a repo without a table it takes, None for none.
    pub unlisted: Option<AutoEnvironment>,
}

impl Reviewed {
    pub fn of(values: &Object) -> Reviewed {
        Reviewed {
            table: table(values, "repos").clone(),
            unlisted: generates_environments(values).then(|| AutoEnvironment::of(values)),
        }
    }

    /// Whether Wooper reviews a PR of repo, asked says whether someone asked for its review.
    pub fn includes(&self, repo: &str, asked: bool) -> bool {
        self.table.contains_key(repo)
            || match self.unlisted {
                Some(AutoEnvironment::All) => true,
                Some(AutoEnvironment::Asked) => asked,
                None => false,
            }
    }
}

/// Whether a review of a repo whose table names no environment file writes one (src/env_init.rs):
/// eevee's config runs reviews on a provider and [review] default_image names the image. An eevee
/// config that doesn't read runs nothing there, so writes none.
pub fn generates_environments(values: &Object) -> bool {
    default_image(values).is_some() && provider_for("review").is_ok_and(|p| p.is_some())
}

/// The config's [local]: what wooper review-local-work does unless its options say otherwise.
#[derive(Clone, Debug, Default)]
pub struct LocalSettings {
    /// The branch or commit local work is compared to; None for the repo's default branch.
    pub base: Option<String>,
    /// Whether the review takes in uncommitted changes, tracked and untracked; true unless set.
    pub uncommitted: bool,
    /// Steps of STEPS the review leaves out.
    pub skip: Vec<String>,
    /// How many swarm agents start once a local review ends; 0 for none.
    pub swarm: usize,
}

/// Reads and checks [local].
fn local_settings(values: &Object) -> Result<LocalSettings> {
    let local = table(values, "local");
    let bad = |key: &str, takes: &str| -> Result<LocalSettings> {
        fail!(
            "wooper: [local] {key} takes {takes}; see {}",
            config_path().display()
        )
    };
    let base = match local.get("base") {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(_) => return bad("base", "the name of a branch or commit"),
    };
    let uncommitted = match local.get("uncommitted") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return bad("uncommitted", "true or false"),
    };
    let skip = steps("local", local.get("skip"), &[])?;
    let swarm = match local.get("swarm") {
        None => Some(0),
        given => whole(given),
    };
    let Some(swarm) = swarm.filter(|&n| n >= 0 && n as usize <= crate::swarm::ANGLES.len()) else {
        return bad(
            "swarm",
            &format!(
                "a whole number of agents from 0 to {}",
                crate::swarm::ANGLES.len()
            ),
        );
    };
    Ok(LocalSettings {
        base,
        uncommitted,
        skip,
        swarm: swarm as usize,
    })
}

/// The config's [sync]: how often wooper run syncs, 0 for only at the start of each round.
pub struct SyncSettings {
    pub interval_minutes: i64,
    /// How many minutes a PR stays quiet before a re-review or follow-up a sync queued starts; 0 starts
    /// it at once (src/settle.rs).
    pub settle_minutes: i64,
    /// The logins of [github] review_bots, whose replies to the user's review queue no follow-up.
    pub bots: Vec<String>,
    /// [user] github_login, the user, whose own comments in a PR's conversation queue no follow-up.
    pub login: String,
}

/// Reads [sync], with Wooper's defaults for what it leaves out, and fails on a value it cannot use.
pub fn read_sync(values: &Object) -> Result<SyncSettings> {
    let sync = table(values, "sync");
    let interval = match sync.get("interval_minutes") {
        None => Some(SYNC_INTERVAL_MINUTES),
        given => whole(given),
    };
    let Some(interval_minutes) = interval.filter(|&n| n >= 0) else {
        fail!(
            "wooper: [sync] interval_minutes takes a whole number of minutes, 0 or more; see {}",
            config_path().display()
        )
    };
    let settle = match sync.get("settle_minutes") {
        None => Some(SETTLE_MINUTES),
        given => whole(given),
    };
    let Some(settle_minutes) = settle.filter(|&n| n >= 0) else {
        fail!(
            "wooper: [sync] settle_minutes takes a whole number of minutes, 0 or more; see {}",
            config_path().display()
        )
    };
    let login = github_login(values);
    Ok(SyncSettings {
        interval_minutes,
        settle_minutes,
        bots: review_bots(values),
        login,
    })
}

/// The logins of [github] review_bots.
pub fn review_bots(values: &Object) -> Vec<String> {
    table(values, "github")
        .get("review_bots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| b["login"].as_str().map(String::from))
        .collect()
}

/// The config's [schedule], with Wooper's defaults for what it leaves out.
pub struct Schedule {
    pub interval_minutes: i64,
    pub start: Time,
    pub end: Time,
    pub days: Vec<String>,
}

fn schedule_defaults() -> Object {
    json!({"interval_minutes": 15, "start": "10:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"]})
        .as_object()
        .cloned()
        .unwrap()
}

fn clock_time(value: &Value) -> Option<Time> {
    let text = value.as_str()?;
    let (h, m) = text.split_once(':')?;
    if h.is_empty()
        || h.len() > 2
        || m.len() != 2
        || !h.chars().chain(m.chars()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Time::new(h.parse().ok()?, m.parse().ok()?, 0, 0).ok()
}

/// Reads the schedule, and fails on one next_round cannot follow.
pub fn read_schedule(values: &Object) -> Result<Schedule> {
    let mut merged = schedule_defaults();
    for (k, v) in table(values, "schedule") {
        merged.insert(k.clone(), v.clone());
    }
    let path = config_path();
    let (Some(start), Some(end)) = (clock_time(&merged["start"]), clock_time(&merged["end"]))
    else {
        fail!(
            "wooper: [schedule] start and end take a 24-hour time such as \"18:00\"; see {}",
            path.display()
        )
    };
    let days: Vec<String> = merged["days"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| d.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    let unknown: Vec<String> = days
        .iter()
        .filter(|d| !DAYS.contains(&d.as_str()))
        .map(|d| format!("'{d}'"))
        .collect();
    if !unknown.is_empty() {
        fail!(
            "wooper: [schedule] days takes names from {}, not [{}]",
            DAYS.join(", "),
            unknown.join(", ")
        );
    }
    let Some(interval) = whole(merged.get("interval_minutes")).filter(|&n| n >= 1) else {
        fail!(
            "wooper: [schedule] interval_minutes takes a whole number of minutes, at least 1; see {}",
            path.display()
        )
    };
    if days.is_empty() || start >= end {
        fail!(
            "wooper: [schedule] needs at least one day and an end after its start; see {}",
            path.display()
        );
    }
    Ok(Schedule {
        interval_minutes: interval,
        start,
        end,
        days,
    })
}

/// The first local time at or after earliest when wooper-run may start a round: on one of the
/// schedule's days, at or after its start and before its end. A round that starts before the end may
/// run past it. Times carry no zone, so after a daylight saving change rounds still start at the
/// configured hour.
pub fn next_round(schedule: &Schedule, earliest: DateTime) -> DateTime {
    for offset in 0..8 {
        let day: Date = earliest
            .date()
            .checked_add(jiff::Span::new().days(offset))
            .expect("dates in range");
        let name = DAYS[day.weekday().to_monday_zero_offset() as usize];
        if schedule.days.iter().any(|d| d == name) && (offset > 0 || earliest.time() < schedule.end)
        {
            return earliest.max(day.to_datetime(schedule.start));
        }
    }
    unreachable!("a schedule names at least one day")
}

/// The AI every job runs on unless [jobs] names another for it: the config's `ai`, else Claude Code.
fn ai(values: &Object) -> String {
    values
        .get("ai")
        .and_then(Value::as_str)
        .unwrap_or("claude")
        .to_string()
}

/// The AI job runs on (Wooper::agent): the one [jobs] names for it, else `ai`'s.
pub fn job_agent(values: &Object, job: &str) -> String {
    match table(values, "jobs").get(job).and_then(Value::as_str) {
        Some(agent) => agent.to_string(),
        // A swarm's agents are asks, so without a [jobs] swarm they run on the ask's AI.
        None if job == "swarm" => job_agent(values, "ask"),
        None => ai(values),
    }
}

/// One of an agent's settings in values, such as [agents.claude] review_model, as text, or None.
pub fn agent_setting(values: &Object, agent: &str, key: &str) -> Option<String> {
    Some(match table(table(values, "agents"), agent).get(key)? {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// The model an agent's asks run on in values: [agents.<agent>] ask_model, else its review_model;
/// None when it names neither.
pub fn ask_model(values: &Object, agent: &str) -> Option<String> {
    agent_setting(values, agent, "ask_model")
        .or_else(|| agent_setting(values, agent, "review_model"))
}

/// The level an agent's reviews run at in values (Wooper::review_level).
pub fn review_level(values: &Object, agent: &str) -> ReviewLevel {
    agent_setting(values, agent, "review_level")
        .and_then(|name| ReviewLevel::from_name(&name))
        .unwrap_or(ReviewLevel::review_default(agent))
}

/// The level an agent's fix agent runs at in values (Wooper::fixes_level).
pub fn fixes_level(values: &Object, agent: &str) -> ReviewLevel {
    agent_setting(values, agent, "fixes_level")
        .and_then(|name| ReviewLevel::from_name(&name))
        .unwrap_or(ReviewLevel::fixes_default(agent))
}

/// How hard an agent thinks in values (Wooper::effort): [agents.<agent>] effort, else medium.
pub fn effort(values: &Object, agent: &str) -> String {
    agent_setting(values, agent, "effort").unwrap_or_else(|| DEFAULT_EFFORT.to_string())
}

/// The settings form's AI choices for values: `use`, the AI every job runs on, and under advanced each
/// of JOBS's own AI, or "Same as above".
fn ai_settings(values: &Object) -> Value {
    let label = |name: &str| Agent::from_name(name).map_or(name.to_string(), |a| a.label().into());
    let every = ai(values);
    let advanced: Map<String, Value> = JOBS
        .iter()
        .map(|&job| {
            let agent = job_agent(values, job);
            let named = table(values, "jobs").contains_key(job);
            // A swarm without [jobs] swarm follows the ask's AI, which "Same as above" says for it.
            let shown = if named || (job != "swarm" && agent != every) {
                label(&agent)
            } else {
                SAME_AI.into()
            };
            (job.to_string(), json!(shown))
        })
        .collect();
    json!({"use": label(&every), "advanced": advanced})
}

/// Saves the settings form's AI choices, change, in config.toml's own words: `use` as `ai`, and each
/// job's choice under advanced as [jobs] <job>, or no [jobs] <job> for "Same as above". A choice the
/// form already showed for the config as it was, before (ai_settings), changes nothing, so saving
/// back what settings get printed rewrites no line.
fn save_ai(settings: &mut Settings, before: &Object, change: &Object) -> Result<()> {
    let shown = ai_settings(before);
    let name = |label: &Value| {
        label
            .as_str()
            .and_then(Agent::from_label)
            .map(|a| json!(a.name()))
    };
    let refused = |e: String| fsx::Exit::new(1, format!("wooper-settings: {e}"));
    if let Some(every) = change
        .get("use")
        .filter(|label| **label != shown["use"])
        .and_then(name)
    {
        settings.set(&["ai"], &every).map_err(refused)?;
    }
    let advanced = change
        .get("advanced")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(job, label)| shown["advanced"][job.as_str()] != **label);
    for (job, label) in advanced {
        // "Same as above" names no AI, which removes the job's line.
        let agent = name(label).unwrap_or(Value::Null);
        settings.set(&["jobs", job], &agent).map_err(refused)?;
    }
    Ok(())
}

/// The settings a settings form may edit, as a JSON Schema.
pub fn settings_schema() -> Result<Value> {
    let path = root().join("schemas").join("settings.json");
    Ok(serde_json::from_str(&fs::read_to_string(&path)?)?)
}

/// The config's values for the settings in the schema, with Wooper's defaults for what it leaves
/// out, and the AI choices as the form shows them (ai_settings). A setting with neither is left out.
/// runs_on, which is no setting, gives the CLI each of JOBS runs on, and programs, no setting either,
/// the other programs the config's work runs.
pub fn read_settings(values: &Object) -> Result<Value> {
    let mut all = values.clone();
    let mut with = |key: &str, defaults: Object| {
        let mut merged = defaults;
        for (k, v) in table(values, key) {
            merged.insert(k.clone(), v.clone());
        }
        all.insert(key.into(), Value::Object(merged));
    };
    with("schedule", schedule_defaults());
    with(
        "poll",
        json!({"timeout_minutes": POLL_TIMEOUT_MINUTES})
            .as_object()
            .cloned()
            .unwrap(),
    );
    with(
        "review",
        json!({"timeout_minutes": REVIEW_TIMEOUT_MINUTES, "local_parallel": REVIEW_PARALLEL,
               "provider_parallel": PROVIDER_PARALLEL, "sessions": REVIEW_SESSIONS,
               "sandbox_keep_minutes": SANDBOX_KEEP_MINUTES,
               "stall_minutes": REVIEW_STALL_MINUTES, "test_gaps_minutes": TEST_GAPS_MINUTES,
               "skip": REVIEW_SKIP})
        .as_object()
        .cloned()
        .unwrap(),
    );
    with(
        "ask",
        json!({"timeout_minutes": ASK_TIMEOUT_MINUTES,
               "provider_snapshot_days": PROVIDER_SNAPSHOT_DAYS,
               "provider_idle_minutes": PROVIDER_IDLE_MINUTES})
        .as_object()
        .cloned()
        .unwrap(),
    );
    // As check reads it: agents left out starts one agent per angle, up to the default.
    let angles = table(values, "swarm")
        .get("angles")
        .and_then(Value::as_array)
        .map_or(crate::swarm::ANGLES.len(), Vec::len);
    with(
        "swarm",
        json!({"agents": crate::swarm::DEFAULT_AGENTS.min(angles), "angles": crate::swarm::ANGLES.map(|a| a.id)})
            .as_object()
            .cloned()
            .unwrap(),
    );
    with(
        "local",
        json!({"uncommitted": true, "skip": [], "swarm": 0})
            .as_object()
            .cloned()
            .unwrap(),
    );
    with(
        "fixes",
        json!({"auto": true, "timeout_minutes": FIXES_TIMEOUT_MINUTES})
            .as_object()
            .cloned()
            .unwrap(),
    );
    with(
        "sync",
        json!({"interval_minutes": SYNC_INTERVAL_MINUTES, "settle_minutes": SETTLE_MINUTES})
            .as_object()
            .cloned()
            .unwrap(),
    );
    fn pick(value: &Value, schema: &Value) -> Value {
        let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
            return value.clone();
        };
        let mut out = Map::new();
        for (key, sub) in properties {
            if let Some(v) = value.get(key) {
                out.insert(key.clone(), pick(v, sub));
            }
        }
        Value::Object(out)
    }
    let mut settings = pick(&Value::Object(all), &settings_schema()?);
    settings["ai"] = ai_settings(values);
    // Not a setting: the CLI each job runs on, which decides which CLIs Prompting Time checks are
    // installed (the manifest's prerequisites' only_when).
    settings["runs_on"] = JOBS
        .iter()
        .map(|&job| (job.to_string(), json!(job_agent(values, job))))
        .collect::<Map<String, Value>>()
        .into();
    // Not a setting either: the programs the config's work runs besides the AIs, for the manifest's
    // prerequisites' only_when too. The Slack poll runs slackdump and reads its search with sqlite3.
    settings["programs"] = if table(values, "slack").is_empty() {
        json!({})
    } else {
        json!({"slack_poll": "slackdump", "slack_search": "sqlite3"})
    };
    Ok(settings)
}

/// Saves values, part of the settings in the schema such as {"schedule": {"interval_minutes": 30}},
/// in the config file. Only the lines of the keys whose value or type changes are rewritten, keeping
/// comments, and a table the file lacks is added; the first save makes the file. Nothing is written
/// unless the values fit the schema and the config as it would be saved passes the checks Wooper
/// runs when it starts. Prompting Time's settings form and a terminal can each save at the same
/// moment, so each save reads and rewrites the file under its folder's lock. A config that links
/// into a dotfiles folder stays a link.
/// The AI choices are saved in config.toml's own words (save_ai).
pub fn write_settings(values: &Value) -> Result<()> {
    let schema = settings_schema()?;
    // runs_on and programs are no settings (read_settings), so a save of what settings get printed
    // passes over them.
    let mut values = values.clone();
    if let Some(all) = values.as_object_mut() {
        all.remove("runs_on");
        all.remove("programs");
    }
    let values = &values;
    if let Err(e) = crate::schema::check(values, &schema, "settings") {
        fail!("wooper-settings: {e}");
    }
    let path = fs::canonicalize(config_path()).unwrap_or_else(|_| config_path());
    // A missing file reads as empty settings, and the first save makes it with its folder.
    let refused = |e: String| fsx::Exit::new(1, format!("wooper-settings: {e}"));
    let mut settings = Settings::read(&path).map_err(|e| refused(e.to_string()))?;
    let before = match settings.json() {
        Value::Object(before) => before,
        _ => Map::new(),
    };
    let mut values = values
        .as_object()
        .expect("the schema takes an object")
        .clone();
    let ai = values.remove("ai");
    settings.set(&[], &Value::Object(values)).map_err(refused)?;
    if let Some(Value::Object(ai)) = ai {
        save_ai(&mut settings, &before, &ai)?;
    }
    // The config as it would be saved must pass the checks Wooper runs when it starts, both as this
    // save makes it and as it is once another program's save meanwhile is merged in.
    let saved = settings.json().as_object().cloned().unwrap_or_default();
    read_schedule(&saved)?;
    check(&saved)?;
    settings
        .save(&path, |saved| {
            let saved = saved.as_object().cloned().unwrap_or_default();
            read_schedule(&saved)
                .and_then(|_| check(&saved))
                .map(|_| ())
                .map_err(|e| e.message)
        })
        .map_err(|e| refused(e.to_string()))?;
    Ok(())
}

/// Adds repo's [repos] table to the config, with a comment saying Wooper added it, keeping the
/// rest of the file as it is, under the lock write_settings takes, unless there is one. Returns
/// whether it added the table.
pub fn add_repo_table(repo: &str) -> Result<bool> {
    let path = fs::canonicalize(config_path()).unwrap_or_else(|_| config_path());
    let _lock = crate::lock::folder(path.parent().unwrap_or(Path::new(".")))?;
    let before = fs::read_to_string(&path)?;
    let mut document: DocumentMut = before
        .parse()
        .map_err(|e| fsx::Exit::new(1, format!("wooper: {} is not TOML: {e}", path.display())))?;
    let repos = document
        .entry("repos")
        .or_insert_with(|| {
            let mut repos = toml_edit::Table::new();
            repos.set_implicit(true);
            Item::Table(repos)
        })
        .as_table_mut()
        .ok_or_else(|| {
            fsx::Exit::new(
                1,
                format!("wooper: repos in {} is not a table", path.display()),
            )
        })?;
    if repos.contains_key(repo) {
        return Ok(false);
    }
    let mut table = toml_edit::Table::new();
    table.decor_mut().set_prefix(format!(
        "\n# Wooper added this table on {} for the repo's first review on a provider.\n",
        jiff::Zoned::now().date()
    ));
    repos.insert(repo, Item::Table(table));
    let text = document.to_string();
    check(&parse(&text, &path)?)?;
    eevee_os::fs::write_atomic(&path, text.as_bytes(), 0o600)?;
    Ok(true)
}

/// The thinking level every Claude Code and Codex run uses unless its [agents.<agent>] effort says
/// otherwise.
pub const DEFAULT_EFFORT: &str = "medium";

/// What the commands that poll, review, and ask read from the checked config.
pub struct Wooper {
    pub values: Object,
    pub dir: PathBuf,
    pub limits: Limits,
    pub state: PathBuf,
    pub login: String,
    pub orgs: Vec<String>,
    /// [fixes] auto: whether fix agents start on their own after each review (fixes_auto).
    pub fixes_auto: bool,
}

/// A repo's table in the config: its clone in the cache and its setup and teardown scripts, which are
/// relative to the config's folder.
pub struct Repo {
    pub clone: PathBuf,
    pub setup: Option<PathBuf>,
    pub teardown: Option<PathBuf>,
    /// The environment file a review of the repo on a provider makes its environments by
    /// (src/environment_file.rs), eevee's for the repo, when there is one.
    pub environment: Option<PathBuf>,
}

/// Where a review runs when eevee's config (`~/.config/eevee/config.toml`, or `$EEVEE_CONFIG`)
/// names a provider for `[wooper] review`: the provider, and the repo's environment file.
pub struct ReviewPlace {
    pub provider: eevee_sandbox::config::ProviderSpec,
    pub environment: crate::environment_file::EnvironmentFile,
}

/// The provider eevee's config names for Wooper's job (review, ask, or swarm), or None when the
/// job runs on this Mac.
pub fn provider_for(job: &str) -> Result<Option<eevee_sandbox::config::ProviderSpec>> {
    let config = eevee_sandbox::config::Config::load()
        .map_err(|e| fsx::Exit::new(1, format!("wooper: eevee's config: {}", e.message)))?;
    config
        .provider_for("wooper", job)
        .map_err(|e| fsx::Exit::new(1, format!("wooper: eevee's config: {}", e.message)))
}

/// The provider named name in eevee's config, as a job on it runs it, or None when the config has no
/// [providers.<name>] table, such as for a review that ran on a provider since removed.
pub fn provider_named(name: &str) -> Result<Option<eevee_sandbox::config::ProviderSpec>> {
    let config = eevee_sandbox::config::Config::load()
        .map_err(|e| fsx::Exit::new(1, format!("wooper: eevee's config: {}", e.message)))?;
    let read = || -> std::result::Result<_, eevee_sandbox::error::Error> {
        Ok(
            match (
                config.provider_command(name)?,
                config.provider_options(name)?,
            ) {
                (Some(command), Some(options)) => Some(eevee_sandbox::config::ProviderSpec {
                    name: name.to_string(),
                    command,
                    options,
                }),
                _ => None,
            },
        )
    };
    read().map_err(|e| fsx::Exit::new(1, format!("wooper: eevee's config: {}", e.message)))
}

/// Refuses a fix agent's ask when eevee's config names a provider for [wooper] ask: the fix
/// conversation runs on this Mac only, since it pushes with the user's git login, which never goes
/// into a provider's environment.
pub fn fixes_local() -> Result<()> {
    if let Some(provider) = provider_for("ask")? {
        fail!(
            "wooper: eevee's config runs wooper's asks on provider {}, but the fix conversation runs on this Mac only, since it pushes with your git login; set [wooper] ask = \"local\" in {}",
            provider.name,
            eevee_config_path().display()
        )
    }
    Ok(())
}

/// The eevee config file Wooper reads, for messages.
fn eevee_config_path() -> PathBuf {
    eevee_sandbox::config::Config::load()
        .map(|c| c.path().to_path_buf())
        .unwrap_or_else(|_| PathBuf::from("~/.config/eevee/config.toml"))
}

impl Wooper {
    /// Reads and checks the config.
    pub fn load() -> Result<Wooper> {
        let (config, limits) = load_checked()?;
        let login = required(&config.values, "user", "github_login")?.to_string();
        let orgs = table(&config.values, "github")
            .get("orgs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let fixes_auto = fixes_auto(&config.values)?;
        Ok(Wooper {
            values: config.values,
            dir: config.dir,
            limits,
            state: state_dir()?,
            login,
            orgs,
            fixes_auto,
        })
    }

    /// A string the config must hold, such as [slack] user_id.
    pub fn get(&self, section: &str, key: &str) -> Result<String> {
        required(&self.values, section, key).map(str::to_string)
    }

    /// The AI job runs on, such as review, ask, or swarm: the one [jobs] names for it, else `ai`'s.
    pub fn agent(&self, job: &str) -> String {
        job_agent(&self.values, job)
    }

    /// One of an agent's settings, such as [agents.claude] review_model, as text, or None.
    pub fn agent_setting(&self, agent: &str, key: &str) -> Option<String> {
        agent_setting(&self.values, agent, key)
    }

    /// One of an agent's settings that lists text, such as [agents.devin] review_allow, or an empty
    /// list; check refused one that isn't a list of text.
    pub fn agent_list(&self, agent: &str, key: &str) -> Vec<String> {
        table(table(&self.values, "agents"), agent)
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    }

    /// One of an agent's true-or-false settings, such as [agents.devin] review_allow_replace, else
    /// false.
    pub fn agent_flag(&self, agent: &str, key: &str) -> bool {
        table(table(&self.values, "agents"), agent)
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The model an agent's asks run on, first asks and follow-ups alike: [agents.<agent>] ask_model,
    /// else its review_model, which a config without ask_model asks on as before.
    pub fn ask_model(&self, agent: &str) -> Result<String> {
        match ask_model(&self.values, agent) {
            Some(model) => Ok(model),
            None => self.agent_required(agent, "review_model"),
        }
    }

    /// The level an agent's reviews run at, [agents.<agent>] review_level, else
    /// ReviewLevel::review_default; check refused any other.
    pub fn review_level(&self, agent: &str) -> ReviewLevel {
        review_level(&self.values, agent)
    }

    /// The level an agent's fix agent runs at (src/fixes.rs), [agents.<agent>] fixes_level, else
    /// ReviewLevel::fixes_default; check refused any other.
    pub fn fixes_level(&self, agent: &str) -> ReviewLevel {
        fixes_level(&self.values, agent)
    }

    /// How hard an agent thinks, which Claude Code takes as --effort and Codex as
    /// model_reasoning_effort: [agents.<agent>] effort, else medium. Devin's model names carry their
    /// own level, such as claude-opus-5-5-medium.
    pub fn effort(&self, agent: &str) -> String {
        effort(&self.values, agent)
    }

    /// The model a swarm's agents run on: [agents.<agent>] swarm_model, else the agent's ask model,
    /// or None for Codex with neither, which runs on Codex's own default.
    pub fn swarm_model(&self, agent: &str) -> Option<String> {
        self.agent_setting(agent, "swarm_model")
            .or_else(|| self.ask_model(agent).ok())
    }

    /// The model a fix agent runs on (src/fixes.rs), its follow-ups too: [agents.<agent>] fixes_model,
    /// else the agent's swarm model, which fix agents ran on before fixes_model.
    pub fn fixes_model(&self, agent: &str) -> Option<String> {
        self.agent_setting(agent, "fixes_model")
            .or_else(|| self.swarm_model(agent))
    }

    /// Sets one of an agent's settings for this command only, such as the ask model a swarm's agent
    /// runs on, which the agent's launcher then reads (agent_setting).
    pub fn set_agent_setting(&mut self, agent: &str, key: &str, value: &str) {
        let agents = self.values.entry("agents").or_insert_with(|| json!({}));
        if let Some(agents) = agents.as_object_mut() {
            let table = agents.entry(agent).or_insert_with(|| json!({}));
            table[key] = json!(value);
        }
    }

    /// An agent's setting the agent's launcher needs.
    pub fn agent_required(&self, agent: &str, key: &str) -> Result<String> {
        match self.agent_setting(agent, key) {
            Some(value) => Ok(value),
            None => fail!(
                "wooper: the config's [agents.{agent}] has no {key}; see {}",
                config_path().display()
            ),
        }
    }

    /// The script [schedule] notify names, in the config's folder, or None.
    pub fn notify(&self) -> Option<PathBuf> {
        table(&self.values, "schedule")
            .get("notify")
            .and_then(Value::as_str)
            .map(|n| self.dir.join(n))
    }

    /// The reviews' Go build cache, which every program a review runs gets as GOCACHE: [review]
    /// go_cache, with ~/ for the home folder and a relative path in the config's folder, else
    /// wooper/go-build under $XDG_CACHE_HOME (default ~/.cache).
    pub fn go_cache(&self) -> PathBuf {
        match table(&self.values, "review")
            .get("go_cache")
            .and_then(Value::as_str)
        {
            Some(path) => match path.strip_prefix("~/") {
                Some(rest) => PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(rest),
                None => self.dir.join(path),
            },
            None => xdg_dir("XDG_CACHE_HOME", ".cache").join("go-build"),
        }
    }

    /// The repo's table, or the config's message for a repo without one.
    pub fn repo(&self, repo: &str) -> Result<Repo> {
        let Some(settings) = table(&self.values, "repos")
            .get(repo)
            .and_then(Value::as_object)
        else {
            fail!(
                "wooper: {repo} has no [repos.\"{repo}\"] table in {}",
                config_path().display()
            )
        };
        let script = |key: &str| {
            settings
                .get(key)
                .and_then(Value::as_str)
                .map(|s| self.dir.join(s))
        };
        let environment = crate::environment_file::path_of(repo)?;
        Ok(Repo {
            clone: repo_clone(repo),
            setup: script("setup"),
            teardown: script("teardown"),
            environment: environment.is_file().then_some(environment),
        })
    }

    /// Where a review of repo runs: None on this Mac, else the provider eevee's config names for
    /// `[wooper] review`, with the repo's environment file, which a review on a provider needs.
    pub fn review_place(&self, name: &str, repo: &Repo) -> Result<Option<ReviewPlace>> {
        self.place_for("review", name, repo)
    }

    /// Where job, a review or a swarm, of repo runs: None on this Mac, else the provider eevee's
    /// config names for `[wooper] <job>`, with the repo's environment file, which it needs there.
    pub fn place_for(&self, job: &str, name: &str, repo: &Repo) -> Result<Option<ReviewPlace>> {
        let Some(provider) = provider_for(job)? else {
            return Ok(None);
        };
        let Some(path) = &repo.environment else {
            fail!(
                "a {job} of {name} runs on provider {}, as [wooper] {job} says in {}, but {name} has no environment file at {}; `wooper env init {name}` writes one, and with [review] default_image set a review writes it itself; see README.md, Reviews on a provider",
                provider.name,
                eevee_config_path().display(),
                crate::environment_file::path_of(name)?.display()
            )
        };
        Ok(Some(ReviewPlace {
            provider,
            environment: crate::environment_file::read(path)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::{date, time};

    use super::*;

    fn values(v: Value) -> Object {
        v.as_object().unwrap().clone()
    }

    fn weekdays() -> Schedule {
        read_schedule(&Object::new()).unwrap()
    }

    const NAMES: [&str; 8] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun", "next mon"];

    /// A local time in the week of Monday 2031-07-28, such as at("wed", "12:00"); "next mon" is
    /// 2031-08-04.
    fn at(day: &str, clock: &str) -> DateTime {
        let (h, m) = clock.split_once(':').unwrap();
        let offset = NAMES.iter().position(|d| *d == day).unwrap() as i64;
        date(2031, 7, 28)
            .checked_add(jiff::Span::new().days(offset))
            .unwrap()
            .to_datetime(time(h.parse().unwrap(), m.parse().unwrap(), 0, 0))
    }

    #[test]
    fn the_schedule_defaults_to_every_15_minutes_from_10_to_18_on_weekdays() {
        let s = weekdays();
        assert_eq!(s.interval_minutes, 15);
        assert_eq!((s.start, s.end), (time(10, 0, 0, 0), time(18, 0, 0, 0)));
        assert_eq!(s.days, ["mon", "tue", "wed", "thu", "fri"]);
    }

    #[test]
    fn inside_the_hours_a_round_starts_at_once() {
        for when in [at("mon", "10:00"), at("wed", "12:34"), at("fri", "17:59")] {
            assert_eq!(next_round(&weekdays(), when), when);
        }
    }

    #[test]
    fn outside_the_hours_a_round_waits_for_the_next_start() {
        for (when, want) in [
            (at("wed", "09:05"), at("wed", "10:00")),
            (at("wed", "18:00"), at("thu", "10:00")),
            (at("wed", "23:30"), at("thu", "10:00")),
            (at("fri", "18:00"), at("next mon", "10:00")),
            (at("sat", "12:00"), at("next mon", "10:00")),
            (at("sun", "09:00"), at("next mon", "10:00")),
        ] {
            assert_eq!(next_round(&weekdays(), when), want, "{when}");
        }
    }

    #[test]
    fn hours_and_days_come_from_the_config() {
        let schedule = read_schedule(&values(
            json!({"schedule": {"start": "08:30", "end": "12:00", "days": ["tue", "sat"]}}),
        ))
        .unwrap();
        for (when, want) in [
            (at("mon", "11:00"), at("tue", "08:30")),
            (at("tue", "11:59"), at("tue", "11:59")),
            (at("tue", "12:00"), at("sat", "08:30")),
        ] {
            assert_eq!(next_round(&schedule, when), want, "{when}");
        }
    }

    #[test]
    fn the_next_round_starts_interval_minutes_after_the_last_one_ended() {
        // wooper run waits interval_minutes after a round ends, then for the schedule's hours.
        let interval = jiff::Span::new().minutes(weekdays().interval_minutes);
        for (ended, want) in [
            (at("wed", "10:06"), at("wed", "10:21")),
            // A round may start until 18:00 and finish after it.
            (at("wed", "17:44"), at("wed", "17:59")),
            (at("wed", "17:50"), at("thu", "10:00")),
            (at("fri", "17:46"), at("next mon", "10:00")),
        ] {
            assert_eq!(next_round(&weekdays(), ended + interval), want, "{ended}");
        }
    }

    #[test]
    fn a_schedule_wooper_run_cannot_follow_fails() {
        for (name, schedule) in [
            ("an unknown day", json!({"days": ["mon", "tues"]})),
            ("no days", json!({"days": []})),
            ("a time that is not 24-hour", json!({"start": "9:30am"})),
            (
                "an end before the start",
                json!({"start": "18:00", "end": "10:00"}),
            ),
            ("an end at the start", json!({"end": "10:00"})),
            // Each poll runs a model, so no wait between rounds would spend money nonstop.
            ("no wait between rounds", json!({"interval_minutes": 0})),
            ("a negative interval", json!({"interval_minutes": -30})),
            ("an interval in quotes", json!({"interval_minutes": "15"})),
            ("part of a minute", json!({"interval_minutes": 1.5})),
            ("an interval of true", json!({"interval_minutes": true})),
        ] {
            assert!(
                read_schedule(&values(json!({ "schedule": schedule }))).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn the_form_offers_every_ai_for_all_jobs_and_for_each_job_same_as_above_too() {
        let ai = &settings_schema().unwrap()["properties"]["ai"]["properties"];
        let labels: Vec<&str> = Agent::ALL.map(Agent::label).to_vec();
        assert_eq!(ai["use"]["enum"], json!(labels));
        let advanced = ai["advanced"]["properties"].as_object().unwrap();
        assert_eq!(advanced.keys().collect::<Vec<_>>(), JOBS);
        for job in JOBS {
            let mut offered = vec![SAME_AI];
            offered.extend(&labels);
            assert_eq!(advanced[job]["enum"], json!(offered), "{job}");
        }
    }

    /// The AI each of JOBS runs on for config, for a review Devin did.
    fn runs_on(config: Value) -> Vec<String> {
        let config = values(config);
        JOBS.map(|job| job_agent(&config, job)).to_vec()
    }

    #[test]
    fn each_job_runs_on_its_own_ai_else_on_ai() {
        // review, ask, poll, rewrite_places, swarm
        for (config, want) in [
            (
                json!({}),
                ["claude", "claude", "claude", "claude", "claude"],
            ),
            (
                json!({"ai": "codex"}),
                ["codex", "codex", "codex", "codex", "codex"],
            ),
            (
                json!({"ai": "codex", "jobs": {"ask": "claude", "poll": "devin"}}),
                ["codex", "claude", "devin", "codex", "claude"],
            ),
            (
                json!({"ai": "claude", "jobs": {"rewrite_places": "codex"}}),
                ["claude", "claude", "claude", "codex", "claude"],
            ),
        ] {
            assert_eq!(runs_on(config.clone()), want, "{config}");
        }
    }

    #[test]
    fn the_form_shows_the_ai_each_job_runs_on_and_same_as_above_for_a_job_that_follows_ai() {
        assert_eq!(
            ai_settings(&values(json!({}))),
            json!({"use": "Claude Code", "advanced": {"review": SAME_AI, "ask": SAME_AI, "poll": SAME_AI, "rewrite_places": SAME_AI, "swarm": SAME_AI}})
        );
        assert_eq!(
            ai_settings(&values(json!({"ai": "codex", "jobs": {"ask": "codex"}}))),
            json!({"use": "Codex CLI", "advanced": {"review": SAME_AI, "ask": "Codex CLI", "poll": SAME_AI, "rewrite_places": SAME_AI, "swarm": SAME_AI}})
        );
    }

    #[test]
    fn ai_and_each_jobs_ai_must_be_one_wooper_runs() {
        let base = || json!({"review": {"timeout_minutes": 45}});
        assert!(check(&values(base())).is_ok());
        let with = |key: &str, value: Value| {
            let mut v = values(base());
            v.insert(key.into(), value);
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        assert!(with("ai", json!("codex")).is_ok());
        assert!(with("jobs", json!({"rewrite_places": "codex"})).is_ok());
        // A job Wooper no longer runs is no key of [jobs], so it fails rather than reading as unset.
        assert_eq!(
            with("jobs", json!({"summary": "gpt"})).unwrap_err(),
            format!(
                "wooper: {} has [jobs] summary, which is no setting Wooper reads; delete it",
                config_path().display()
            )
        );
        let see = format!("; see {}", config_path().display());
        assert_eq!(
            with("ai", json!("gpt")).unwrap_err(),
            format!(
                "wooper: ai names 'gpt', which Wooper cannot run; it takes claude, devin, or codex{see}"
            )
        );
        assert_eq!(
            with("jobs", json!({"rewrite_places": 3})).unwrap_err(),
            format!(
                "wooper: [jobs] rewrite_places names 3, which Wooper cannot run; it takes claude, devin, or codex{see}"
            )
        );
    }

    #[test]
    fn local_and_swarm_settings_have_defaults_and_refuse_what_they_cannot_use() {
        let with = |key: &str, table: Value| {
            let mut v = values(json!({"review": {"timeout_minutes": 45}}));
            v.insert(key.into(), table);
            check(&v).map_err(|e| e.message)
        };
        let limits = with("local", json!({})).unwrap();
        assert_eq!(
            (
                limits.local.base,
                limits.local.uncommitted,
                limits.local.skip,
                limits.local.swarm
            ),
            (None, true, vec![], 0)
        );
        assert_eq!(
            (
                limits.swarm_agents,
                limits.swarm_angles.len(),
                limits.swarm_timeout
            ),
            (4, 6, None)
        );
        let limits = with(
            "local",
            json!({"base": "develop", "uncommitted": false, "skip": ["mutation"], "swarm": 2}),
        )
        .unwrap();
        assert_eq!(
            (
                limits.local.base.as_deref(),
                limits.local.uncommitted,
                limits.local.skip,
                limits.local.swarm
            ),
            (Some("develop"), false, vec!["mutation".to_string()], 2)
        );
        for (table, says) in [
            (
                json!({"local": {"skip": ["lint"]}}),
                "[local] skip takes a list of steps from setup, gaps, connections, examples, mutation",
            ),
            (
                json!({"local": {"swarm": 7}}),
                "[local] swarm takes a whole number of agents from 0 to 6",
            ),
            (
                json!({"local": {"base": ""}}),
                "[local] base takes the name of a branch or commit",
            ),
            (
                json!({"swarm": {"agents": 0}}),
                "[swarm] agents takes a whole number of agents from 1 to 6",
            ),
            (
                json!({"swarm": {"timeout_minutes": 61}}),
                "[swarm] timeout_minutes takes a number of minutes above 0, at most 60",
            ),
        ] {
            let (key, value) = table.as_object().unwrap().iter().next().unwrap();
            let message = with(key, value.clone()).map(|_| ()).unwrap_err();
            assert!(message.contains(says), "{message}");
        }
        // Each agent takes an angle of its own, so neither table may start more agents than there
        // are angles; [swarm] agents left out starts one per angle, up to its default.
        let two = json!({"agents": null, "angles": ["trust", "inputs"]});
        let both = |local: Value, swarm: Value| {
            let mut v = values(json!({"review": {"timeout_minutes": 45}}));
            v.insert("local".into(), local);
            let mut swarm = swarm;
            swarm.as_object_mut().unwrap().retain(|_, v| !v.is_null());
            v.insert("swarm".into(), swarm);
            check(&v).map_err(|e| e.message)
        };
        assert_eq!(both(json!({}), two.clone()).unwrap().swarm_agents, 2);
        let message = both(json!({"swarm": 3}), two.clone())
            .map(|_| ())
            .unwrap_err();
        assert!(
            message.contains("[local] swarm starts 3 agents, and [swarm] angles chooses only 2"),
            "{message}"
        );
        let message = both(
            json!({}),
            json!({"agents": 3, "angles": ["trust", "inputs"]}),
        )
        .map(|_| ())
        .unwrap_err();
        assert!(
            message.contains("[swarm] agents starts 3 agents, and [swarm] angles chooses only 2"),
            "{message}"
        );
    }

    #[test]
    fn an_overlay_merges_table_by_table_and_replaces_other_values() {
        let mut config =
            values(json!({"review": {"sessions": 2, "skills": ["a"]}, "ai": "claude"}));
        lay_over(
            &mut config,
            &values(json!({"review": {"sessions": 1}, "ai": "devin", "local": {"swarm": 2}})),
        );
        assert_eq!(
            Value::Object(config),
            json!({"review": {"sessions": 1, "skills": ["a"]}, "ai": "devin", "local": {"swarm": 2}})
        );
    }

    #[test]
    fn a_swarm_runs_on_the_asks_ai_unless_jobs_names_its_own() {
        let config = values(json!({"ai": "claude", "jobs": {"ask": "devin"}}));
        assert_eq!(job_agent(&config, "swarm"), "devin");
        let config = values(json!({"ai": "claude", "jobs": {"ask": "devin", "swarm": "codex"}}));
        assert_eq!(job_agent(&config, "swarm"), "codex");
    }

    #[test]
    fn devin_review_allow_takes_a_list_of_rules_and_review_allow_replace_true_or_false() {
        let with = |devin: Value| {
            let v = values(json!({"review": {"timeout_minutes": 45},
                                  "agents": {"devin": devin}}));
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        assert!(with(json!({"review_allow": ["Exec(docker compose ps)"]})).is_ok());
        assert!(with(json!({"review_allow": [], "review_allow_replace": true})).is_ok());
        for bad in [
            json!("Exec(make)"),
            json!([""]),
            json!([" Exec(make)"]),
            json!([1]),
        ] {
            assert_eq!(
                with(json!({"review_allow": bad})).unwrap_err(),
                format!(
                    "wooper: [agents.devin] review_allow is {}; it takes a list of Devin permission rules, such as [\"Exec(docker compose ps)\"], none empty or with spaces around it; see {}",
                    shown(&bad),
                    config_path().display()
                )
            );
        }
        assert_eq!(
            with(json!({"review_allow_replace": "yes"})).unwrap_err(),
            format!(
                "wooper: [agents.devin] review_allow_replace is 'yes'; it takes true or false; see {}",
                config_path().display()
            )
        );
        let w = Wooper {
            values: values(
                json!({"agents": {"devin": {"review_allow": ["Exec(make lint)"],
                                                       "review_allow_replace": true}}}),
            ),
            dir: PathBuf::new(),
            limits: check(&values(json!({"review": {"timeout_minutes": 45}}))).unwrap(),
            state: PathBuf::new(),
            login: String::new(),
            orgs: vec![],
            fixes_auto: true,
        };
        assert_eq!(w.agent_list("devin", "review_allow"), ["Exec(make lint)"]);
        assert!(w.agent_flag("devin", "review_allow_replace"));
        assert!(w.agent_list("codex", "review_allow").is_empty());
        assert!(!w.agent_flag("codex", "review_allow_replace"));
    }

    #[test]
    fn devin_sessions_must_be_separate_delete_or_keep() {
        let with = |sessions: Value| {
            let v = values(json!({"review": {"timeout_minutes": 45},
                                  "agents": {"devin": {"sessions": sessions}}}));
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        for ok in crate::agent::DEVIN_SESSIONS {
            assert!(with(json!(ok)).is_ok(), "{ok}");
        }
        assert_eq!(
            with(json!("hidden")).unwrap_err(),
            format!(
                "wooper: [agents.devin] sessions names 'hidden'; it takes separate, delete, or keep; see {}",
                config_path().display()
            )
        );
    }

    /// A Wooper whose agents' tables are agents.
    fn with_agents(agents: Value) -> Wooper {
        Wooper {
            values: values(json!({"agents": agents})),
            dir: PathBuf::new(),
            limits: check(&values(json!({"review": {"timeout_minutes": 45}}))).unwrap(),
            state: PathBuf::new(),
            login: String::new(),
            orgs: vec![],
            fixes_auto: true,
        }
    }

    #[test]
    fn a_review_runs_at_the_level_the_config_names_else_full_on_devin_and_auto_elsewhere() {
        let with = |agent: &str, level: Value| {
            let v = values(json!({"review": {"timeout_minutes": 45},
                                  "agents": {agent: {"review_level": level}}}));
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        for agent in ["claude", "devin", "codex"] {
            assert_eq!(with(agent, json!("auto")), Ok(()), "{agent}");
            assert_eq!(
                with(agent, json!("always")).unwrap_err(),
                format!(
                    "wooper: [agents.{agent}] review_level is 'always'; it takes auto, ask, or full; see {}",
                    config_path().display()
                )
            );
        }
        // A level of full warns as its run starts (once::spec), not as every command loads the
        // config, so the page's status reads print nothing.
        for (agent, level) in [
            ("devin", "ask"),
            ("codex", "ask"),
            ("devin", "full"),
            ("codex", "full"),
        ] {
            assert_eq!(with(agent, json!(level)), Ok(()), "{agent} {level}");
        }
        for level in ["ask", "full"] {
            assert_eq!(
                with("claude", json!(level)).unwrap_err(),
                format!(
                    "wooper: [agents.claude] review_level is {level}, but Claude Code reviews run only at auto on this Mac: a Claude review returns its findings as a structured answer, which only a one-shot run gives, and eevee runs a one-shot Claude only at auto here; see {}",
                    config_path().display()
                )
            );
        }
        let w = with_agents(json!({"devin": {"review_level": "auto"}}));
        assert_eq!(w.review_level("devin"), ReviewLevel::Auto);
        let w = with_agents(json!({}));
        assert_eq!(w.review_level("devin"), ReviewLevel::Full);
        assert_eq!(w.review_level("claude"), ReviewLevel::Auto);
        assert_eq!(w.review_level("codex"), ReviewLevel::Auto);
    }

    #[test]
    fn a_fix_agent_runs_at_the_level_the_config_names_else_one_that_asks_nothing() {
        let with = |agent: &str, level: Value| {
            let v = values(json!({"review": {"timeout_minutes": 45},
                                  "agents": {agent: {"fixes_level": level}}}));
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        // Claude too: a fix agent answers in text, so it runs as a session at any level.
        for agent in ["claude", "devin", "codex"] {
            for level in ["auto", "ask", "full"] {
                assert_eq!(with(agent, json!(level)), Ok(()), "{agent} {level}");
            }
            assert_eq!(
                with(agent, json!(true)).unwrap_err(),
                format!(
                    "wooper: [agents.{agent}] fixes_level is true; it takes auto, ask, or full; see {}",
                    config_path().display()
                )
            );
        }
        let w = with_agents(json!({"devin": {"fixes_level": "ask"}}));
        assert_eq!(w.fixes_level("devin"), ReviewLevel::Ask);
        let w = with_agents(json!({}));
        assert_eq!(w.fixes_level("devin"), ReviewLevel::Full);
        assert_eq!(w.fixes_level("claude"), ReviewLevel::Full);
        assert_eq!(w.fixes_level("codex"), ReviewLevel::Auto);
    }

    #[test]
    fn the_deny_lists_take_rules_in_their_clis_syntax_and_replace_true_or_false() {
        let with = |agent: &str, settings: Value| {
            let v = values(json!({"review": {"timeout_minutes": 45},
                                  "agents": {agent: settings}}));
            check(&v).map(|_| ()).map_err(|e| e.message)
        };
        assert!(
            with(
                "devin",
                json!({"review_deny": ["Exec(terraform apply)"], "fixes_deny": [],
                       "review_deny_replace": true, "fixes_deny_replace": false})
            )
            .is_ok()
        );
        assert!(with("claude", json!({"fixes_deny": ["Bash(terraform apply *)"]})).is_ok());
        assert_eq!(
            with("devin", json!({"fixes_deny": [" Exec(make)"]})).unwrap_err(),
            format!(
                "wooper: [agents.devin] fixes_deny is [\" Exec(make)\"]; it takes a list of Devin permission rules, such as [\"Exec(terraform apply)\"], none empty or with spaces around it; see {}",
                config_path().display()
            )
        );
        assert_eq!(
            with("claude", json!({"fixes_deny": "Bash(make *)"})).unwrap_err(),
            format!(
                "wooper: [agents.claude] fixes_deny is 'Bash(make *)'; it takes a list of Claude Code permission rules, such as [\"Bash(terraform apply *)\"], none empty or with spaces around it; see {}",
                config_path().display()
            )
        );
        assert_eq!(
            with("devin", json!({"review_deny_replace": 1})).unwrap_err(),
            format!(
                "wooper: [agents.devin] review_deny_replace is 1; it takes true or false; see {}",
                config_path().display()
            )
        );
    }

    #[test]
    fn the_time_limits_take_what_their_commands_can_keep() {
        let base = || {
            values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": {"timeout_minutes": 45}}),
            )
        };
        let limits = check(&base()).unwrap();
        assert_eq!((limits.poll, limits.review, limits.ask), (10, 45.0, 30.0));
        let with = |table: &str, value: Value| {
            let mut v = base();
            v.entry(table)
                .or_insert(json!({}))
                .as_object_mut()
                .unwrap()
                .insert("timeout_minutes".into(), value);
            check(&v)
        };
        // A poll takes 2 to 3 minutes; a float, even 7.0, is refused, as the settings form sends whole
        // numbers.
        assert_eq!(with("poll", json!(7)).unwrap().poll, 7);
        for bad in [
            json!(7.0),
            json!(3),
            json!(4.0),
            json!(7.5),
            json!("7"),
            json!(true),
        ] {
            assert!(with("poll", bad.clone()).is_err(), "poll {bad}");
        }
        for (good, minutes) in [(json!(7), 7.0), (json!(2.5), 2.5)] {
            assert_eq!(with("ask", good).unwrap().ask, minutes);
        }
        assert_eq!(with("ask", json!(60)).unwrap().ask, 60.0);
        for bad in [json!(0), json!(60.5), json!("7"), json!(true)] {
            assert!(with("ask", bad.clone()).is_err(), "ask {bad}");
        }
        for (good, minutes) in [
            (json!(45), 45.0),
            (json!(1), 1.0),
            (json!(45.0), 45.0),
            (json!(1.5), 1.5),
            (json!(0.05), 0.05),
            (json!(2000), 2000.0),
            (json!(100_000), 100_000.0),
        ] {
            assert_eq!(with("review", good).unwrap().review, minutes);
        }
        for bad in [
            json!(0.04),
            json!(100_000.5),
            json!(0),
            json!(0.0),
            json!(-5),
            json!("45"),
            json!(true),
        ] {
            assert!(with("review", bad.clone()).is_err(), "review {bad}");
        }
        let mut no_review_limit = base();
        no_review_limit.remove("review");
        assert_eq!(check(&no_review_limit).unwrap().review, 45.0);
    }

    #[test]
    fn a_round_runs_3_reviews_at_once_here_and_5_on_a_provider_unless_review_says_otherwise() {
        let with = |key: &str, parallel: Option<Value>| {
            let mut review = json!({"timeout_minutes": 45});
            if let Some(p) = parallel {
                review[key] = p;
            }
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": review}),
            ))
        };
        let limits = with("local_parallel", None).unwrap();
        assert_eq!((limits.local_parallel, limits.provider_parallel), (3, 5));
        for (key, most) in [
            ("local_parallel", MAX_REVIEW_PARALLEL),
            ("provider_parallel", MAX_PROVIDER_PARALLEL),
        ] {
            for good in [1, 2, most] {
                let limits = with(key, Some(json!(good))).unwrap();
                let got = match key {
                    "provider_parallel" => limits.provider_parallel,
                    _ => limits.local_parallel,
                };
                assert_eq!(got, good as usize, "{key}");
            }
            for bad in [
                json!(0),
                json!(most + 1),
                json!(-1),
                json!(2.0),
                json!("2"),
                json!(true),
            ] {
                let e = with(key, Some(bad.clone())).err().expect("refused");
                assert!(
                    e.message.contains(&format!(
                        "[review] {key} takes a whole number of reviews from 1 to {most}"
                    )),
                    "{key} {bad}: {}",
                    e.message
                );
            }
            // The settings form's schema gives the same bounds.
            let schema = &settings_schema().unwrap()["properties"]["review"]["properties"][key];
            assert_eq!(
                (&schema["minimum"], &schema["maximum"], &schema["type"]),
                (&json!(1), &json!(most), &json!("integer"))
            );
        }
        let read = |review: Value| read_settings(&values(json!({ "review": review }))).unwrap();
        let defaults = read(json!({"timeout_minutes": 45}));
        assert_eq!(
            (
                &defaults["review"]["local_parallel"],
                &defaults["review"]["provider_parallel"]
            ),
            (&json!(REVIEW_PARALLEL), &json!(PROVIDER_PARALLEL))
        );
    }

    #[test]
    fn a_review_runs_2_sessions_unless_review_sessions_says_1_to_4() {
        let with = |sessions: Option<Value>| {
            let mut review = json!({"timeout_minutes": 45});
            if let Some(n) = sessions {
                review["sessions"] = n;
            }
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": review}),
            ))
        };
        assert_eq!(with(None).unwrap().sessions, 2);
        for good in [1, 3, 4] {
            assert_eq!(with(Some(json!(good))).unwrap().sessions, good as usize);
        }
        for bad in [json!(0), json!(5), json!(2.0), json!("2")] {
            let e = with(Some(bad.clone())).err().expect("refused");
            assert!(
                e.message
                    .contains("[review] sessions takes a whole number of sessions from 1 to 4"),
                "{bad}: {}",
                e.message
            );
        }
        // The settings form's schema gives the same bounds and the same default.
        let sessions =
            &settings_schema().unwrap()["properties"]["review"]["properties"]["sessions"];
        assert_eq!(
            (
                &sessions["minimum"],
                &sessions["maximum"],
                &sessions["type"]
            ),
            (&json!(1), &json!(MAX_REVIEW_SESSIONS), &json!("integer"))
        );
        assert_eq!(
            read_settings(&values(json!({"review": {"timeout_minutes": 45}}))).unwrap()["review"]["sessions"],
            json!(REVIEW_SESSIONS)
        );
    }

    #[test]
    fn a_pr_review_skips_gaps_and_mutation_unless_review_skip_lists_other_steps() {
        let with = |skip: Option<Value>| {
            let mut review = json!({"timeout_minutes": 45});
            if let Some(s) = skip {
                review["skip"] = s;
            }
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": review}),
            ))
        };
        assert_eq!(with(None).unwrap().review_skip, ["gaps", "mutation"]);
        assert!(with(Some(json!([]))).unwrap().review_skip.is_empty());
        assert_eq!(
            with(Some(json!(["setup", "examples"])))
                .unwrap()
                .review_skip,
            ["setup", "examples"]
        );
        for bad in [json!(["lint"]), json!("gaps"), json!([1])] {
            let e = with(Some(bad.clone())).err().expect("refused");
            assert!(
                e.message.contains(
                    "[review] skip takes a list of steps from setup, gaps, connections, examples, mutation"
                ),
                "{bad}: {}",
                e.message
            );
        }
        // The settings form shows the same default and offers the same steps.
        assert_eq!(
            read_settings(&values(json!({"review": {"timeout_minutes": 45}}))).unwrap()["review"]["skip"],
            json!(["gaps", "mutation"])
        );
        assert_eq!(
            settings_schema().unwrap()["properties"]["review"]["properties"]["skip"]["items"]["enum"],
            json!(STEPS)
        );
    }

    #[test]
    fn the_test_gaps_step_stops_at_10_minutes_unless_review_test_gaps_minutes_says_up_to_30() {
        let with = |minutes: Option<Value>| {
            let mut review = json!({"timeout_minutes": 45});
            if let Some(m) = minutes {
                review["test_gaps_minutes"] = m;
            }
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": review}),
            ))
        };
        assert_eq!(with(None).unwrap().test_gaps, 10.0);
        // Fractions of a minute too, which let a test stop the step in seconds.
        for (good, got) in [(json!(0.05), 0.05), (json!(3), 3.0), (json!(30), 30.0)] {
            assert_eq!(with(Some(good)).unwrap().test_gaps, got);
        }
        for bad in [json!(0), json!(-1), json!(30.5), json!("10"), json!(true)] {
            let e = with(Some(bad.clone())).err().expect("refused");
            assert!(
                e.message.contains(
                    "[review] test_gaps_minutes takes a number of minutes above 0, at most 30"
                ),
                "{bad}: {}",
                e.message
            );
        }
        // The settings form's schema gives the same bounds and the same default.
        let schema =
            &settings_schema().unwrap()["properties"]["review"]["properties"]["test_gaps_minutes"];
        assert_eq!(
            (
                &schema["exclusiveMinimum"],
                schema["maximum"].as_f64(),
                &schema["type"]
            ),
            (&json!(0), Some(MAX_TEST_GAPS_MINUTES), &json!("number"))
        );
        assert_eq!(
            read_settings(&values(json!({"review": {"timeout_minutes": 45}}))).unwrap()["review"]["test_gaps_minutes"],
            json!(TEST_GAPS_MINUTES)
        );
    }

    #[test]
    fn the_go_cache_and_node_modules_caps_take_numbers_of_gb_above_0_with_defaults() {
        let with = |review: Value| {
            let mut all = json!({"timeout_minutes": 45});
            all.as_object_mut()
                .unwrap()
                .extend(review.as_object().unwrap().clone());
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"}, "review": all}),
            ))
        };
        assert_eq!(with(json!({})).unwrap().go_cache_gb, 8.0);
        assert_eq!(with(json!({})).unwrap().node_modules_gb, 8.0);
        assert_eq!(
            with(json!({"node_modules_gb": 2})).unwrap().node_modules_gb,
            2.0
        );
        for bad in [json!(0), json!("30")] {
            let e = with(json!({"node_modules_gb": bad}))
                .err()
                .expect("refused");
            assert!(
                e.message
                    .contains("[review] node_modules_gb takes a number of GB above 0")
            );
        }
        assert_eq!(with(json!({"go_cache_gb": 0.5})).unwrap().go_cache_gb, 0.5);
        for bad in [json!(0), json!(-1), json!("20"), json!(true)] {
            let e = with(json!({"go_cache_gb": bad})).err().expect("refused");
            assert!(
                e.message
                    .contains("[review] go_cache_gb takes a number of GB above 0")
            );
        }
        for bad in [json!(""), json!(3), json!(["a"])] {
            let e = with(json!({"go_cache": bad})).err().expect("refused");
            assert!(
                e.message
                    .contains("[review] go_cache takes the path of a folder")
            );
        }
        assert!(with(json!({"go_cache": "~/go-build"})).is_ok());
        // It moved to eevee's config, so it is no key of Wooper's.
        let e = with(json!({"store_budget_gb": 20})).err().expect("refused");
        assert!(
            e.message
                .contains("has [review] store_budget_gb, which is no setting")
        );
        assert!(with(json!({"default_image": "registry.example.com/tools:1"})).is_ok());
        for bad in [json!(""), json!(" "), json!(1)] {
            let e = with(json!({"default_image": bad})).err().expect("refused");
            assert!(
                e.message
                    .contains("[review] default_image takes a registry reference"),
                "{}",
                e.message
            );
        }
        for good in ["asked", "all"] {
            assert!(with(json!({"auto_environment": good})).is_ok());
        }
        for bad in [json!("some"), json!(""), json!(true)] {
            let e = with(json!({"auto_environment": bad}))
                .err()
                .expect("refused");
            assert!(
                e.message
                    .contains("[review] auto_environment takes \"asked\""),
                "{}",
                e.message
            );
        }
    }

    #[test]
    fn the_clones_history_and_size_cap_default_to_365_days_and_2_gb() {
        let with = |cache: Value| {
            check(&values(
                json!({"jobs": {"review": "claude", "poll": "claude"},
                "review": {"timeout_minutes": 45}, "cache": cache}),
            ))
        };
        let defaults = with(json!({})).unwrap();
        assert_eq!((defaults.history_days, defaults.clone_gb), (365, 2.0));
        let set = with(json!({"history_days": 0, "clone_gb": 0.5})).unwrap();
        assert_eq!((set.history_days, set.clone_gb), (0, 0.5));
        for bad in [json!(-1), json!(30.0), json!("30")] {
            let e = with(json!({"history_days": bad})).err().expect("refused");
            assert!(
                e.message
                    .contains("[cache] history_days takes a whole number")
            );
        }
        for bad in [json!(0), json!("2")] {
            let e = with(json!({"clone_gb": bad})).err().expect("refused");
            assert!(
                e.message
                    .contains("[cache] clone_gb takes a number of GB above 0")
            );
        }
    }

    #[test]
    fn an_agent_thinks_at_medium_effort_unless_its_effort_says_otherwise() {
        let wooper = Wooper {
            values: values(
                json!({"agents": {"claude": {"review_model": "m"}, "codex": {"effort": "high"}}}),
            ),
            dir: PathBuf::new(),
            limits: Limits {
                poll: 10,
                review: 45.0,
                ask: 10.0,
                test_gaps: TEST_GAPS_MINUTES,
                review_stall: REVIEW_STALL_MINUTES,
                provider_snapshot_days: PROVIDER_SNAPSHOT_DAYS,
                provider_idle: PROVIDER_IDLE_MINUTES,
                local_parallel: 3,
                provider_parallel: 5,
                sessions: 1,
                sandbox_keep: SANDBOX_KEEP_MINUTES,
                check_resources: eevee_sandbox::types::Resources {
                    cpu: "8".into(),
                    memory: "16Gi".into(),
                },
                busy_load_per_cpu: 1.5,
                go_cache_gb: GO_CACHE_GB,
                node_modules_gb: NODE_MODULES_GB,
                history_days: HISTORY_DAYS,
                clone_gb: CLONE_GB,
                swarm_agents: 4,
                swarm_angles: Vec::new(),
                swarm_timeout: None,
                fixes_timeout: FIXES_TIMEOUT_MINUTES,
                local: Default::default(),
                review_skip: Vec::new(),
            },
            state: PathBuf::new(),
            login: String::new(),
            orgs: Vec::new(),
            fixes_auto: true,
        };
        assert_eq!(wooper.effort("claude"), "medium");
        assert_eq!(wooper.effort("codex"), "high");
    }

    #[test]
    fn a_fix_agent_runs_on_fixes_model_else_the_swarm_model_else_the_ask_model() {
        let w = with_agents(json!({
            "claude": {"review_model": "r", "ask_model": "a", "swarm_model": "s", "fixes_model": "f"},
            "devin": {"review_model": "r", "ask_model": "a", "swarm_model": "s"},
            "codex": {"ask_model": "a"},
        }));
        assert_eq!(w.fixes_model("claude").as_deref(), Some("f"));
        assert_eq!(w.fixes_model("devin").as_deref(), Some("s"));
        assert_eq!(w.fixes_model("codex").as_deref(), Some("a"));
        assert_eq!(with_agents(json!({})).fixes_model("codex"), None);
    }

    #[test]
    fn an_agents_asks_run_on_its_ask_model_else_its_review_model() {
        let wooper = Wooper {
            values: values(json!({"agents": {
                "claude": {"review_model": "claude-review", "ask_model": "claude-ask"},
                "devin": {"review_model": "devin-review"},
                "codex": {"poll_model": "codex-poll"},
            }})),
            dir: PathBuf::new(),
            limits: Limits {
                poll: 10,
                review: 45.0,
                ask: 10.0,
                test_gaps: TEST_GAPS_MINUTES,
                review_stall: REVIEW_STALL_MINUTES,
                provider_snapshot_days: PROVIDER_SNAPSHOT_DAYS,
                provider_idle: PROVIDER_IDLE_MINUTES,
                local_parallel: 3,
                provider_parallel: 5,
                sessions: 1,
                sandbox_keep: SANDBOX_KEEP_MINUTES,
                check_resources: eevee_sandbox::types::Resources {
                    cpu: "8".into(),
                    memory: "16Gi".into(),
                },
                busy_load_per_cpu: 1.5,
                go_cache_gb: GO_CACHE_GB,
                node_modules_gb: NODE_MODULES_GB,
                history_days: HISTORY_DAYS,
                clone_gb: CLONE_GB,
                swarm_agents: 4,
                swarm_angles: Vec::new(),
                swarm_timeout: None,
                fixes_timeout: FIXES_TIMEOUT_MINUTES,
                local: Default::default(),
                review_skip: Vec::new(),
            },
            state: PathBuf::new(),
            login: String::new(),
            orgs: Vec::new(),
            fixes_auto: true,
        };
        assert_eq!(wooper.ask_model("claude").unwrap(), "claude-ask");
        assert_eq!(wooper.ask_model("devin").unwrap(), "devin-review");
        // With neither, the error names review_model, which every config must give Claude and Devin.
        let error = wooper.ask_model("codex").unwrap_err().message;
        assert!(
            error.contains("[agents.codex] has no review_model"),
            "{error}"
        );
    }

    #[test]
    fn a_key_wooper_doesnt_read_fails_naming_it_and_the_file() {
        let refused = |v: Value| check(&values(v)).map(|_| ()).unwrap_err().message;
        let says = |named: &str| {
            format!(
                "wooper: {} has {named}, which is no setting Wooper reads; delete it",
                config_path().display()
            )
        };
        // A key renamed or dropped since reads as nothing at all, never as the new key's default.
        assert_eq!(
            refused(json!({"review": {"parallel": 1}})),
            says("[review] parallel")
        );
        assert_eq!(
            refused(json!({"repos": {"o/r": {"setup": "s.sh", "environment": "e.json"}}})),
            says("[repos.\"o/r\"] environment")
        );
        assert_eq!(refused(json!({"summary": {}})), says("summary"));
        assert_eq!(
            refused(json!({"slack": {"summary_channel": "C1"}})),
            says("[slack] summary_channel")
        );
        assert_eq!(
            refused(json!({"agents": {"codex": {"review_allow": []}}})),
            says("[agents.codex] review_allow")
        );
        assert_eq!(
            refused(json!({"agents": {"gpt": {}}})),
            says("[agents] gpt")
        );
        assert_eq!(
            refused(json!({"review": {"skill_sets": [{"paths": ["a/**"], "skils": ["x"]}]}})),
            says("[[review.skill_sets]] skils")
        );
        assert_eq!(
            refused(json!({"check": {"resources": {"gpu": "1"}}})),
            says("[check.resources] gpu")
        );
        // No config at all, as before the first settings set, has nothing to refuse.
        assert!(check(&Map::new()).is_ok());
        // Every key the example config sets or shows commented out is one Wooper reads.
        let example = fs::read_to_string(root().join("examples/config.example.toml")).unwrap();
        let uncommented: String = example
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(rest)
                    if (rest.starts_with('[') && rest.ends_with(']'))
                        || rest.split_once(" = ").is_some_and(|(key, _)| {
                            key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                        }) =>
                {
                    rest
                }
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let path = Path::new("config.example.toml");
        known(&parse(&uncommented, path).unwrap()).unwrap();
    }

    #[test]
    fn the_settings_schema_names_only_known_keys() {
        // The form's `ai` is the config's `ai` and [jobs] (save_ai), so its keys are the form's own.
        fn walk(schema: &Value, keys: &[(&str, Known)], at: &str) {
            let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
                return;
            };
            for (key, sub) in properties {
                if at.is_empty() && key == "ai" {
                    continue;
                }
                let Some((_, kind)) = keys.iter().find(|(name, _)| name == key) else {
                    panic!(
                        "the settings schema names {at}.{key}, which the config's check refuses"
                    );
                };
                if let Known::Table(inner) = kind {
                    walk(sub, inner, &format!("{at}.{key}"));
                }
            }
        }
        walk(&settings_schema().unwrap(), KNOWN, "");
    }
}
