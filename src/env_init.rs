//! whooper env init <owner/name>: writes a starter environment file for a repo (src/environment_file.rs)
//! from the lockfiles on the default branch of Whooper's clone of it, as <owner>-<name>-environment.json
//! in Whooper's config folder, refusing to replace one that is there.
//!
//! For each ecosystem whose lockfiles it finds (eevee-env's Tool::for_lockfile), the file gets a
//! setup step installing the projects a PR changes, its public registry hosts in setup_network
//! (Tool::hosts), and the store: lockfile globs of each name found (go.sum for Go), the steps'
//! caches and each JavaScript project's node_modules and Python project's .venv as archives, pruned.
//! The image is a placeholder, which the user names. A repo with a private registry adds its host
//! and a setup secret for its token by hand (eevee's README, "Setup secrets").

use std::collections::BTreeSet;
use std::path::Path;

use eevee_env::Tool;
use serde_json::{Value, json};

use crate::fsx::{self, Result};

/// The image a starter file names, until the user names theirs.
const IMAGE: &str = "registry.example.com/example-org/review-image:1";

/// The folders whose lockfiles belong to something vendored or generated, which eevee-env's steps
/// skip as well.
const SKIPPED: [&str; 6] = [
    ".git",
    "node_modules",
    ".venv",
    "target",
    "vendor",
    "testdata",
];

/// whooper env init <owner/name>.
pub fn command(args: &[String]) -> Result<()> {
    let [action, repo] = args else {
        crate::fail!("usage: whooper env init <owner/name>")
    };
    if action != "init" {
        crate::fail!("usage: whooper env init <owner/name>")
    }
    let valid = repo.split_once('/').is_some_and(|(owner, name)| {
        [owner, name].iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    });
    if !valid {
        crate::fail!("whooper: {repo} is not a repo's owner/name")
    }
    let clone = crate::config::repo_clone(repo);
    if !clone.join(".git").is_dir() {
        crate::fail!(
            "whooper: Whooper has no clone of {repo} at {} yet; its first review makes one",
            clone.display()
        )
    }
    let folder = crate::config::config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let name = format!("{}-environment.json", repo.replace('/', "-"));
    let path = folder.join(&name);
    if path.exists() {
        crate::fail!(
            "whooper: {} exists already; env init writes a new file only, so move it aside first to start over",
            path.display()
        )
    }
    let files = default_branch_files(&clone)?;
    let file = starter(&files);
    if file["setup"].is_null() {
        crate::fail!(
            "whooper: found no lockfile Whooper's setup steps install from in {repo}'s default branch ({}), so there is nothing to start the file from",
            Tool::ALL
                .iter()
                .flat_map(|t| t.lockfiles().iter().copied())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
    let text = fsx::pretty(&file) + "\n";
    // The file it writes must be one Whooper reads.
    eevee_env::EnvironmentFile::parse(&text, &crate::environment_file::FORMAT)
        .map_err(|e| fsx::Exit::new(1, format!("whooper: the starter file isn't valid: {e}")))?;
    fs_create_new(&path, &text)?;
    println!("Wrote {}.", path.display());
    println!(
        "Name your review image in it (`image`), add any private registry's host to setup_network and its token to setup_secrets, then add to {}:",
        crate::config::config_path().display()
    );
    println!("\n[repos.\"{repo}\"]\nenvironment = \"{name}\"");
    Ok(())
}

/// Writes text to path, failing when a file appeared there meanwhile.
fn fs_create_new(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            fsx::Exit::new(
                1,
                format!("whooper: couldn't write {}: {e}", path.display()),
            )
        })?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

/// The files of the default branch's newest commit the clone has (origin's HEAD, else its own).
fn default_branch_files(clone: &Path) -> Result<Vec<String>> {
    let git = crate::stores::git(clone);
    let listed = git
        .run(
            &[
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                "refs/remotes/origin/HEAD",
            ],
            None,
        )
        .or_else(|_| git.run(&["ls-tree", "-r", "-z", "--name-only", "HEAD"], None))
        .map_err(|why| {
            fsx::Exit::new(
                1,
                format!("whooper: couldn't list the default branch's files: {why}"),
            )
        })?;
    Ok(listed
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

/// The starter environment file for a repo whose default branch holds files.
fn starter(files: &[String]) -> Value {
    let mut tools: BTreeSet<Tool> = BTreeSet::new();
    let mut lockfiles: BTreeSet<String> = BTreeSet::new();
    let mut archive: BTreeSet<String> = BTreeSet::new();
    for file in files {
        let (dir, name) = match file.rsplit_once('/') {
            Some((dir, name)) => (dir, name),
            None => ("", file.as_str()),
        };
        if dir.split('/').any(|part| SKIPPED.contains(&part)) {
            continue;
        }
        let Some(tool) = Tool::for_lockfile(name) else {
            continue;
        };
        tools.insert(tool);
        // Go's lockfile is go.sum, beside the go.mod that marks the project.
        let lockfile = match tool {
            Tool::Go => "go.sum",
            _ => name,
        };
        lockfiles.insert(format!("**/{lockfile}"));
        let under = |folder: &str| match dir {
            "" => format!("head/{folder}"),
            dir => format!("head/{dir}/{folder}"),
        };
        match tool {
            Tool::Npm | Tool::Pnpm | Tool::Yarn | Tool::Bun => {
                archive.insert(under("node_modules"));
            }
            Tool::Uv | Tool::Pip => {
                archive.insert(under(".venv"));
            }
            Tool::Go | Tool::Cargo => {}
        }
    }
    if tools.is_empty() {
        return json!({"image": IMAGE});
    }
    let steps: Vec<Value> = tools.iter().map(|t| json!({"uses": t.name()})).collect();
    let hosts: BTreeSet<&str> = tools
        .iter()
        .flat_map(|t| t.hosts().iter().copied())
        .collect();
    let mut archive: Vec<String> = archive.into_iter().collect();
    archive.insert(0, ".cache".into());
    json!({
        "image": IMAGE,
        "setup": {"steps": steps},
        "setup_network": {"mode": "allow", "hosts": hosts},
        "review_network": {"mode": "off"},
        "store": {
            "lockfiles": lockfiles,
            "keep": 2,
            "archive": archive,
            "prune": true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn a_starter_file_installs_each_ecosystem_and_reaches_its_registries() {
        let file = starter(&files(&[
            "go.mod",
            "go.sum",
            "web/bun.lock",
            "web/package.json",
            "tools/py/uv.lock",
            "vendor/x/package-lock.json",
            "web/node_modules/y/yarn.lock",
            "README.md",
        ]));
        assert_eq!(
            file["setup"],
            json!({"steps": [{"uses": "bun"}, {"uses": "go"}, {"uses": "uv"}]})
        );
        assert_eq!(
            file["setup_network"]["hosts"],
            json!([
                "files.pythonhosted.org",
                "proxy.golang.org",
                "pypi.org",
                "registry.npmjs.org",
                "storage.googleapis.com",
                "sum.golang.org"
            ])
        );
        assert_eq!(
            file["store"]["lockfiles"],
            json!(["**/bun.lock", "**/go.sum", "**/uv.lock"])
        );
        assert_eq!(
            file["store"]["archive"],
            json!([".cache", "head/tools/py/.venv", "head/web/node_modules"])
        );
        // Whooper reads what it writes.
        let text = fsx::pretty(&file);
        eevee_env::EnvironmentFile::parse(&text, &crate::environment_file::FORMAT).unwrap();
    }

    #[test]
    fn a_repo_with_no_lockfile_gets_no_setup() {
        let file = starter(&files(&["README.md", "vendor/go.mod"]));
        assert!(file["setup"].is_null());
    }
}
