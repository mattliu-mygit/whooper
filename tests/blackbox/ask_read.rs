//! Black-box tests of whooper ask-read as it runs in Whooper's own process, outside any agent: gh's
//! allowlisted reads of the config's repos, a PR's head fetched into the cache's clone and checked out
//! read-only, and git's read commands there. gh is a fake that records its arguments. An agent's
//! ask-read, which goes through its job's broker, is in agent_github.rs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::common::*;
use eevee_sandbox::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";

fn refused(w: &Whooper, args: &[&str], why: &str) {
    let mut all = vec!["ask-read"];
    all.extend(args);
    let out = w.run(&all);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
    assert!(err.contains(why), "{args:?}: {err}");
    assert!(out.stdout.is_empty(), "{args:?}");
}

#[test]
fn github_runs_ghs_reads_of_the_configs_repos_and_refuses_anything_that_could_write() {
    let w = Whooper::new();
    w.fake(
        "gh",
        r#"printf '%s\n' "$@" >> "${0%/*}/gh.log"; echo '{"title": "Change 12"}'"#,
    );
    let out = w.ok(&[
        "ask-read",
        "github",
        "repos/sample-org/plain-repo/pulls/12",
        "--jq",
        ".title",
        "-f",
        "per_page=5",
        "--paginate",
        "--include",
    ]);
    assert_eq!(out, "{\"title\": \"Change 12\"}\n");
    let log = || fs::read_to_string(w.fakes.join("gh.log")).unwrap_or_default();
    assert_eq!(
        log(),
        "api\n--method=GET\n--jq=.title\n--raw-field=per_page=5\n--paginate\n--include\n--\nrepos/sample-org/plain-repo/pulls/12\n"
    );
    fs::remove_file(w.fakes.join("gh.log")).unwrap();
    w.ok(&[
        "ask-read", "github", "pr", "view", "12", "-R", REPO, "--json", "title",
    ]);
    assert_eq!(
        log(),
        format!("pr\nview\n--json=title\n--repo={REPO}\n--\n12\n")
    );
    let before = log();
    for args in [
        &["github", "repos/o/r/issues/12/comments", "-X", "POST"][..],
        &[
            "github",
            "repos/sample-org/plain-repo/issues/12/comments",
            "-X",
            "POST",
        ],
        &[
            "github",
            "repos/sample-org/plain-repo/pulls/12",
            "--input",
            "body.json",
        ],
        &[
            "github",
            "repos/sample-org/plain-repo/pulls/12",
            "-H",
            "X-HTTP-Method-Override: DELETE",
        ],
    ] {
        refused(&w, args, "is not an option ask-read passes to gh api");
    }
    refused(
        &w,
        &["github", "graphql", "-f", "query=mutation { x }"],
        "is not a read Whooper makes for agents",
    );
    refused(
        &w,
        &["github", "api", "graphql", "-f", "query=mutation { x }"],
        "ask-read reads GitHub's REST API with GET only, and no GraphQL",
    );
    refused(
        &w,
        &["github", "https://example.com/steal"],
        "ask-read reads GitHub's REST API with GET only",
    );
    refused(
        &w,
        &["github", "repos/other-org/other-repo/pulls/1"],
        "other-org/other-repo is not a repo Whooper reviews",
    );
    refused(
        &w,
        &["github", "pr", "merge", "12", "-R", REPO],
        "gh pr merge is not a read Whooper makes for agents",
    );
    refused(&w, &["comment", "12"], "usage: whooper ask-read");
    assert_eq!(log(), before, "gh ran for a refused read");
}

#[test]
fn pr_fetches_a_prs_head_into_the_clone_and_git_reads_it_there() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "one\ntwo\n")]);
    let origin = w.root().join("origin");
    // GitHub keeps each PR's head as refs/pull/<n>/head.
    let head = w.git(&origin, &["rev-parse", "pr-12"]);
    w.git(&origin, &["update-ref", "refs/pull/12/head", &head]);
    w.git(&origin, &["branch", "-D", "pr-12"]);
    let tree = trees(&w).join(&head);
    assert_eq!(
        w.ok(&["ask-read", "pr", REPO, "12"]),
        format!("{head}\n{}\n", tree.display())
    );
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    assert_eq!(
        w.git(&clone, &["rev-parse", "refs/whooper/ask/pr-12"]),
        head
    );
    assert_eq!(
        w.ok(&["ask-read", "git", REPO, "show", &format!("{head}:a.txt")]),
        "one\ntwo\n"
    );
    assert_eq!(
        w.ok(&["ask-read", "git", REPO, "grep", "-n", "two", &head]),
        format!("{head}:a.txt:2:two\n")
    );
    // Options of their own, which start the names of --textconv and --ignore-revs-file.
    assert_eq!(
        w.ok(&[
            "ask-read", "git", REPO, "grep", "--text", "-n", "two", &head
        ]),
        format!("{head}:a.txt:2:two\n")
    );
    w.ok(&[
        "ask-read",
        "git",
        REPO,
        "blame",
        "--ignore-rev",
        &head,
        &head,
        "--",
        "a.txt",
    ]);
    let log = w.ok(&["ask-read", "git", REPO, "log", "--format=%s", &head]);
    assert_eq!(log, "the PR\nbase\n");
    // A git command's failure is its own, with its exit code.
    let out = w.run(&["ask-read", "git", REPO, "show", "nope"]);
    assert_eq!(out.status.code(), Some(128));
    refused(&w, &["pr", REPO, "12; rm -rf /"], "is not a PR number");
    refused(
        &w,
        &["pr", "other-org/other-repo", "3"],
        "Whooper has no clone of other-org/other-repo",
    );
    refused(
        &w,
        &["git", "../..", "log"],
        "Whooper has no clone of ../..",
    );
}

#[test]
fn git_refuses_commands_and_options_that_write_run_a_program_or_read_outside_the_clone() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "two\n")]);
    for sub in [
        "push",
        "commit",
        "fetch",
        "config",
        "update-ref",
        "gc",
        "checkout",
    ] {
        refused(
            &w,
            &["git", REPO, sub],
            "is not one of the read commands ask-read runs",
        );
    }
    let out = w.root().join("out.txt");
    let output = format!("--output={}", out.display());
    for args in [
        &["log", output.as_str()][..],
        &["diff", "--output", "x"],
        &["grep", "-O", "sh", "one"],
        &["grep", "-Osh", "one"],
        &["grep", "--open-files-in-pager=sh", "one"],
        &["grep", "-f", "/etc/passwd", "HEAD"],
        &["grep", "-nf", "/etc/passwd", "HEAD"],
        &["grep", "--file=/etc/passwd", "HEAD"],
        &["grep", "--no-index", "root", "/etc"],
        &["diff", "--no-index", "/etc/hosts", "/etc/passwd"],
        &["log", "-p", "--ext-diff"],
        &["show", "--textconv", "HEAD"],
        &["diff", "-O/etc/passwd"],
        &["blame", "--contents", "/etc/passwd", "a.txt"],
        // git takes a unique start of a long option's name for the whole name.
        &["grep", "--open-files=sh", "one"],
        &["grep", "--op", "one"],
        &["grep", "--no-ind", "root", "/etc"],
        &["grep", "--textc", "one"],
        &["grep", "--fil=/etc/passwd", "HEAD"],
        &["blame", "--conten=/etc/passwd", "a.txt"],
        &["blame", "--ignore-revs=/etc/passwd", "a.txt"],
        // Options it doesn't list, such as these, which read a file or run a program.
        &["blame", "-S", "/etc/hosts", "a.txt"],
        &["blame", "-nS/etc/hosts", "a.txt"],
        &["blame", "--ignore-revs-file", "/etc/passwd", "a.txt"],
        &["diff", "-pO/etc/passwd"],
        &["show", "-sO/etc/passwd", "HEAD"],
        &["log", "-pO/etc/passwd"],
        &["diff", "-U", "--output=x"],
        &["log", "-c", "core.pager=sh"],
        &["log", "--show-signature", "-1"],
        &["grep", "--untracked", "one"],
        // Nor shortened names, even of options it passes.
        &["log", "--onel"],
        &["grep", "--line-n", "one", "HEAD"],
        // With two paths, one outside the repository, git diff compares the files themselves.
        &["diff", "/etc/hosts", "a.txt"],
        &["diff", "--", "a.txt", "../../../../../../etc/hosts"],
    ] {
        let mut all = vec!["git", REPO];
        all.extend(args);
        refused(&w, &all, "so ask-read refuses it");
    }
    assert!(!out.exists());
    // A path outside the clone, alone or after a commit, which git looks for on disk, so its error
    // would say whether the file exists, as git show HEAD:/etc/hosts's "exists on disk, but not in
    // 'HEAD'" does.
    for args in [
        &["show", "HEAD:/etc/hosts"][..],
        &["show", "HEAD:a/../../../etc/hosts"],
        &["show", ":0:/etc/hosts"],
        &["show", ":a/../../x"],
        &["rev-parse", "/etc/hosts"],
        &["rev-parse", "../x"],
        &["rev-parse", "HEAD:/etc/hosts"],
        &["log", ":!/etc/hosts"],
        &["log", ":^/etc/hosts"],
        &["log", ":/../x"],
        &["log", "--oneline", "--", "a/../../x"],
        &["diff", "HEAD", "--", "/etc/hosts"],
        &["grep", "-n", "one", "HEAD:/etc/hosts"],
        &["grep", "-e", "one", "/etc/hosts"],
        &["grep", "one", "--", "../x"],
        &["ls-tree", "HEAD", "/etc"],
        &["blame", "HEAD", "--", "/etc/hosts"],
        &["merge-base", "HEAD", "HEAD:/etc/hosts"],
    ] {
        let mut all = vec!["git", REPO];
        all.extend(args);
        refused(&w, &all, "names a path outside the clone");
    }
    refused(
        &w,
        &["git", REPO, "log", "-nO/etc/passwd"],
        "git log -n takes a whole number, not O/etc/passwd",
    );
    refused(
        &w,
        &["git", REPO, "log", "--oneline=x"],
        "git log --oneline takes no value",
    );
    refused(
        &w,
        &["git", REPO, "grep", "-n", "-e"],
        "git grep -e needs a value",
    );
}

#[test]
fn git_passes_the_options_reviews_use() {
    let w = Whooper::new();
    let (_, base) = w.pull_request(
        &[("a.txt", "one\n--flag\n")],
        &[("a.txt", "one\ntwo\n--flag\n")],
    );
    let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
    let git = |args: &[&str]| {
        let mut all = vec!["ask-read", "git", REPO];
        all.extend(args);
        w.ok(&all)
    };
    assert_eq!(
        git(&["log", "--oneline", "-1", "--format=%s", &head]),
        "the PR\n"
    );
    assert_eq!(
        git(&["log", "-n", "1", "--format=%s", "--date=short", &head]),
        "the PR\n"
    );
    assert_eq!(
        git(&[
            "log",
            "-2",
            "--format=%s",
            "--no-merges",
            &head,
            "--",
            "a.txt"
        ]),
        "the PR\nbase\n"
    );
    assert_eq!(git(&["log", "--format=%s", "-Stwo", &head]), "the PR\n");
    assert_eq!(
        git(&[
            "log",
            "--format=%s",
            "-G",
            "t.o",
            "--since",
            "2000-01-01",
            &head
        ]),
        "the PR\n"
    );
    assert!(git(&["log", "-L1,2:a.txt", "--format=%s", &head]).starts_with("the PR\n"));
    assert_eq!(
        git(&["diff", "--stat=60", "--name-only", &base, &head]),
        "a.txt\n"
    );
    assert!(
        git(&[
            "diff",
            "-U1",
            "--word-diff",
            "--no-ext-diff",
            "--no-textconv",
            &base,
            &head,
            "--",
            "a.txt"
        ])
        .contains("{+two+}")
    );
    assert!(git(&["show", "--stat", "--format=%s", &head]).starts_with("the PR\n"));
    assert_eq!(
        git(&["show", &format!("{head}:a.txt")]),
        "one\ntwo\n--flag\n"
    );
    assert_eq!(
        git(&["show", &format!("{head}:./a.txt")]),
        "one\ntwo\n--flag\n"
    );
    // :/<text> is the newest commit whose message matches text.
    assert_eq!(git(&["log", "-1", "--format=%s", ":/base"]), "base\n");
    // grep's first argument is its pattern, which may look like a path.
    assert_eq!(
        git(&["grep", "-c", "..", &head]),
        format!("{head}:a.txt:3\n")
    );
    assert_eq!(
        git(&[
            "grep", "-n", "-i", "-e", "TWO", "-e", "--flag", &head, "--", "a.txt"
        ]),
        format!("{head}:a.txt:2:two\n{head}:a.txt:3:--flag\n")
    );
    assert_eq!(
        git(&["grep", "-nA1", "-m1", "-E", "tw.", &head]),
        format!("{head}:a.txt:2:two\n{head}:a.txt-3---flag\n")
    );
    assert_eq!(
        git(&["grep", "-c", "-w", "one", &head]),
        format!("{head}:a.txt:1\n")
    );
    assert_eq!(
        git(&["blame", "-s", "-nL", "2,2", &head, "--", "a.txt"])
            .split_whitespace()
            .nth(1),
        Some("2")
    );
    assert_eq!(git(&["ls-tree", "-r", "--name-only", &head]), "a.txt\n");
    assert_eq!(git(&["merge-base", "--is-ancestor", &base, &head]), "");
    assert_eq!(
        git(&["rev-parse", "--short=12", &head]),
        format!("{}\n", &head[..12])
    );
}

#[test]
fn a_git_read_whose_caller_is_gone_stops_and_frees_the_clone() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "two\n")]);
    // git log -S, as through the blob-less clone's history, which fetches each old file one at a time,
    // runs far longer than the test; every other git command is the real one.
    let real = String::from_utf8(
        std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output_locked()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let started = w.root().join("git-log-started");
    w.fake(
        "git",
        &format!(
            r#"case " $* " in *" -S"*) echo $$ > '{}.tmp'; mv '{0}.tmp' '{0}'; exec sleep 120;; esac; exec '{}' "$@""#,
            started.display(),
            real.trim()
        ),
    );
    // An agent's shell gave up waiting for the read once it ran, and ended, as Devin's does when the
    // agent ends, leaving the read with no caller and no one to read its output.
    let template = w.command(&[]);
    let mut shell = std::process::Command::new("/bin/sh");
    for (key, value) in template.get_envs() {
        match value {
            Some(value) => shell.env(key, value),
            None => shell.env_remove(key),
        };
    }
    let out = shell
        .args([
            "-c",
            r#""$0" ask-read git "$1" log --all --oneline -S needle > /dev/null 2>&1 &
            n=0; while [ ! -e "$2" ] && [ $n -lt 6000 ]; do sleep 0.05; n=$((n + 1)); done; echo $!"#,
            env!("CARGO_BIN_EXE_whooper"),
            REPO,
            &started.display().to_string(),
        ])
        .output_locked()
        .unwrap();
    let read: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    let git: i32 = fs::read_to_string(&started)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(ends_within(git, 30), "the git log -S still runs");
    assert!(ends_within(read, 30), "the ask-read still runs");
    // The clone's lock is free again: the next read runs.
    assert_eq!(
        w.ok(&["ask-read", "git", REPO, "log", "--format=%s", "-1", "main"]),
        "base\n"
    );
}

fn trees(w: &Whooper) -> PathBuf {
    w.root()
        .join("cache/whooper/ask-trees/sample-org-plain-repo")
}

/// Sets path's modification time, which marks when an ask checkout was last used, without write
/// permission, as its owner may.
fn last_used(path: &Path, when: SystemTime) {
    fs::File::open(path).unwrap().set_modified(when).unwrap();
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Each file's and folder's mode under path, path included, that has a write bit.
fn writable(path: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    if fs::metadata(path).unwrap().permissions().mode() & 0o222 != 0 {
        found.push(path.to_path_buf());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            found.extend(writable(&entry.unwrap().path()));
        }
    }
    found
}

#[test]
fn pr_checks_a_head_out_read_only_once_per_commit_and_leaves_the_clone_as_it_was() {
    let w = Whooper::new();
    w.pull_request(
        &[("a.txt", "one\n"), ("src/b.txt", "b\n")],
        &[("a.txt", "one\ntwo\n"), ("src/b.txt", "b\n")],
    );
    let origin = w.root().join("origin");
    let head = w.git(&origin, &["rev-parse", "pr-12"]);
    w.git(&origin, &["update-ref", "refs/pull/12/head", &head]);
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let worktrees = w.git(&clone, &["worktree", "list", "--porcelain"]);
    let tree = trees(&w).join(&head);
    assert_eq!(
        w.ok(&["ask-read", "pr", REPO, "12"]),
        format!("{head}\n{}\n", tree.display())
    );
    // Every file at the head, without .git, and nothing in the folder can be written.
    assert_eq!(
        fs::read_to_string(tree.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    assert_eq!(fs::read_to_string(tree.join("src/b.txt")).unwrap(), "b\n");
    assert!(!tree.join(".git").exists());
    assert_eq!(writable(&tree), Vec::<PathBuf>::new());
    assert!(as_root() || fs::write(tree.join("new.txt"), "x").is_err());
    // The clone's worktrees and index stay as they were, and no partial checkout is left.
    assert_eq!(
        w.git(&clone, &["worktree", "list", "--porcelain"]),
        worktrees
    );
    assert!(!clone.join(".git/index").exists());
    assert_eq!(fs::read_dir(trees(&w)).unwrap().count(), 1);
    // A second read of the same head reuses the checkout and marks it used now.
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    last_used(&tree, hour_ago);
    let inode = |p: &Path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(p).unwrap());
    let before = inode(&tree.join("a.txt"));
    assert_eq!(
        w.ok(&["ask-read", "pr", REPO, "12"]),
        format!("{head}\n{}\n", tree.display())
    );
    assert_eq!(inode(&tree.join("a.txt")), before);
    assert!(modified(&tree) > hour_ago + Duration::from_secs(60));
}

#[test]
fn clean_deletes_the_ask_checkouts_not_used_in_the_last_hour_only_with_yes() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "two\n")]);
    let origin = w.root().join("origin");
    let head = w.git(&origin, &["rev-parse", "pr-12"]);
    let base = w.git(&origin, &["rev-parse", "main"]);
    w.git(&origin, &["update-ref", "refs/pull/12/head", &head]);
    w.git(&origin, &["update-ref", "refs/pull/11/head", &base]);
    w.ok(&["ask-read", "pr", REPO, "12"]);
    w.ok(&["ask-read", "pr", REPO, "11"]);
    let (fresh, old) = (trees(&w).join(&head), trees(&w).join(&base));
    // A checkout a kill cut off, read-only like the rest.
    let cut = trees(&w).join(format!(".{base}.99999"));
    fs::create_dir_all(cut.join("src")).unwrap();
    fs::write(cut.join("src/x.txt"), "x").unwrap();
    for path in [cut.join("src"), cut.clone()] {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let two_hours_ago = SystemTime::now() - Duration::from_secs(2 * 3600);
    last_used(&old, two_hours_ago);
    last_used(&cut, two_hours_ago);
    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains("ask-trees, read-only checkouts of the commits asks read, which a new one trims to 5.0 GB; whooper clean --yes deletes those not used in the last hour"),
        "{listed}"
    );
    assert!(old.is_dir() && cut.is_dir());
    let removed = w.ok(&["clean", "--yes"]);
    assert!(
        removed.contains("; deleted those not used in the last hour"),
        "{removed}"
    );
    assert!(!old.exists() && !cut.exists());
    assert_eq!(fs::read_to_string(fresh.join("a.txt")).unwrap(), "two\n");
}

#[test]
fn git_reads_run_while_another_read_holds_the_clone_and_fetch_the_files_it_lacks_at_once() {
    let w = Whooper::new();
    let origin = w.root().join("origin");
    fs::create_dir_all(&origin).unwrap();
    w.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
    w.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    w.git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    for i in 0..8 {
        fs::write(origin.join(format!("f{i}.txt")), format!("file {i}\n")).unwrap();
    }
    fs::write(origin.join("slow.txt"), "slow\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "files"]);
    let head = w.git(&origin, &["rev-parse", "HEAD"]);
    // The cache's clone holds no file content, so each read below fetches its file from the origin.
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    w.git(
        &w.root(),
        &[
            "clone",
            "--quiet",
            "--filter=blob:none",
            "--no-checkout",
            &format!("file://{}", origin.display()),
            clone.to_str().unwrap(),
        ],
    );
    // A git that holds the read of slow.txt until the test opens the gate.
    let real = std::env::var("PATH")
        .unwrap()
        .split(':')
        .map(|f| Path::new(f).join("git"))
        .find(|g| g.is_file() && !g.starts_with(&w.fakes))
        .expect("git is on PATH");
    let (waiting, gate) = (w.root().join("waiting"), w.root().join("gate"));
    w.fake(
        "git",
        &format!(
            "case \"$*\" in *slow.txt*) touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done;; esac\nexec '{}' \"$@\"",
            waiting.display(),
            gate.display(),
            real.display()
        ),
    );
    let read = |path: &str| {
        w.command(&["ask-read", "git", REPO, "show", &format!("{head}:{path}")])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn_locked()
            .unwrap()
    };
    let mut slow = read("slow.txt");
    wait_for("the read of slow.txt to hold the clone", || {
        waiting.exists()
    });
    let mut reads: Vec<_> = (0..8).map(|i| read(&format!("f{i}.txt"))).collect();
    for (i, child) in reads.iter_mut().enumerate() {
        assert_eq!(
            ends(child, 30),
            Some(0),
            "f{i}.txt waited for the read of slow.txt"
        );
    }
    for (i, child) in reads.into_iter().enumerate() {
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("file {i}\n"));
    }
    fs::write(&gate, "").unwrap();
    assert_eq!(ends(&mut slow, 30), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&slow.wait_with_output().unwrap().stdout),
        "slow\n"
    );
    w.git(&clone, &["fsck", "--connectivity-only", "--no-progress"]);
}
