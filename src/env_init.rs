//! A repo's starter environment file (src/environment_file.rs), from the lockfiles on the default
//! branch of Whooper's clone of it, as eevee's environments/<owner>/<name>.json, which every product
//! on this Mac shares, never replacing one that is there. `whooper env init <owner/name>` writes it;
//! so does a review on a provider of a repo that has no environment file, while [review]
//! default_image names the image (ensure), which also clones the repo and adds its [repos] table
//! when it has none.
//!
//! The file itself is eevee-env's starter (eevee_env::starter): a setup step and a store for each
//! ecosystem whose lockfiles the default branch holds, leaving out lockfiles in skipped folders and
//! paths the file can't name. The image is [review] default_image, else eevee-env's placeholder for
//! the user to replace.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eevee_env::Tool;
use eevee_env::starter::{self, Starter};

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use eevee_os::spawn::Spawn;

/// Who a starter file's `generated` note says wrote it.
const WRITER: &str = "Whooper";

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
    let path = crate::environment_file::path_of(repo)?;
    if path.exists() {
        crate::fail!(
            "whooper: {} exists already; env init writes a new file only, so move it aside first to start over",
            path.display()
        )
    }
    let values = config::load()?.values;
    let image = config::default_image(&values);
    let files = default_branch_files(&clone)?;
    let made = starter::starter(
        &files,
        image.unwrap_or(starter::IMAGE_PLACEHOLDER),
        repo,
        WRITER,
    );
    if made.tools.is_empty() {
        crate::fail!(
            "whooper: found no lockfile Whooper's setup steps install from in {repo}'s default branch ({}), so there is nothing to start the file from",
            Tool::ALL
                .iter()
                .flat_map(|t| t.lockfiles().iter().copied())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
    write_new(&path, &made)?;
    println!("Wrote {}.", path.display());
    println!(
        "{}add any private registry's host to setup_network and its token to setup_secrets.",
        match image {
            Some(_) => "Check it, ",
            None =>
                "Name your review image in it (`image`, or [review] default_image for the next ones), ",
        },
    );
    Ok(())
}

/// What a review did for a repo that had no environment file (ensure).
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
        if self.table_added {
            note += &format!(
                ". Whooper added [repos.\"{}\"] to {}",
                self.repo,
                config::config_path().display()
            );
        }
        if let Some(clone) = &self.cloned {
            note += &format!(", and cloned the repo to {}", clone.display());
        }
        note + "."
    }
}

/// For a review of repo on a provider that has no environment file, while [review] default_image
/// names an image: writes the repo's starter file with that image to eevee's folder, unless a file is
/// there already, and adds the repo's table to the config when there is none, after making Whooper's
/// clone of the repo when it has none. A later review reads that file, so Whooper writes it once and
/// never over an edit. None when there was nothing to do: reviews run on this Mac, the config names no
/// default image, or the repo has a file, such as one another review of the repo wrote meanwhile.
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
    let _lock = crate::lock::folder(&clones)?;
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
    let path = crate::environment_file::path_of(repo)?;
    let wrote = !path.exists();
    if wrote {
        let files = default_branch_files(&clone)?;
        write_new(&path, &starter::starter(&files, image, repo, WRITER))?;
    }
    let table_added = config::add_repo_table(repo)?;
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
        .output_locked()?;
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

/// The files of the default branch the clone last fetched.
fn default_branch_files(clone: &Path) -> Result<Vec<String>> {
    starter::default_branch_files(&crate::stores::git(clone)).map_err(|why| {
        fsx::Exit::new(
            1,
            format!("whooper: couldn't list the default branch's files: {why}"),
        )
    })
}

/// Writes made at path, failing when a file is there.
fn write_new(path: &Path, made: &Starter) -> Result<()> {
    made.write_new(path)
        .map_err(|why| fsx::Exit::new(1, format!("whooper: {why}")))
}
