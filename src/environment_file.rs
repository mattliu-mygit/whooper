//! A repo's environment file, which `[repos."org/name"] environment` names (relative to Whooper's
//! config folder), and which says how a review of the repo on a provider makes its environments
//! (src/review/env_place.rs). eevee-env reads and checks it (README's "Environment files" says what
//! each key means), under Whooper's names for the work environments' keys:
//!
//! ```json
//! {"image": "registry.example.com/core-review:1",
//!  "setup": {"steps": [{"uses": "go"}, {"uses": "bun", "token": "REGISTRY_TOKEN"}, {"run": "make db"}]},
//!  "setup_secrets": ["GITHUB_READ_TOKEN",
//!                    {"name": "REGISTRY_TOKEN", "from": "command", "command": ["mint-token", "--ttl", "3600"],
//!                     "fix": "sign in with mint-token login"}],
//!  "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org", "registry.npmjs.org"]},
//!  "start": "make db-start", "teardown": "make db-stop", "review_network": {"mode": "off"},
//!  "resources": {"cpu": "8", "memory": "16Gi"},
//!  "store": {"lockfiles": ["package-lock.json", "services/*/go.sum"], "keep": 2,
//!            "invalidate": ["db/migrations/**"]}}
//! ```
//!
//! `review_network` is eevee-env's work network: the hosts a review's environments reach besides the
//! agent's service, an allowlist, never `open`; `review_resources` the CPUs and memory of the review's
//! sandbox, which the agent and the steps that run the PR's code share. A store may archive any plain
//! folder under /workspace but the head's checkout, its `.git`, and Whooper's own folders, which a
//! review's checkouts need left alone.

use std::path::{Path, PathBuf};

use crate::fsx::{Exit, Result};

pub use eevee_env::file::default_resources;

/// Whooper's names for the keys that differ between products, and the folders a store may archive.
pub const FORMAT: eevee_env::Format = eevee_env::Format {
    work_network: "review_network",
    work_resources: "review_resources",
    archive_allowed,
};

/// Whether a store may keep folder, under /workspace, as an archive: never the head's checkout or its
/// repository, which a review checks out over, nor Whooper's own folders.
fn archive_allowed(folder: &str) -> bool {
    folder != "head"
        && folder != "head/.git"
        && !folder.starts_with("head/.git/")
        && !folder.starts_with(".whooper")
}

/// An environment file, read, and where it was read from, which messages about it name.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub file: eevee_env::EnvironmentFile,
}

/// Reads the environment file at path, refusing one that isn't as eevee-env says.
pub fn read(path: &Path) -> Result<EnvironmentFile> {
    let file = eevee_env::EnvironmentFile::read(path, &FORMAT)
        .map_err(|e| Exit::new(1, format!("whooper: {e}")))?;
    Ok(EnvironmentFile {
        path: path.to_path_buf(),
        file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> Result<EnvironmentFile> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("environment.json");
        std::fs::write(&path, text).unwrap();
        read(&path)
    }

    #[test]
    fn whoopers_files_name_the_review_keys_and_refuse_the_generic_ones() {
        let env = read_text(
            r#"{"image": "i", "review_network": {"mode": "allow", "hosts": ["pypi.org"]},
                "review_resources": {"cpu": "4", "memory": "8Gi"}}"#,
        )
        .unwrap();
        assert_eq!(env.file.work_hosts, ["pypi.org"]);
        assert_eq!(env.file.work_resources.cpu, "4");
        let e = read_text(r#"{"image": "i", "work_network": {"mode": "off"}}"#).unwrap_err();
        assert!(e.message.starts_with("whooper: "), "{}", e.message);
        assert!(e.message.contains("holds work_network"), "{}", e.message);
        let e = read_text(r#"{"image": "i", "review_network": {"mode": "open"}}"#).unwrap_err();
        assert!(
            e.message.contains("review_network can't be open"),
            "{}",
            e.message
        );
    }

    #[test]
    fn a_store_archives_neither_the_heads_repository_nor_whoopers_folders() {
        for folder in ["head", "head/.git", "head/.git/objects", ".whooper-store"] {
            let e = read_text(&format!(
                r#"{{"image": "i", "store": {{"lockfiles": ["a"], "archive": ["{folder}"]}}}}"#
            ))
            .unwrap_err();
            assert!(
                e.message.contains("store must be"),
                "{folder}: {}",
                e.message
            );
        }
        let env = read_text(
            r#"{"image": "i", "store": {"lockfiles": ["a"], "archive": [".cache", "head/app/node_modules"]}}"#,
        )
        .unwrap();
        assert_eq!(
            env.file.store.unwrap().archive,
            [".cache", "head/app/node_modules"]
        );
    }
}
