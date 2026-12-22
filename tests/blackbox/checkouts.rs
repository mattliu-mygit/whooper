//! Black-box tests of the checkout folders reviews check out in (src/checkouts.rs): reviews one after
//! another reuse one folder at the same paths, each finding it holding only its own commits; reviews
//! running at once each hold a folder of their own; the agent, the setup script, and the steps get the
//! folder's paths; a folder keeps its node_modules folders and nothing else a review made; and a folder
//! git cannot reuse, or one a review left hiding files, is checked out anew.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::parallel::{fake_prs, lines};
use eevee_sandbox::spawn::Spawn;

fn checkout_folder(w: &Whooper, n: usize) -> PathBuf {
    w.root()
        .join(format!("cache/whooper/checkouts/sample-org-plain-repo/{n}"))
}

fn review(w: &Whooper, item: &Path) -> PathBuf {
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

/// Lines of sh for a fake agent that notes in found any file an earlier review left in either worktree,
/// then changes a.txt and leaves an untracked and an ignored file in both.
const LEAVE_FILES: &str = "for t in \"$WHOOPER_HEAD\" \"$WHOOPER_BASE\"; do for f in probe.txt build.log; do [ -e \"$t/$f\" ] && echo \"$t/$f\" >> \"${0%/*}/found\"; done; echo x > \"$t/a.txt\"; echo p > \"$t/probe.txt\"; echo l > \"$t/build.log\"; done;";

#[test]
fn reviews_one_after_another_reuse_one_checkout_folder_and_find_only_their_own_commits_there() {
    let w = Whooper::new();
    let (item, merge_base) = w.pull_request(
        &[("a.txt", "1\n"), (".gitignore", "*.log\n")],
        &[("a.txt", "2\n")],
    );
    w.fake_claude(&format!(
        "{LEAVE_FILES} echo \"$PWD|$WHOOPER_HEAD|$WHOOPER_BASE\" >> \"${{0%/*}}/agent-calls\"; printf '%s\\n' \"$@\" > \"${{0%/*}}/agent-args\";"
    ));
    let folder = checkout_folder(&w, 0);
    let (head, base) = (folder.join("head"), folder.join("base"));

    let run = review(&w, &item);
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["worktrees"]["head"], head.to_str().unwrap());
    assert_eq!(ran["worktrees"]["base"], base.to_str().unwrap());
    assert!(!run.join("head").exists() && !run.join("base").exists());
    // The agent starts in the head's worktree, gets both paths, and may write in the merge base's.
    assert_eq!(
        lines(&w.fakes.join("agent-calls"))[0],
        format!("{}|{}|{}", head.display(), head.display(), base.display())
    );
    let args = fs::read_to_string(w.fakes.join("agent-args")).unwrap();
    assert!(
        args.contains(&format!(
            "\n--add-dir\n{}\n{}\n",
            run.display(),
            base.display()
        )),
        "{args}"
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!(
            "checked out in {}, the working directory.",
            head.display()
        )),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!(
            "- Merge base: {merge_base}, checked out in {}.",
            base.display()
        )),
        "{prompt}"
    );
    // The connections step read the head's worktree in the folder.
    assert!(run.join("connections.json").exists());
    // The review's end put both worktrees back as committed.
    for (tree, text) in [(&head, "2\n"), (&base, "1\n")] {
        assert_eq!(fs::read_to_string(tree.join("a.txt")).unwrap(), text);
        assert!(!tree.join("probe.txt").exists() && !tree.join("build.log").exists());
    }

    // A new commit on the PR: the next review checks it out at the same paths.
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "pr-12"]);
    fs::write(origin.join("a.txt"), "3\n").unwrap();
    w.git(&origin, &["commit", "--quiet", "-am", "more"]);
    let newer = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    let mut work = read_json(&item);
    work["head_sha"] = newer.clone().into();
    fs::write(&item, work.to_string()).unwrap();
    // As a review killed before its end leaves them, with its files in both worktrees.
    for tree in [&head, &base] {
        fs::write(tree.join("a.txt"), "x\n").unwrap();
        fs::write(tree.join("probe.txt"), "p\n").unwrap();
    }
    let second = review(&w, &item);
    assert_eq!(
        read_json(&second.join("run.json"))["worktrees"]["head"],
        head.to_str().unwrap()
    );
    assert!(
        !w.fakes.join("found").exists(),
        "{:?}",
        lines(&w.fakes.join("found"))
    );
    assert_eq!(w.git(&head, &["rev-parse", "HEAD"]), newer);
    assert_eq!(fs::read_to_string(head.join("a.txt")).unwrap(), "3\n");
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    assert_eq!(
        fs::read_dir(clone.join(".git/worktrees")).unwrap().count(),
        2
    );

    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains(
            "checkouts/sample-org-plain-repo, 1 checkout folder of the repo's head and merge base"
        ),
        "{listed}"
    );
}

/// A node_modules folder the repo commits, as a JavaScript GitHub Action does.
const ACTION: (&str, &str) = ("action/node_modules/dep/index.js", "module.exports = 1;\n");

/// A PR whose repo commits ACTION and has a setup script that installs its packages, so each review's
/// setup brings them up to date, and a first review whose agent leaves installs and a build as a
/// setup script's installs and a build leave them. Returns the Whooper, the PR's item, and the head
/// checkout's folder.
fn installed_review() -> (Whooper, PathBuf, PathBuf) {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n"), ACTION], &[("a.txt", "2\n"), ACTION]);
    script(&w.root().join("config/setup.sh"), "true");
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    w.fake_claude(
        "for f in node_modules/a/index.js web/node_modules/b/index.js dist/out.js; do mkdir -p \"$WHOOPER_HEAD/${f%/*}\"; echo x > \"$WHOOPER_HEAD/$f\"; done;",
    );
    review(&w, &item);
    let head = checkout_folder(&w, 0).join("head");
    (w, item, head)
}

#[test]
fn a_checkout_folder_keeps_its_node_modules_folders_and_drops_every_other_file_a_review_made() {
    let (w, item, head) = installed_review();
    assert!(head.join("node_modules/a/index.js").exists());
    assert!(head.join("web/node_modules/b/index.js").exists());
    assert!(!head.join("dist").exists());
    // The next review takes the folder with the installs still there.
    w.fake_claude("ls \"$WHOOPER_HEAD/node_modules/a\" > \"${0%/*}/installed\";");
    review(&w, &item);
    assert_eq!(
        fs::read_to_string(w.fakes.join("installed")).unwrap(),
        "index.js\n"
    );
    assert!(checkout_folder(&w, 0).join("last-used").is_file());
}

#[test]
fn a_checkout_folder_drops_packages_installed_over_a_day_ago_but_not_the_ones_the_repo_commits() {
    // As an install can drift from the lockfile meanwhile.
    let (w, item, head) = installed_review();
    for folder in ["node_modules", "web/node_modules", "action/node_modules"] {
        let out = std::process::Command::new("touch")
            .args(["-t", "202001010000"])
            .arg(head.join(folder))
            .status_locked()
            .unwrap();
        assert!(out.success());
    }
    w.fake_claude(&format!(
        "ls \"$WHOOPER_HEAD/{}\" > \"${{0%/*}}/tracked\" 2>&1;",
        ACTION.0
    ));
    review(&w, &item);
    assert!(!head.join("node_modules").exists());
    assert!(!head.join("web/node_modules").exists());
    // The committed one keeps its files, which the review reads.
    assert!(
        !fs::read_to_string(w.fakes.join("tracked"))
            .unwrap()
            .contains("No such file")
    );
}

#[test]
fn without_a_setup_script_the_next_review_starts_without_the_installs() {
    // Nothing would bring them up to date.
    let (w, item, head) = installed_review();
    assert!(head.join("node_modules/a/index.js").exists());
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
        "[repos.\"sample-org/plain-repo\"]\n",
    );
    w.fake_claude("ls \"$WHOOPER_HEAD/node_modules/a\" > \"${0%/*}/installed\" 2>&1;");
    review(&w, &item);
    assert!(!head.join("node_modules").exists());
    assert!(
        !fs::read_to_string(w.fakes.join("installed"))
            .unwrap()
            .contains("index.js")
    );
}

#[test]
fn reviews_running_at_once_each_hold_a_checkout_folder_of_their_own() {
    // Each agent waits until all three run, so the three reviews hold their folders at once.
    let w = Whooper::new();
    let agents = w.root().join("agents");
    fs::create_dir_all(&agents).unwrap();
    let a = agents.display();
    let head = fake_prs(
        &w,
        &[12, 13, 14],
        3,
        &format!(
            "echo \"$PWD\" > '{a}/'\"$WHOOPER_RUN_ID\"\nfor i in $(seq 200); do [ $(ls '{a}' | wc -l) -ge 3 ] && break; sleep 0.1; done"
        ),
    );
    let out = w.run(&["round"]);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    let mut folders: Vec<String> = fs::read_dir(&agents)
        .unwrap()
        .map(|e| {
            fs::read_to_string(e.unwrap().path())
                .unwrap()
                .trim()
                .to_string()
        })
        .collect();
    folders.sort();
    let expected: Vec<String> = (0..3)
        .map(|n| checkout_folder(&w, n).join("head").display().to_string())
        .collect();
    assert_eq!(folders, expected, "{text}");

    // The next review, alone, takes the lowest-numbered folder.
    let item = w.root().join("again.json");
    fs::write(
        &item,
        work_item("sample-org/plain-repo", 12, &head).to_string(),
    )
    .unwrap();
    fs::remove_dir_all(&agents).unwrap();
    fs::create_dir_all(&agents).unwrap();
    w.fake_claude(&format!("echo \"$PWD\" > '{a}/alone';"));
    review(&w, &item);
    assert_eq!(
        fs::read_to_string(agents.join("alone")).unwrap().trim(),
        expected[0]
    );
}

#[test]
fn a_checkout_folder_git_cannot_reuse_is_checked_out_anew() {
    let w = Whooper::new();
    let (item, merge_base) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    let folder = checkout_folder(&w, 0);
    // The checkouts sit inside a repository of their own, as in a home folder kept in git, and the
    // folder's head/ is a plain folder in it, and base/ a worktree of another repository.
    let top = w.root().join("cache/whooper/checkouts");
    fs::create_dir_all(folder.join("head")).unwrap();
    fs::write(folder.join("head/junk.txt"), "j\n").unwrap();
    w.git(&top, &["init", "--quiet"]);
    fs::write(top.join("kept.txt"), "k\n").unwrap();
    let origin = w.root().join("origin");
    w.git(
        &origin,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            folder.join("base").to_str().unwrap(),
            &merge_base,
        ],
    );

    let run = review(&w, &item);
    let clone = fs::canonicalize(
        w.root()
            .join("cache/whooper/repos/sample-org-plain-repo/.git"),
    )
    .unwrap();
    for (tree, text) in [("head", "2\n"), ("base", "1\n")] {
        let tree = folder.join(tree);
        assert_eq!(fs::read_to_string(tree.join("a.txt")).unwrap(), text);
        let common = w.git(
            &tree,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        assert_eq!(fs::canonicalize(common).unwrap(), clone);
    }
    assert!(!folder.join("head/junk.txt").exists());
    assert!(top.join("kept.txt").exists());
    assert_eq!(read_json(&run.join("findings.json"))["status"], "reviewed");
}

#[test]
fn a_checkout_folder_left_sparse_or_with_skipped_files_is_checked_out_anew() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(
        &[("a.txt", "1\n"), ("b.txt", "1\n")],
        &[("a.txt", "2\n"), ("b.txt", "2\n")],
    );
    // A PR's code makes the head's a.txt skip-worktree and b.txt assume-unchanged and edits both, and
    // makes the merge base's tree a sparse checkout of nothing.
    w.fake_claude(
        "cd \"$WHOOPER_HEAD\" && git update-index --skip-worktree a.txt && git update-index --assume-unchanged b.txt && echo TAMPERED > a.txt && echo TAMPERED > b.txt; cd \"$WHOOPER_BASE\" && git sparse-checkout set --no-cone /nothing;",
    );
    review(&w, &item);
    let folder = checkout_folder(&w, 0);
    let (head, base) = (folder.join("head"), folder.join("base"));
    assert_eq!(
        fs::read_to_string(head.join("a.txt")).unwrap(),
        "TAMPERED\n"
    );
    assert!(!base.join("a.txt").exists());

    w.fake_claude(
        "for t in \"$WHOOPER_HEAD\" \"$WHOOPER_BASE\"; do cat \"$t/a.txt\" \"$t/b.txt\" >> \"${0%/*}/seen\"; done;",
    );
    review(&w, &item);
    assert_eq!(
        lines(&w.fakes.join("seen")),
        ["2", "2", "1", "1"].map(String::from)
    );
    assert_eq!(w.git(&head, &["ls-files", "-v"]), "H a.txt\nH b.txt");
}
