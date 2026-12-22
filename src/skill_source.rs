//! Where a review's skills come from: a public skills repository at a pinned ref, which Whooper
//! fetches into $XDG_CACHE_HOME/whooper/skills (default ~/.cache), and [skills] local_dir, whose
//! skills win over same-named public ones and add the ones the repository lacks. Each review links
//! every skill it can load into <run>/skills, and its prompt has the agent read the skills there, so
//! Claude, Devin, and Codex read the same copies whatever skills each would find on its own.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::config::{config_path, table, xdg_dir};
use crate::fail;
use crate::fsx::{self, Object, Result};
use eevee_sandbox::spawn::Spawn;

/// The repository [skills] repo names when the config leaves it out.
pub const REPO: &str = "mattliu-mygit/skills";
/// The ref [skills] ref names when the config leaves it out. A tag is fetched once and never again,
/// since a released tag does not move.
pub const REF: &str = "v1";
/// run.json's key for where each skill in <run>/skills came from: "local", or the repository and
/// commit, such as "mattliu-mygit/skills@<sha>".
pub const RECORD: &str = "skill_sources";
/// The folder in a run that holds a link to each skill the review can load.
pub const FOLDER: &str = "skills";

/// The config's [skills]: the repository and ref to fetch, None for no repository, and the local
/// folder whose skills override the repository's.
struct Settings {
    repo: Option<String>,
    git_ref: String,
    local_dir: Option<PathBuf>,
}

fn text<'a>(values: &'a Object, key: &str) -> Option<&'a str> {
    table(values, "skills").get(key).and_then(Value::as_str)
}

/// A path from the config: ~/ for the home folder, and a relative path in the config's folder.
fn path(given: &str) -> PathBuf {
    match given.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => config_path().parent().unwrap_or(Path::new(".")).join(given),
    }
}

fn settings(values: &Object) -> Settings {
    Settings {
        repo: match text(values, "repo") {
            None => Some(REPO.into()),
            Some("") => None,
            Some(repo) => Some(repo.into()),
        },
        git_ref: text(values, "ref").unwrap_or(REF).into(),
        local_dir: text(values, "local_dir").map(path),
    }
}

/// Fails unless [skills] repo, ref, and local_dir are strings, ref and local_dir not empty, and a
/// config that turns the repository off with repo = "" names a local_dir.
pub fn check(values: &Object) -> Result<()> {
    let skills = table(values, "skills");
    let see = config_path().display().to_string();
    for key in ["repo", "ref", "local_dir"] {
        if skills.get(key).is_some_and(|v| !v.is_string()) {
            fail!("whooper: [skills] {key} takes a string; see {see}")
        }
    }
    if text(values, "ref") == Some("") {
        fail!(
            "whooper: [skills] ref takes a tag, branch, or commit of the skills repository; see {see}"
        )
    }
    if text(values, "local_dir") == Some("") {
        fail!("whooper: [skills] local_dir takes the path of a folder of skills; see {see}")
    }
    let s = settings(values);
    if s.repo.is_none() && s.local_dir.is_none() {
        fail!(
            "whooper: [skills] repo = \"\" turns the skills repository off, so [skills] local_dir must name a folder of skills; see {see}"
        )
    }
    Ok(())
}

/// The address git fetches repo from: a GitHub owner/name as its HTTPS address, anything else, such
/// as a file:// address or a path, as given.
fn url(repo: &str) -> String {
    if repo.contains(':') || repo.starts_with('/') {
        repo.into()
    } else {
        format!("https://github.com/{repo}.git")
    }
}

/// A name that is safe as one folder name: every character that is not a letter, digit, dot, or
/// dash becomes a dash.
fn folder_name(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    command
}

/// Runs command and returns its output, or its error output's last line.
fn run(command: &mut Command) -> std::result::Result<String, String> {
    let out = command.output_locked().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("git failed")
        .trim()
        .to_string())
}

/// What ref names on the remote, from git ls-remote's lines: a tag's commit (the peeled ^{} line of
/// an annotated tag), else a branch's, else None. A tag counts as fixed.
fn remote_commit(listing: &str, git_ref: &str) -> Option<(String, String, bool)> {
    let find = |name: &str| {
        listing.lines().find_map(|l| {
            let (sha, r) = l.split_once('\t')?;
            (r == name).then(|| sha.to_string())
        })
    };
    let tag = format!("refs/tags/{git_ref}");
    if let Some(sha) = find(&format!("{tag}^{{}}")).or_else(|| find(&tag)) {
        return Some((sha, tag, true));
    }
    let branch = format!("refs/heads/{git_ref}");
    find(&branch).map(|sha| (sha, branch, false))
}

fn is_commit(git_ref: &str) -> bool {
    git_ref.len() == 40 && git_ref.chars().all(|c| c.is_ascii_hexdigit())
}

/// The skills folder of repo at git_ref, and its commit. The repository's files at each commit sit in
/// the cache under <repo>/<commit>, written once. A tag or a commit found there is used without
/// fetching; a branch is looked up on every call, which costs one git ls-remote while it has not
/// moved. When the repository cannot be reached, the last copy fetched for git_ref is used, with a
/// warning on stderr.
fn fetch(repo: &str, git_ref: &str) -> Result<(PathBuf, String)> {
    let address = url(repo);
    let dir = xdg_dir("XDG_CACHE_HOME", ".cache")
        .join("skills")
        .join(folder_name(repo));
    fs::create_dir_all(dir.join("refs"))?;
    // Reviews run in parallel, and two may fetch the same ref at once.
    let _lock = fsx::folder_lock(&dir)?;
    let bare = dir.join("repo.git");
    if !bare.join("HEAD").exists()
        && let Err(e) = run(git(&dir).args(["init", "--bare", "-q", "repo.git"]))
    {
        fail!(
            "whooper: could not make the skills cache at {}: {e}",
            dir.display()
        )
    }
    let pinned = dir.join("refs").join(folder_name(git_ref));
    let last = fsx::read_text(&pinned).and_then(|t| {
        let mut words = t.split_whitespace();
        Some((words.next()?.to_string(), words.next() == Some("fixed")))
    });
    let tree = |sha: &str| dir.join(sha).join("skills");
    if let Some((sha, true)) = &last
        && tree(sha).is_dir()
    {
        return Ok((tree(sha), sha.clone()));
    }
    let found = run(git(&bare).args(["ls-remote", &address])).map(|listing| {
        remote_commit(&listing, git_ref).or_else(|| {
            is_commit(git_ref).then(|| (git_ref.to_string(), git_ref.to_string(), true))
        })
    });
    let outcome = match found {
        Ok(Some((sha, wanted, fixed))) => {
            fetch_commit(&dir, &bare, &address, &sha, &wanted).map(|sha| (sha, fixed))
        }
        Ok(None) => Err(format!("{repo} has no tag or branch named {git_ref}")),
        Err(e) => Err(e),
    };
    match outcome {
        Ok((sha, fixed)) => {
            let kind = if fixed { "fixed" } else { "moves" };
            fs::write(&pinned, format!("{sha} {kind}\n"))?;
            Ok((tree(&sha), sha))
        }
        Err(e) => match last.filter(|(sha, _)| tree(sha).is_dir()) {
            Some((sha, _)) => {
                eprintln!(
                    "whooper: could not fetch the skills from {repo} at {git_ref} ({e}); using the copy fetched before, at {sha}"
                );
                Ok((tree(&sha), sha))
            }
            None => fail!(
                "whooper: could not fetch the skills from {repo} at {git_ref}, and no copy was fetched before: {e}"
            ),
        },
    }
}

/// Fetches wanted, a ref or commit whose commit ls-remote gave as sha, unless the cache already has
/// that commit's files, and writes them to <dir>/<commit>. Returns the commit.
fn fetch_commit(
    dir: &Path,
    bare: &Path,
    address: &str,
    sha: &str,
    wanted: &str,
) -> std::result::Result<String, String> {
    if dir.join(sha).join("skills").is_dir() {
        return Ok(sha.into());
    }
    run(git(bare).args(["fetch", "-q", "--depth", "1", "--no-tags", address, wanted]))?;
    let commit = run(git(bare).args(["rev-parse", "FETCH_HEAD^{commit}"]))?
        .trim()
        .to_string();
    let target = dir.join(&commit);
    if target.join("skills").is_dir() {
        return Ok(commit);
    }
    // The files go to a temporary folder first, so a stop leaves no half-written commit folder.
    let temporary = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
    let mut archive = git(bare)
        .args(["archive", "--format=tar", &commit, "skills"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn_locked()
        .map_err(|e| e.to_string())?;
    let untar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(temporary.path())
        .stdin(archive.stdout.take().ok_or("git archive gave no output")?)
        .stderr(Stdio::null())
        .status_locked()
        .map_err(|e| e.to_string())?;
    let archived = archive.wait().map_err(|e| e.to_string())?;
    if !archived.success() || !untar.success() || !temporary.path().join("skills").is_dir() {
        return Err(format!("its commit {commit} has no skills/ folder"));
    }
    // The temporary folder becomes the commit's folder; dropping `temporary` then finds nothing to
    // delete.
    fs::rename(temporary.path(), &target).map_err(|e| e.to_string())?;
    Ok(commit)
}

/// The skill folders in folder, by name: each subfolder, or link to one, that holds a SKILL.md.
fn skills_in(folder: &Path) -> Vec<(String, PathBuf)> {
    fsx::entries(folder)
        .into_iter()
        .filter(|p| p.join("SKILL.md").is_file())
        .map(|p| (fsx::name_of(&p), p))
        .collect()
}

/// Links every skill a review can load into <run>/skills: the repository's at its ref, then
/// local_dir's, which replace same-named ones. Returns where each came from, for run.json.
fn link(values: &Object, run: &Path) -> Result<Object> {
    let s = settings(values);
    let mut chosen: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    if let Some(repo) = &s.repo {
        let (folder, sha) = fetch(repo, &s.git_ref)?;
        for (name, p) in skills_in(&folder) {
            chosen.insert(name, (p, format!("{repo}@{sha}")));
        }
    }
    if let Some(local) = &s.local_dir {
        for (name, p) in skills_in(local) {
            chosen.insert(name, (p, "local".into()));
        }
    }
    let dir = run.join(FOLDER);
    fs::create_dir_all(&dir)?;
    let mut sources = Object::new();
    for (name, (target, source)) in chosen {
        let at = dir.join(&name);
        // A rerun in the same run folder replaces the links its earlier attempt made.
        let _ = fs::remove_file(&at);
        std::os::unix::fs::symlink(&target, at)?;
        sources.insert(name, json!(source));
    }
    Ok(sources)
}

/// Links a review's skills into run (link) and fails unless every skill in needed is there. Returns
/// where each linked skill came from.
pub fn prepare(values: &Object, run: &Path, needed: &[String]) -> Result<Object> {
    let sources = link(values, run)?;
    let missing: Vec<&String> = needed
        .iter()
        .filter(|n| !sources.contains_key(*n))
        .collect();
    if !missing.is_empty() {
        // Where Whooper looked, such as "mattliu-mygit/skills at v1 or ~/.claude/skills".
        let s = settings(values);
        let mut places: Vec<String> = s
            .repo
            .iter()
            .map(|r| format!("{r} at {}", s.git_ref))
            .collect();
        places.extend(s.local_dir.iter().map(|d| d.display().to_string()));
        fail!(
            "whooper: the review loads {}, which {} does not have; add it there or change [review] skills; see {}",
            crate::skills::quoted(&missing.into_iter().cloned().collect::<Vec<_>>()),
            places.join(" or "),
            config_path().display()
        )
    }
    Ok(sources)
}

/// The folder of a review's skills, linking them first for a review from before Whooper linked them.
pub fn of_run(values: &Object, run: &Path) -> Result<PathBuf> {
    let dir = run.join(FOLDER);
    if !dir.is_dir() {
        link(values, run)?;
    }
    Ok(dir)
}

/// The folders the links in a run's skills folder point into, each once, which an agent that checks
/// a read's real path must be allowed to read.
pub fn roots(dir: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for entry in fsx::entries(dir) {
        if let Some(parent) = fs::read_link(&entry)
            .ok()
            .and_then(|t| t.parent().map(Path::to_path_buf))
            && !roots.contains(&parent)
        {
            roots.push(parent);
        }
    }
    roots
}

/// How a prompt says to load skills from dir: read each skill's SKILL.md there, not a same-named
/// skill the agent finds on its own, which may be another version.
pub fn reading(dir: &Path) -> String {
    format!(
        "Read each one's `SKILL.md` in `{}/<skill>/`, and the files it links to when a step needs them: these are the copies this review pins, so use them, not a same-named skill your agent lists on its own.",
        dir.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_wins_over_a_branch_and_an_annotated_tag_gives_its_commit() {
        let listing =
            "aaa\trefs/heads/v1\nbbb\trefs/tags/v1\nccc\trefs/tags/v1^{}\nddd\trefs/heads/main\n";
        assert_eq!(
            remote_commit(listing, "v1"),
            Some(("ccc".into(), "refs/tags/v1".into(), true))
        );
        assert_eq!(
            remote_commit(listing, "main"),
            Some(("ddd".into(), "refs/heads/main".into(), false))
        );
        assert_eq!(remote_commit(listing, "v2"), None);
    }

    #[test]
    fn a_github_name_becomes_its_https_address_and_other_addresses_stay() {
        assert_eq!(url("owner/skills"), "https://github.com/owner/skills.git");
        assert_eq!(url("file:///tmp/x"), "file:///tmp/x");
        assert_eq!(url("/tmp/x"), "/tmp/x");
        assert_eq!(url("git@github.com:o/s.git"), "git@github.com:o/s.git");
    }
}
