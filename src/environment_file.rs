//! A repo's environment file, which `[repos."org/name"] environment` names (relative to Whooper's
//! config folder), and which says how a review of the repo on a provider makes its environments
//! (src/review/env_place.rs):
//!
//! ```json
//! {"image": "registry.example.com/core-review:1",
//!  "setup": "make deps",
//!  "setup_secrets": ["GITHUB_READ_TOKEN",
//!                    {"name": "REGISTRY_TOKEN", "command": ["mint-token", "--ttl", "3600"],
//!                     "fix": "sign in with mint-token login"}],
//!  "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org"]},
//!  "start": "make db", "teardown": "make db-stop", "review_network": {"mode": "off"},
//!  "resources": {"cpu": "8", "memory": "16Gi"},
//!  "store": {"lockfiles": ["package-lock.json", "services/*/go.sum"], "keep": 2,
//!            "invalidate": ["db/migrations/**"]}}
//! ```
//!
//! `image` is a registry reference holding the agent's CLI, git, and perl. `setup` runs once a
//! review, in /workspace of a setup environment of its own, which alone holds `setup_secrets` and
//! reaches `setup_network`; `start` runs in /workspace before each agent step (while the checkouts
//! are made, in an environment from a dependency store), in an environment made from the setup's
//! snapshot, which reaches the agent's service and `review_network`'s hosts,
//! and in each environment of the review's steps that run the PR's code (test-gaps, mutation,
//! examples); `teardown` runs in /workspace of each environment Whooper deletes itself, the setup's and
//! the steps', just before it does, as a repo's teardown script does on this Mac. Only `image` is
//! required; a network left out is `off`, and `resources`, the CPUs and memory of each environment
//! the review makes (the setup's, every step's, and its asks' and swarm agents'), as Kubernetes quantities, default to 8 CPUs
//! and 16 GiB. A setup secret is the name of one the provider holds, or an object whose command Whooper
//! runs on this Mac, without a shell, before each setup command, its output trimmed being the value
//! (src/review/env_place.rs's mint), with `fix`, if given, saying how to mend a command that fails.
//! `store` makes the repo's reviews start from a dependency store when they can (src/stores.rs), with
//! `archive` naming folders kept as one archive each and unpacked as each environment starts: a
//! snapshot of the default branch's checkout after `store.setup` (the file's `setup` when left out)
//! ran there, rebuilt when a file `lockfiles` matches changes on the default branch, at most `keep` of
//! them (2 when left out) kept; a file `invalidate` matches, such as a migration the store's setup
//! applied, that differs from the store's rules a store out as a hit (src/stores.rs's decide), so
//! the review's setup runs on top of the newest store, which must then bring such files up to date
//! itself (a near miss).
//! A review environment's network is
//! always an allowlist (eevee keeps an agent to its service's hosts plus a list), so
//! `review_network` can't be `open`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use eevee_sandbox::types::{Network, Resources};
use regex::Regex;
use serde_json::Value;

use crate::fsx::{Exit, Result};

/// The keys an environment file may hold.
const KEYS: [&str; 10] = [
    "image",
    "setup",
    "setup_secrets",
    "setup_network",
    "start",
    "teardown",
    "review_network",
    "resources",
    "review_resources",
    "store",
];

/// The review's sandbox's resources when the file names none (src/review/env_place.rs's
/// open_sandbox): 16 CPUs and 32 GiB, as the agent and every step that runs the PR's code share it,
/// or `resources`' where that is more.
pub fn default_review_resources() -> Resources {
    Resources {
        cpu: "16".into(),
        memory: "32Gi".into(),
    }
}

/// Each of resources' CPUs and memory, or floor's where it is more: a file that sized `resources`
/// above the sandbox's default keeps its size for the agent, which ran in an environment of
/// `resources` before the sandbox.
fn at_least(resources: &Resources, floor: &Resources) -> Resources {
    let cpus = |q: &str| match q.strip_suffix('m') {
        Some(milli) => milli.parse::<f64>().unwrap_or(0.0) / 1000.0,
        None => q.parse::<f64>().unwrap_or(0.0),
    };
    let bytes = |q: &str| {
        let suffixes: [(&str, f64); 11] = [
            ("Ki", 1024f64),
            ("Mi", 1024f64.powi(2)),
            ("Gi", 1024f64.powi(3)),
            ("Ti", 1024f64.powi(4)),
            ("Pi", 1024f64.powi(5)),
            ("k", 1e3),
            ("M", 1e6),
            ("G", 1e9),
            ("T", 1e12),
            ("P", 1e15),
            ("", 1.0),
        ];
        suffixes
            .iter()
            .find_map(|(suffix, times)| {
                q.strip_suffix(suffix)
                    .and_then(|n| n.parse::<f64>().ok())
                    .map(|n| n * times)
            })
            .unwrap_or(0.0)
    };
    Resources {
        cpu: match cpus(&resources.cpu) > cpus(&floor.cpu) {
            true => resources.cpu.clone(),
            false => floor.cpu.clone(),
        },
        memory: match bytes(&resources.memory) > bytes(&floor.memory) {
            true => resources.memory.clone(),
            false => floor.memory.clone(),
        },
    }
}

/// Each environment's resources when the file names none: 8 CPUs, so a Rust repo's tests, which
/// build and run on every core, take minutes rather than tens of them.
pub fn default_resources() -> Resources {
    Resources {
        cpu: "8".into(),
        memory: "16Gi".into(),
    }
}

/// A Kubernetes CPU quantity, whole or decimal CPUs or millicpus, and a memory quantity in bytes,
/// with an optional decimal or binary suffix. Each must be more than 0, which `positive` checks.
static CPU: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+(\.[0-9]+)?m?$").unwrap());
static MEMORY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+(\.[0-9]+)?([KMGTP]i|[kMGTP])?$").unwrap());

/// A setup secret whose value Whooper makes on this Mac for each setup, by running command.
#[derive(Clone, Debug, PartialEq)]
pub struct MintedSecret {
    pub name: String,
    pub command: Vec<String>,
    /// How to mend a command that fails, such as "sign in with mint-token login".
    pub fix: Option<String>,
}

/// A secret's name, which the setup gets as an environment variable of that name.
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub image: String,
    pub setup: Option<String>,
    /// The names of the setup's secrets that the provider holds.
    pub setup_secrets: Vec<String>,
    /// The setup's secrets that Whooper mints on this Mac.
    pub minted_secrets: Vec<MintedSecret>,
    pub setup_network: Network,
    pub start: Option<String>,
    pub teardown: Option<String>,
    /// The hosts review environments reach besides the agent's service.
    pub review_hosts: Vec<String>,
    /// The CPUs and memory of each environment the review makes.
    pub resources: Resources,
    /// The CPUs and memory of the review's sandbox, which the agent and the steps share.
    pub review_resources: Resources,
    /// How the repo's dependency stores are made, when it has them.
    pub store: Option<StoreRecipe>,
}

/// The `store` of an environment file: how the repo's dependency stores are made and when a review
/// may start from one (src/stores.rs).
#[derive(Clone, Debug, PartialEq)]
pub struct StoreRecipe {
    /// The command that installs the dependencies, the file's setup when the store names none.
    pub setup: Option<String>,
    /// Path globs of the files whose change on the default branch makes a new store, such as
    /// lockfiles; a review starts from a store only while the lockfiles nearest its changes match.
    pub lockfiles: Vec<String>,
    /// How many stores of the repo stay.
    pub keep: usize,
    /// Path globs of files that rule a store out as a hit when they differ from its own, so the
    /// review's setup runs on top of it (a near miss), such as migrations
    /// the setup applied.
    pub invalidate: Vec<String>,
    /// Folders under /workspace the setup fills with many small files, such as node_modules, which
    /// the store keeps as one archive each, since a provider restores a snapshot file by file.
    pub archive: Vec<String>,
    /// Whether the build drops from the archived folders what no review runs (STORE_PRUNE): source
    /// maps, packages' own tests, Go modules' tests and test data, and other platforms' binaries.
    pub prune: bool,
}

/// How many stores of a repo stay when its environment file's store names no keep.
pub const STORE_KEEP: usize = 2;

/// Reads the environment file at path, refusing one that isn't as the module's comment says.
pub fn read(path: &Path) -> Result<EnvironmentFile> {
    let bad = |why: String| Exit::new(1, format!("whooper: {}: {why}", path.display()));
    let text = std::fs::read_to_string(path).map_err(|e| bad(format!("can't read it: {e}")))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| bad(format!("it is not JSON: {e}")))?;
    let Some(object) = value.as_object() else {
        return Err(bad("it is not a JSON object".into()));
    };
    if let Some(key) = object.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(bad(format!(
            "it holds {key}, which is none of {}",
            KEYS.join(", ")
        )));
    }
    let text_of = |key: &str| -> Result<Option<String>> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(bad(format!(
                "{key} must be a command, a string that isn't empty"
            ))),
        }
    };
    let network = |key: &str| -> Result<Network> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(Network::Off),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                bad(format!(
                    "{key} must be {{\"mode\": \"off\"}}, {{\"mode\": \"open\"}}, or {{\"mode\": \"allow\", \"hosts\": [...]}}: {e}"
                ))
            }),
        }
    };
    let Some(image) = text_of("image")? else {
        return Err(bad(
            "it names no image, the registry reference its environments come from".into(),
        ));
    };
    let (setup_secrets, minted_secrets) = match object.get("setup_secrets") {
        None | Some(Value::Null) => (vec![], vec![]),
        Some(Value::Array(entries)) => secrets(entries).map_err(bad)?,
        Some(_) => return Err(bad(SECRETS.into())),
    };
    let review_hosts = match network("review_network")? {
        Network::Off => vec![],
        Network::Allow { hosts } => hosts,
        Network::Open => {
            return Err(bad(
                "review_network can't be open: a review's environment reaches only its agent's service and the hosts review_network lists".into(),
            ));
        }
    };
    let resources = match object.get("resources") {
        None | Some(Value::Null) => default_resources(),
        Some(v) => resources(v).ok_or_else(|| {
            bad(r#"resources must be {"cpu": ..., "memory": ...}, Kubernetes quantities such as "8" and "16Gi""#.into())
        })?,
    };
    let review_resources = match object.get("review_resources") {
        None | Some(Value::Null) => at_least(&resources, &default_review_resources()),
        Some(v) => self::resources(v).ok_or_else(|| {
            bad(r#"review_resources must be {"cpu": ..., "memory": ...}, Kubernetes quantities such as "16" and "32Gi""#.into())
        })?,
    };
    let store = match object.get("store") {
        None | Some(Value::Null) => None,
        Some(v) => Some(store(v).ok_or_else(|| bad(STORE.into()))?),
    };
    Ok(EnvironmentFile {
        path: path.to_path_buf(),
        image,
        setup: text_of("setup")?,
        setup_secrets,
        minted_secrets,
        setup_network: network("setup_network")?,
        start: text_of("start")?,
        teardown: text_of("teardown")?,
        review_hosts,
        resources,
        review_resources,
        store,
    })
}

/// What store must be.
const STORE: &str = r#"store must be {"lockfiles": [...], "setup": ..., "keep": ..., "invalidate": [...], "archive": [...]}: lockfiles a list of path globs such as "services/*/go.sum", at least one; setup, if given, a command; keep, if given, a whole number of stores of at least 1; invalidate, if given, a list of path globs; archive, if given, a list of folders under /workspace, such as "head/app/node_modules", each a plain relative path, never head or its .git; prune, if given, true or false"#;

/// The store value names, or None unless it is as STORE says.
fn store(value: &Value) -> Option<StoreRecipe> {
    let object = value.as_object()?;
    if !object.keys().all(|k| {
        [
            "setup",
            "lockfiles",
            "keep",
            "invalidate",
            "archive",
            "prune",
        ]
        .contains(&k.as_str())
    }) {
        return None;
    }
    let globs = |key: &str| -> Option<Vec<String>> {
        match object.get(key) {
            None => Some(vec![]),
            Some(Value::Array(globs)) => globs
                .iter()
                .map(|g| {
                    g.as_str()
                        .filter(|g| !g.trim().is_empty())
                        .map(String::from)
                })
                .collect(),
            Some(_) => None,
        }
    };
    let setup = match object.get("setup") {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(_) => return None,
    };
    let keep = match object.get("keep") {
        None => STORE_KEEP,
        Some(v) => v.as_u64().filter(|&n| n >= 1)? as usize,
    };
    let lockfiles = globs("lockfiles").filter(|l| !l.is_empty())?;
    let archive = globs("archive")?;
    let plain = |p: &String| {
        !p.starts_with('/')
            && !p.ends_with('/')
            && p.split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
            && p != "head"
            && p != "head/.git"
            && !p.starts_with("head/.git/")
            && !p.starts_with(".whooper")
    };
    if !archive.iter().all(plain) {
        return None;
    }
    let prune = match object.get("prune") {
        None => false,
        Some(v) => v.as_bool()?,
    };
    Some(StoreRecipe {
        setup,
        lockfiles,
        keep,
        invalidate: globs("invalidate")?,
        archive,
        prune,
    })
}

/// What setup_secrets must be.
const SECRETS: &str = r#"setup_secrets must list secrets: each the name of one the provider holds, or {"name": ..., "command": [...], "fix": ...}, one Whooper mints on this Mac by running command (fix is optional), each name a variable's, such as "GITHUB_READ_TOKEN", and named once"#;

/// The setup secrets entries list, the provider's names and the minted ones, or why they aren't as
/// SECRETS says.
fn secrets(entries: &[Value]) -> std::result::Result<(Vec<String>, Vec<MintedSecret>), String> {
    let (mut named, mut minted) = (vec![], vec![]);
    let mut seen = std::collections::BTreeSet::new();
    for entry in entries {
        let name = match entry {
            Value::String(name) => {
                named.push(name.clone());
                name.clone()
            }
            Value::Object(object) => {
                let text = |v: &Value| {
                    v.as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                };
                let name = object.get("name").and_then(text);
                let command: Option<Vec<String>> = match object.get("command") {
                    Some(Value::Array(argv)) if !argv.is_empty() => argv.iter().map(text).collect(),
                    _ => None,
                };
                let fix = match object.get("fix") {
                    None => Some(None),
                    Some(v) => text(v).map(Some),
                };
                let known = object
                    .keys()
                    .all(|k| ["name", "command", "fix"].contains(&k.as_str()));
                let (Some(name), Some(command), Some(fix), true) = (name, command, fix, known)
                else {
                    return Err(SECRETS.into());
                };
                minted.push(MintedSecret {
                    name: name.clone(),
                    command,
                    fix,
                });
                name
            }
            _ => return Err(SECRETS.into()),
        };
        if !NAME.is_match(&name) || !seen.insert(name) {
            return Err(SECRETS.into());
        }
    }
    Ok((named, minted))
}

/// The resources value names, or None unless it holds exactly a CPU and a memory quantity, each more
/// than 0.
fn resources(value: &Value) -> Option<Resources> {
    let object = value.as_object()?;
    if object.len() != 2 {
        return None;
    }
    let quantity = |key: &str, form: &Regex| {
        let text = object.get(key)?.as_str()?;
        let positive = text
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .parse::<f64>()
            .is_ok_and(|n| n > 0.0);
        (form.is_match(text) && positive).then(|| text.to_string())
    };
    Some(Resources {
        cpu: quantity("cpu", &CPU)?,
        memory: quantity("memory", &MEMORY)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> Result<EnvironmentFile> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("env.json");
        std::fs::write(&path, text).unwrap();
        read(&path)
    }

    #[test]
    fn an_environment_file_needs_an_image_and_defaults_its_networks_to_off() {
        let env = read_text(r#"{"image": "r/i:1"}"#).unwrap();
        assert_eq!(env.image, "r/i:1");
        assert_eq!(env.setup_network, Network::Off);
        assert!(env.review_hosts.is_empty() && env.setup.is_none() && env.start.is_none());
        assert!(env.teardown.is_none());
        let env = read_text(
            r#"{"image": "r/i:1", "setup": "make", "setup_secrets": ["T"], "start": "db", "teardown": "stop",
                "setup_network": {"mode": "open"}, "review_network": {"mode": "allow", "hosts": ["pypi.org"]}}"#,
        )
        .unwrap();
        assert_eq!(env.setup_secrets, ["T"]);
        assert_eq!(env.teardown.as_deref(), Some("stop"));
        assert_eq!(env.setup_network, Network::Open);
        assert_eq!(env.review_hosts, ["pypi.org"]);
        for (text, why) in [
            (r#"{"setup": "make"}"#, "names no image"),
            (r#"{"image": "i", "extra": 1}"#, "holds extra"),
            (
                r#"{"image": "i", "review_network": {"mode": "open"}}"#,
                "can't be open",
            ),
            (r#"{"image": "i", "setup_secrets": "T"}"#, "list secrets"),
        ] {
            let e = read_text(text).unwrap_err();
            assert!(e.message.contains(why), "{}", e.message);
        }
    }

    #[test]
    fn a_setup_secret_is_a_providers_name_or_a_command_minting_it_on_this_mac() {
        let env = read_text(
            r#"{"image": "i", "setup_secrets": ["T", {"name": "M", "command": ["mint", "--ttl", "60"]},
                {"name": "N", "command": ["n"], "fix": "sign in with n login"}]}"#,
        )
        .unwrap();
        assert_eq!(env.setup_secrets, ["T"]);
        assert_eq!(
            env.minted_secrets,
            [
                MintedSecret {
                    name: "M".into(),
                    command: vec!["mint".into(), "--ttl".into(), "60".into()],
                    fix: None
                },
                MintedSecret {
                    name: "N".into(),
                    command: vec!["n".into()],
                    fix: Some("sign in with n login".into())
                }
            ]
        );
        for secrets in [
            r#"[""]"#,
            r#"["A-B"]"#,
            r#"["T", "T"]"#,
            r#"["T", {"name": "T", "command": ["m"]}]"#,
            r#"[{"name": "M"}]"#,
            r#"[{"name": "M", "command": []}]"#,
            r#"[{"name": "M", "command": "mint"}]"#,
            r#"[{"name": "M", "command": ["mint", ""]}]"#,
            r#"[{"command": ["mint"]}]"#,
            r#"[{"name": "M", "command": ["mint"], "fix": ""}]"#,
            r#"[{"name": "M", "command": ["mint"], "shell": true}]"#,
            r#"[1]"#,
        ] {
            let e =
                read_text(&format!(r#"{{"image": "i", "setup_secrets": {secrets}}}"#)).unwrap_err();
            assert!(
                e.message.contains("setup_secrets must list secrets"),
                "{secrets}: {}",
                e.message
            );
        }
    }

    #[test]
    fn a_store_needs_lockfiles_and_defaults_keep_to_2() {
        assert_eq!(read_text(r#"{"image": "i"}"#).unwrap().store, None);
        let env = read_text(r#"{"image": "i", "store": {"lockfiles": ["**/go.sum"]}}"#).unwrap();
        assert_eq!(
            env.store,
            Some(StoreRecipe {
                setup: None,
                lockfiles: vec!["**/go.sum".into()],
                keep: 2,
                invalidate: vec![],
                archive: vec![],
                prune: false,
            })
        );
        let env = read_text(
            r#"{"image": "i", "store": {"setup": "make deps", "lockfiles": ["a.lock"], "keep": 3,
                "invalidate": ["db/**"]}}"#,
        )
        .unwrap();
        let store = env.store.unwrap();
        assert_eq!(store.setup.as_deref(), Some("make deps"));
        assert_eq!(
            (store.keep, store.invalidate),
            (3, vec!["db/**".to_string()])
        );
        for store in [
            r#"{}"#,
            r#"{"lockfiles": []}"#,
            r#"{"lockfiles": "a.lock"}"#,
            r#"{"lockfiles": [""]}"#,
            r#"{"lockfiles": ["a"], "keep": 0}"#,
            r#"{"lockfiles": ["a"], "keep": "2"}"#,
            r#"{"lockfiles": ["a"], "setup": ""}"#,
            r#"{"lockfiles": ["a"], "invalidate": [1]}"#,
            r#"{"lockfiles": ["a"], "volume": true}"#,
            r#"{"lockfiles": ["a"], "archive": ["/abs"]}"#,
            r#"{"lockfiles": ["a"], "archive": ["head/../x"]}"#,
            r#"{"lockfiles": ["a"], "archive": ["head"]}"#,
            r#"{"lockfiles": ["a"], "archive": ["head/.git"]}"#,
            r#""a""#,
        ] {
            let e = read_text(&format!(r#"{{"image": "i", "store": {store}}}"#)).unwrap_err();
            assert!(
                e.message.contains("store must be"),
                "{store}: {}",
                e.message
            );
        }
    }

    #[test]
    fn review_resources_default_to_16_cpus_and_32_gib_or_the_larger_resources() {
        let env = read_text(r#"{"image": "i"}"#).unwrap();
        assert_eq!(env.review_resources, default_review_resources());
        let env =
            read_text(r#"{"image": "i", "resources": {"cpu": "32", "memory": "64Gi"}}"#).unwrap();
        assert_eq!(
            (
                env.review_resources.cpu.as_str(),
                env.review_resources.memory.as_str()
            ),
            ("32", "64Gi")
        );
        let env = read_text(r#"{"image": "i", "resources": {"cpu": "24000m", "memory": "8Gi"}}"#)
            .unwrap();
        assert_eq!(
            (
                env.review_resources.cpu.as_str(),
                env.review_resources.memory.as_str()
            ),
            ("24000m", "32Gi")
        );
        let env = read_text(
            r#"{"image": "i", "resources": {"cpu": "32", "memory": "64Gi"}, "review_resources": {"cpu": "4", "memory": "8Gi"}}"#,
        )
        .unwrap();
        assert_eq!(
            (
                env.review_resources.cpu.as_str(),
                env.review_resources.memory.as_str()
            ),
            ("4", "8Gi")
        );
    }

    #[test]
    fn resources_default_to_8_cpus_and_16_gib_and_take_the_files_own() {
        let env = read_text(r#"{"image": "i"}"#).unwrap();
        assert_eq!(
            env.resources,
            Resources {
                cpu: "8".into(),
                memory: "16Gi".into()
            }
        );
        let env =
            read_text(r#"{"image": "i", "resources": {"cpu": "2.5", "memory": "512Mi"}}"#).unwrap();
        assert_eq!(
            env.resources,
            Resources {
                cpu: "2.5".into(),
                memory: "512Mi".into()
            }
        );
        let env =
            read_text(r#"{"image": "i", "resources": {"cpu": "500m", "memory": "4G"}}"#).unwrap();
        assert_eq!(env.resources.cpu, "500m");
        for resources in [
            r#""8""#,
            r#"{"cpu": "8"}"#,
            r#"{"memory": "16Gi"}"#,
            r#"{"cpu": 8, "memory": "16Gi"}"#,
            r#"{"cpu": "eight", "memory": "16Gi"}"#,
            r#"{"cpu": "0", "memory": "16Gi"}"#,
            r#"{"cpu": "8", "memory": "16 GiB"}"#,
            r#"{"cpu": "8", "memory": "16Gi", "gpu": "1"}"#,
        ] {
            let e =
                read_text(&format!(r#"{{"image": "i", "resources": {resources}}}"#)).unwrap_err();
            assert!(
                e.message.contains(
                    r#"resources must be {"cpu": ..., "memory": ...}, Kubernetes quantities such as "8" and "16Gi""#
                ),
                "{resources}: {}",
                e.message
            );
        }
    }
}
