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
//!
//! A file Whooper wrote (src/env_init.rs) holds one key of Whooper's own besides, `generated`, notes
//! saying so and what to check, which Whooper takes out before eevee-env reads the rest. Its failures
//! of setup name the file as one Whooper wrote until you delete the key.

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

/// The key of a file Whooper wrote that says so (src/env_init.rs).
pub const GENERATED: &str = "generated";

/// An environment file, read, and where it was read from, which messages about it name.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub file: eevee_env::EnvironmentFile,
    /// Whether it still holds GENERATED: Whooper wrote it, and nobody said they checked it.
    pub generated: bool,
}

/// Reads the environment file at path, refusing one that isn't as eevee-env says.
pub fn read(path: &Path) -> Result<EnvironmentFile> {
    let at = |why: String| Exit::new(1, format!("whooper: {}: {why}", path.display()));
    let text = std::fs::read_to_string(path).map_err(|e| at(format!("can't read it: {e}")))?;
    let (file, generated) = parse(&text).map_err(at)?;
    Ok(EnvironmentFile {
        path: path.to_path_buf(),
        file,
        generated,
    })
}

/// Reads an environment file's text, without GENERATED, and whether it held that key.
pub fn parse(text: &str) -> std::result::Result<(eevee_env::EnvironmentFile, bool), String> {
    let mut value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("it is not JSON: {e}"))?;
    let generated = value
        .as_object_mut()
        .and_then(|o| o.remove(GENERATED))
        .is_some();
    let file =
        eevee_env::EnvironmentFile::parse(&value.to_string(), &FORMAT).map_err(|e| e.message)?;
    Ok((file, generated))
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
    fn whoopers_generated_key_is_read_apart_from_eevee_envs() {
        let env = read_text(r#"{"image": "i", "generated": {"note": "check it"}}"#).unwrap();
        assert!(env.generated);
        assert_eq!(env.file.image, "i");
        assert!(!read_text(r#"{"image": "i"}"#).unwrap().generated);
        let e = read_text(r#"{"image": "i", "notes": 1}"#).unwrap_err();
        assert!(e.message.contains("holds notes"), "{}", e.message);
        assert!(e.message.contains("environment.json: "), "{}", e.message);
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
