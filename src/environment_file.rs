//! A repo's environment file, which says how a review of the repo on a provider makes its
//! environments (src/review/env_place.rs). eevee keeps one per repo for every product on this Mac,
//! at environments/<owner>/<name>.json beside eevee's config (eevee-env's shared module), and
//! eevee-env reads and checks it (README's "Environment files" says what each key means):
//!
//! ```json
//! {"image": "registry.example.com/core-review:1",
//!  "setup": {"steps": [{"uses": "go"}, {"uses": "bun", "token": "REGISTRY_TOKEN"}, {"run": "make db"}]},
//!  "setup_secrets": ["GITHUB_READ_TOKEN",
//!                    {"name": "REGISTRY_TOKEN", "from": "command", "command": ["mint-token", "--ttl", "3600"],
//!                     "fix": "sign in with mint-token login"}],
//!  "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org", "registry.npmjs.org"]},
//!  "start": "make db-start", "teardown": "make db-stop", "work_network": {"mode": "off"},
//!  "resources": {"cpu": "8", "memory": "16Gi"},
//!  "store": {"lockfiles": ["package-lock.json", "services/*/go.sum"], "keep": 2,
//!            "invalidate": ["db/migrations/**"]}}
//! ```
//!
//! `work_network` is the hosts a review's environments reach besides the agent's service, an
//! allowlist, never `open`; `work_resources` the CPUs and memory of the review's sandbox, which the
//! agent and the steps that run the PR's code share. A store may archive any plain folder under
//! /workspace but the head's checkout, its `.git`, eevee's folders, and Whooper's own, which a
//! review's checkouts need left alone.
//!
//! Before eevee kept them, the file was the one `[repos."org/name"] environment` names, relative to
//! Whooper's config folder, under Whooper's names for those keys, `review_network` and
//! `review_resources`. For one release Whooper still reads such a file when eevee has none for the
//! repo (LEGACY_FORMAT), with a warning; `whooper store migrate` moves it (src/store_migrate.rs).
//!
//! A file Whooper wrote (src/env_init.rs) holds `generated`, notes saying so and what to check,
//! which eevee-env takes out before it reads the rest. Its failures of setup name the file as one
//! Whooper wrote until you delete the key.

use std::path::{Path, PathBuf};

use crate::fsx::{Exit, Result};

pub use eevee_env::file::default_resources;

/// eevee's names for the work environments' keys, with the folders a store may archive.
pub const FORMAT: eevee_env::Format = eevee_env::Format {
    work_network: "work_network",
    work_resources: "work_resources",
    archive_allowed,
};

/// Whooper's names for those keys in a file from before eevee kept them.
pub const LEGACY_FORMAT: eevee_env::Format = eevee_env::Format {
    work_network: "review_network",
    work_resources: "review_resources",
    archive_allowed,
};

/// Whether a store may keep folder, under /workspace, as an archive: never the head's checkout or
/// its repository, which a review checks out over, nor eevee's or Whooper's own folders.
fn archive_allowed(folder: &str) -> bool {
    eevee_env::stores::archive_allowed(folder) && !folder.starts_with(".whooper")
}

/// The folder of eevee's environment files: environments beside eevee's config.
pub fn folder() -> PathBuf {
    eevee_sandbox::config::Config::load()
        .ok()
        .and_then(|c| c.path().parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("~/.config/eevee"))
        .join("environments")
}

/// Where eevee keeps repo's environment file.
pub fn path_of(repo: &str) -> PathBuf {
    let (owner, name) = repo.split_once('/').unwrap_or(("", repo));
    folder().join(owner).join(format!("{name}.json"))
}

/// An environment file, read, and where it was read from, which messages about it name.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub file: eevee_env::EnvironmentFile,
    /// Whether it still holds `generated`: Whooper wrote it, and nobody said they checked it.
    pub generated: bool,
}

/// Reads the environment file at path, refusing one that isn't as eevee-env says: in eevee's names
/// when it is in eevee's folder, else in Whooper's old ones, saying once per process that it should
/// move.
pub fn read(path: &Path) -> Result<EnvironmentFile> {
    let legacy = !path.starts_with(folder());
    if legacy {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            eprintln!(
                "whooper: warning: {} is an environment file from before eevee kept them; run `whooper store migrate` to move it to {}",
                path.display(),
                folder().display()
            )
        });
    }
    let format = match legacy {
        true => &LEGACY_FORMAT,
        false => &FORMAT,
    };
    let environment = eevee_env::shared::read_environment(path, format)
        .map_err(|e| Exit::new(1, format!("whooper: {e}")))?;
    Ok(EnvironmentFile {
        path: path.to_path_buf(),
        file: environment.file,
        generated: environment.generated,
    })
}

/// Reads an environment file's text in eevee's names, without `generated`, and whether it held
/// that key.
pub fn parse(text: &str) -> std::result::Result<(eevee_env::EnvironmentFile, bool), String> {
    parse_as(text, &FORMAT)
}

/// parse, for a file in Whooper's old names.
pub fn parse_legacy(text: &str) -> std::result::Result<(eevee_env::EnvironmentFile, bool), String> {
    parse_as(text, &LEGACY_FORMAT)
}

fn parse_as(
    text: &str,
    format: &eevee_env::Format,
) -> std::result::Result<(eevee_env::EnvironmentFile, bool), String> {
    let mut value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("it is not JSON: {e}"))?;
    let generated = value
        .as_object_mut()
        .and_then(|o| o.remove("generated"))
        .is_some();
    let file =
        eevee_env::EnvironmentFile::parse(&value.to_string(), format).map_err(|e| e.message)?;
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
    fn a_file_from_before_eevee_kept_them_names_whoopers_keys_and_refuses_eevees() {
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
    fn a_file_in_eevees_folder_names_eevees_keys() {
        let (file, generated) = parse(
            r#"{"image": "i", "work_network": {"mode": "allow", "hosts": ["pypi.org"]}, "generated": {}}"#,
        )
        .unwrap();
        assert!(generated);
        assert_eq!(file.work_hosts, ["pypi.org"]);
        let e = parse(r#"{"image": "i", "review_network": {"mode": "off"}}"#).unwrap_err();
        assert!(e.contains("holds review_network"), "{e}");
        let e =
            parse(r#"{"image": "i", "store": {"lockfiles": ["a"], "archive": [".eevee-store"]}}"#)
                .unwrap_err();
        assert!(e.contains("store must be"), "{e}");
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
