//! A repo's environment file, which `[repos."org/name"] environment` names (relative to Whooper's
//! config folder), and which says how a review of the repo on a provider makes its environments
//! (src/review/env_place.rs):
//!
//! ```json
//! {"image": "registry.example.com/core-review:1",
//!  "setup": "make deps", "setup_secrets": ["GITHUB_READ_TOKEN"],
//!  "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org"]},
//!  "start": "make db", "teardown": "make db-stop", "review_network": {"mode": "off"}}
//! ```
//!
//! `image` is a registry reference holding the agent's CLI, git, and perl. `setup` runs once a
//! review, in /workspace of a setup environment of its own, which alone holds `setup_secrets` and
//! reaches `setup_network`; `start` runs in /workspace before each agent step, in an environment
//! made from the setup's snapshot, which reaches the agent's service and `review_network`'s hosts,
//! and in each environment of the review's steps that run the PR's code (test-gaps, mutation,
//! examples); `teardown` runs in /workspace of each environment Whooper deletes itself, the setup's and
//! the steps', just before it does, as a repo's teardown script does on this Mac. Only `image` is
//! required; a network left out is `off`. A review environment's network is
//! always an allowlist (eevee keeps an agent to its service's hosts plus a list), so
//! `review_network` can't be `open`.

use std::path::{Path, PathBuf};

use eevee_sandbox::types::Network;
use serde_json::Value;

use crate::fsx::{Exit, Result};

/// The keys an environment file may hold.
const KEYS: [&str; 7] = [
    "image",
    "setup",
    "setup_secrets",
    "setup_network",
    "start",
    "teardown",
    "review_network",
];

#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub image: String,
    pub setup: Option<String>,
    pub setup_secrets: Vec<String>,
    pub setup_network: Network,
    pub start: Option<String>,
    pub teardown: Option<String>,
    /// The hosts review environments reach besides the agent's service.
    pub review_hosts: Vec<String>,
}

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
    let setup_secrets = match object.get("setup_secrets") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(names)) => names
            .iter()
            .map(|n| match n.as_str() {
                Some(name) if !name.is_empty() => Ok(name.to_string()),
                _ => Err(bad("setup_secrets must list secrets' names".into())),
            })
            .collect::<Result<_>>()?,
        Some(_) => return Err(bad("setup_secrets must list secrets' names".into())),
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
    Ok(EnvironmentFile {
        path: path.to_path_buf(),
        image,
        setup: text_of("setup")?,
        setup_secrets,
        setup_network: network("setup_network")?,
        start: text_of("start")?,
        teardown: text_of("teardown")?,
        review_hosts,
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
}
