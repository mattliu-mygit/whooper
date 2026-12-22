//! A repo's starter environment file (src/environment_file.rs), from the lockfiles on the default
//! branch of Whooper's clone of it, as <owner>-<name>-environment.json in Whooper's config folder,
//! never replacing one that is there. `whooper env init <owner/name>` writes it; so does a review on
//! a provider of a repo whose [repos] table names no environment file, or that has no table, while
//! [review] default_image names the image (ensure), which also clones the repo and adds the table.
//!
//! For each ecosystem whose lockfiles it finds (eevee-env's Tool::for_lockfile), the file gets a
//! setup step installing the projects a PR changes, its public registry hosts in setup_network
//! (Tool::hosts), and the store: lockfile globs of each name found (go.sum for Go), the steps'
//! caches and each JavaScript project's node_modules and Python project's .venv as archives, pruned.
//! Lockfiles under vendored or generated folders, and under test fixtures, test data, and examples
//! (sample), are left out.
//! The image is [review] default_image, else a placeholder the user replaces. Its `generated` key
//! says Whooper wrote it, and that a private registry's host and token are for the user to add
//! (eevee's README, "Setup secrets"), which no lockfile shows.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eevee_env::Tool;
use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};

/// The image a starter file names when the config's [review] default_image names none.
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

/// Whether a folder holds test fixtures, test data, or examples, whose lockfiles and virtualenvs
/// are samples rather than the repo's own projects, such as a skill's evals/fixtures/<case>/.venv: a
/// name with "fixture" in it (fixtures, __fixtures__, test-fixtures), or test-data, test_data,
/// example, examples, or samples, in any case.
fn sample(folder: &str) -> bool {
    let name = folder.to_ascii_lowercase();
    name.contains("fixture")
        || matches!(
            name.replace(['-', '_'], "").as_str(),
            "testdata" | "example" | "examples" | "sample" | "samples"
        )
}

/// whooper env init <owner/name>.
pub fn command(args: &[String]) -> Result<()> {
    let [action, repo] = args else {
        crate::fail!("usage: whooper env init <owner/name>")
    };
    if action != "init" {
        crate::fail!("usage: whooper env init <owner/name>")
    }
    check_name(repo)?;
    let clone = config::repo_clone(repo);
    if !clone.join(".git").is_dir() {
        crate::fail!(
            "whooper: Whooper has no clone of {repo} at {} yet; make one as README.md's Set it up says",
            clone.display()
        )
    }
    let (path, name) = file_path(repo);
    if path.exists() {
        crate::fail!(
            "whooper: {} exists already; env init writes a new file only, so move it aside first to start over",
            path.display()
        )
    }
    let values = config::load()?.values;
    let image = config::default_image(&values);
    let files = default_branch_files(&clone)?;
    let file = starter(&files, image.unwrap_or(IMAGE), repo);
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
    write_new(&path, &file)?;
    println!("Wrote {}.", path.display());
    println!(
        "{}add any private registry's host to setup_network and its token to setup_secrets, then add to {}:",
        match image {
            Some(_) => "Check it, ",
            None =>
                "Name your review image in it (`image`, or [review] default_image for the next ones), ",
        },
        config::config_path().display()
    );
    println!("\n[repos.\"{repo}\"]\nenvironment = \"{name}\"");
    Ok(())
}

/// What a review did for a repo whose [repos] table named no environment file (ensure).
#[derive(Debug)]
pub struct Generated {
    pub repo: String,
    /// The environment file.
    pub path: PathBuf,
    /// Whether Whooper wrote the file, rather than finding one there, which it names as it is.
    pub wrote: bool,
    /// The clone Whooper made of the repo, which had none.
    pub cloned: Option<PathBuf>,
    /// Whether Whooper added the repo's [repos] table, rather than the key to the table there.
    pub table_added: bool,
}

impl Generated {
    /// What the review's log and the page say of it.
    pub fn note(&self) -> String {
        let mut note = match self.wrote {
            true => format!(
                "Generated an environment for {}: check it, {}",
                self.repo,
                self.path.display()
            ),
            false => format!(
                "Named the environment file already at {} for {}: check it",
                self.path.display(),
                self.repo
            ),
        };
        let table = format!("[repos.\"{}\"]", self.repo);
        note += &match self.table_added {
            true => format!(
                ". Whooper added {table} to {} to name it",
                config::config_path().display()
            ),
            false => format!(". Whooper named it in {table} environment"),
        };
        if let Some(clone) = &self.cloned {
            note += &format!(", and cloned the repo to {}", clone.display());
        }
        note + "."
    }
}

/// For a review of repo on a provider whose [repos] table names no environment file, or that has no
/// table, while [review] default_image names an image: writes the repo's starter file with that image,
/// unless a file is there already, and names it in the repo's table in the config, adding the table
/// when there is none, after making Whooper's clone of the repo when it has none. A later review reads
/// what the table names, so Whooper writes the file once and never over an edit. None when there was
/// nothing to do: reviews run on this Mac, the config names no default image, or the table names a
/// file, such as one another review of the repo wrote meanwhile.
pub fn ensure(whooper: &Whooper, repo: &str) -> Result<Option<Generated>> {
    let named = |w: &Whooper| w.repo(repo).is_ok_and(|r| r.environment.is_some());
    let Some(image) = config::default_image(&whooper.values) else {
        return Ok(None);
    };
    if named(whooper) || config::provider_for("review")?.is_none() {
        return Ok(None);
    }
    check_name(repo)?;
    // Reviews a round runs at once may be of the same new repo: one writes, and the others read
    // what it wrote. The clones' folder is where a clone of the repo would go.
    let clones = config::repos_dir();
    std::fs::create_dir_all(&clones)?;
    let _lock = fsx::folder_lock(&clones)?;
    if named(&Whooper::load()?) {
        return Ok(None);
    }
    let clone = config::repo_clone(repo);
    let cloned = match clone.join(".git").is_dir() {
        true => None,
        false => {
            make_clone(repo, &clone)?;
            Some(clone.clone())
        }
    };
    let (path, name) = file_path(repo);
    let wrote = !path.exists();
    if wrote {
        let files = default_branch_files(&clone)?;
        write_new(&path, &starter(&files, image, repo))?;
    }
    let table_added = config::name_environment(repo, &name)?;
    Ok(Some(Generated {
        repo: repo.to_string(),
        path,
        wrote,
        cloned,
        table_added,
    }))
}

/// Refuses a name that isn't a repo's owner/name, which goes into a file's name and a URL.
fn check_name(repo: &str) -> Result<()> {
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
    Ok(())
}

/// A repo's environment file in the config's folder, and its name there.
fn file_path(repo: &str) -> (PathBuf, String) {
    let name = format!("{}-environment.json", repo.replace('/', "-"));
    let folder = config::config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    (folder.join(&name), name)
}

/// Whooper's partial clone of repo from GitHub, as README.md's Set it up makes one by hand, made
/// beside where it goes and moved there once whole.
fn make_clone(repo: &str, clone: &Path) -> Result<()> {
    let parent = clone.parent().unwrap_or(Path::new("."));
    let making = tempfile::Builder::new()
        .prefix(".cloning-")
        .tempdir_in(parent)?;
    let into = making.path().join("clone");
    let out = Command::new("git")
        .args(["clone", "--quiet", "--filter=blob:none", "--no-checkout"])
        .arg(format!("https://github.com/{repo}.git"))
        .arg(&into)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        crate::fail!(
            "whooper: couldn't clone {repo} from GitHub to {}: {}",
            clone.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }
    std::fs::rename(&into, clone)?;
    Ok(())
}

/// Writes file, which must be one Whooper reads, to path, failing when a file is there.
fn write_new(path: &Path, file: &Value) -> Result<()> {
    let text = fsx::pretty(file) + "\n";
    crate::environment_file::parse(&text)
        .map_err(|e| fsx::Exit::new(1, format!("whooper: the starter file isn't valid: {e}")))?;
    fs_create_new(path, &text)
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

/// The starter environment file, naming image, for repo, whose default branch holds files.
fn starter(files: &[String], image: &str, repo: &str) -> Value {
    let mut tools: BTreeSet<Tool> = BTreeSet::new();
    let mut lockfiles: BTreeSet<String> = BTreeSet::new();
    let mut archive: BTreeSet<String> = BTreeSet::new();
    for file in files {
        let (dir, name) = match file.rsplit_once('/') {
            Some((dir, name)) => (dir, name),
            None => ("", file.as_str()),
        };
        if dir
            .split('/')
            .any(|part| SKIPPED.contains(&part) || sample(part))
        {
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
    let generated = json!({
        "note": format!("Whooper wrote this file for {repo} from the lockfiles on its default branch. Check its image, setup, hosts, and store, then delete this key: Whooper never writes the file again, and while the key is here a review whose setup fails says Whooper wrote it."),
        "private_registries": "Whooper can't tell whether the setup needs a private package registry. If it does, add the registry's host to setup_network's hosts and a setup secret for its token, such as \"setup_secrets\": [{\"name\": \"NPM_TOKEN\", \"from\": \"keychain\", \"service\": \"<service>\", \"account\": \"<account>\"}], and name it in the step that installs from it, as {\"uses\": \"npm\", \"token\": \"NPM_TOKEN\"}; eevee's README, \"Setup secrets\", has recipes.",
    });
    if tools.is_empty() {
        return json!({
            "generated": generated,
            "image": image,
            "review_network": {"mode": "off"},
        });
    }
    let steps: Vec<Value> = tools.iter().map(|t| json!({"uses": t.name()})).collect();
    let hosts: BTreeSet<&str> = tools
        .iter()
        .flat_map(|t| t.hosts().iter().copied())
        .collect();
    let mut archive: Vec<String> = archive.into_iter().collect();
    archive.insert(0, ".cache".into());
    json!({
        "generated": generated,
        "image": image,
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
        let file = starter(
            &files(&[
                "go.mod",
                "go.sum",
                "web/bun.lock",
                "web/package.json",
                "tools/py/uv.lock",
                "vendor/x/package-lock.json",
                "web/node_modules/y/yarn.lock",
                "skills/review/evals/fixtures/case-1/uv.lock",
                "web/__fixtures__/app/package-lock.json",
                "pkg/test-data/go.sum",
                "examples/demo/Cargo.lock",
                "docs/Sample/pnpm-lock.yaml",
                "README.md",
            ]),
            "registry.example.com/tools:2",
            "example-org/widgets",
        );
        assert_eq!(file["image"], "registry.example.com/tools:2");
        assert!(
            file["generated"]["note"]
                .as_str()
                .unwrap()
                .starts_with("Whooper wrote this file for example-org/widgets"),
            "{file}"
        );
        assert!(
            file["generated"]["private_registries"]
                .as_str()
                .unwrap()
                .contains("setup_secrets"),
            "{file}"
        );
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
        let (_, generated) = crate::environment_file::parse(&fsx::pretty(&file)).unwrap();
        assert!(generated);
    }

    #[test]
    fn a_repo_with_no_lockfile_gets_no_setup() {
        let file = starter(&files(&["README.md", "vendor/go.mod"]), "i", "o/r");
        assert!(file["setup"].is_null());
        // A review still reads it, with no setup.
        crate::environment_file::parse(&fsx::pretty(&file)).unwrap();
    }
}
