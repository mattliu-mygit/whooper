//! Black-box tests of what reviews leave on disk (src/clean.rs): a review's scratch folders go when it
//! ends; a killed review's checkout folder goes to the next review, and its tmp/ and scratch folders and
//! refs go at the next round while a running review keeps its own; the checkouts and worktree entries
//! of a review from before checkout folders go at the next round; whooper clean lists them and removes them only with
//! --yes; and reviews build Go in Whooper's own GOCACHE, which a round trims above [review]
//! go_cache_gb after each review, sparing what a running review may use; and a round and whooper clean
//! --yes trim the checkout folders' node_modules above [review] node_modules_gb, sparing a held folder;
//! and a round removes the worktrees of checkout folders unused for 3 days beyond local_parallel, the
//! installs and Rust builds of those unused for a day, and old go-build folders in TMPDIR; and a round
//! and whooper clean --yes remove the PR locks, fix-agent markers, and sessions' tmp/ that dead
//! processes left, also with reviews on a provider, sparing a live review's and a lock still made.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, SystemTime};

use crate::common::*;
use eevee_sandbox::spawn::Spawn;

/// Processes a test started, killed when it ends, even after a failed assertion.
struct Kill(Vec<Child>, Vec<i32>);

impl Drop for Kill {
    fn drop(&mut self) {
        for &pid in &self.1 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn clone_of(w: &Whooper) -> PathBuf {
    w.root().join("cache/whooper/repos/sample-org-plain-repo")
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Starts whooper review of item, and returns it with its run folder once its agent runs.
fn start_review(w: &Whooper, item: &Path, agents: usize) -> (Child, PathBuf) {
    let out = w.root().join(format!("review-{agents}.out"));
    let child = w
        .command(&["review", item.to_str().unwrap()])
        .stdout(fs::File::create(&out).unwrap())
        .stderr(Stdio::null())
        .spawn_locked()
        .unwrap();
    wait_for("the review's agent", || {
        lines(&w.fakes.join("claude-pids")).len() == agents
    });
    let run = PathBuf::from(lines(&out)[0].clone());
    (child, run)
}

#[test]
fn a_killed_review_leaves_its_checkout_folder_to_the_next_review_and_a_round_removes_the_rest() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // Each agent changes a.txt and leaves an untracked file in both worktrees, then waits.
    w.fake(
        "claude",
        "for t in \"$WHOOPER_HEAD\" \"$WHOOPER_BASE\"; do [ -e \"$t/probe.txt\" ] && echo dirty >> \"${0%/*}/found\"; echo x > \"$t/a.txt\"; echo p > \"$t/probe.txt\"; done\necho $$ >> \"${0%/*}/claude-pids\"\nexec sleep 30",
    );
    let mut kill = Kill(vec![], vec![]);
    // The first review is killed as a stop's SIGKILL kills it, before its cleanup.
    let (mut killed, gone) = start_review(&w, &item, 1);
    killed.kill().unwrap();
    killed.wait().unwrap();
    let agent: i32 = lines(&w.fakes.join("claude-pids"))[0].parse().unwrap();
    unsafe { libc::kill(agent, libc::SIGKILL) };
    let folder = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/0");
    assert!(gone.join("tmp").is_dir());
    assert!(folder.join("head/probe.txt").exists());
    // The second takes the PR's lock over, and the killed review's checkout folder, cleaned, and runs on.
    let (running, kept) = start_review(&w, &item, 2);
    kill.0.push(running);
    kill.1
        .push(lines(&w.fakes.join("claude-pids"))[1].parse().unwrap());
    let ran = read_json(&kept.join("run.json"));
    assert_eq!(
        ran["worktrees"]["head"].as_str().unwrap(),
        folder.join("head").to_str().unwrap()
    );
    assert!(
        !w.fakes.join("found").exists(),
        "the agent found the killed review's files"
    );
    let clone = clone_of(&w);
    let refs = || {
        w.git(
            &clone,
            &["for-each-ref", "--format=%(refname)", "refs/whooper/"],
        )
    };
    assert_eq!(refs().lines().count(), 4);
    assert_eq!(
        fs::read_dir(clone.join(".git/worktrees")).unwrap().count(),
        2
    );

    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed
            .contains("removed what reviews that no longer run left: 1 checkout or scratch folder"),
        "{printed}"
    );
    assert!(!gone.join("tmp").exists());
    assert!(kept.join("tmp").is_dir());
    assert!(gone.join("run.json").exists());
    let kept_id = kept.file_name().unwrap().to_str().unwrap();
    let left = refs();
    assert_eq!(left.lines().count(), 2, "{left}");
    assert!(
        left.lines()
            .all(|r| r.starts_with(&format!("refs/whooper/{kept_id}/"))),
        "{left}"
    );
    // The running review's worktrees and their entries in the clone stay.
    let worktrees = w.git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(
        worktrees.contains(folder.join("head").to_str().unwrap()),
        "{worktrees}"
    );
    assert!(folder.join("head/probe.txt").exists());
    assert_eq!(
        fs::read_dir(clone.join(".git/worktrees")).unwrap().count(),
        2
    );
}

/// A run folder whose review was killed: worktrees of the clone, a tmp/ file, and a ref, with no lock.
fn leftover(w: &Whooper) -> PathBuf {
    let (item, merge_base) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let head = read_json(&item)["head_sha"].as_str().unwrap().to_string();
    let run = w.state.join("runs/20300101T000000Z-12");
    fs::create_dir_all(run.join("tmp")).unwrap();
    fs::write(run.join("tmp/build.out"), vec![1u8; 64 * 1024]).unwrap();
    // A Terraform provider cache the agent made, and an ask about the review, the PR's description
    // with an image, and a capture's frame, which stay.
    fs::create_dir_all(run.join("tfcache/registry")).unwrap();
    fs::write(run.join("tfcache/registry/provider"), vec![1u8; 64 * 1024]).unwrap();
    fs::create_dir_all(run.join("asks")).unwrap();
    fs::write(run.join("asks/1.json"), "{}").unwrap();
    fs::create_dir_all(run.join("description")).unwrap();
    fs::write(run.join("description/1.png"), "png").unwrap();
    fs::create_dir_all(run.join("captures/1/head")).unwrap();
    fs::write(run.join("captures/1/head/1.png"), "png").unwrap();
    // A saved Explain this code, which stays too.
    fs::create_dir_all(run.join("code-explain")).unwrap();
    fs::write(run.join("code-explain/k1.json"), "{}").unwrap();
    // A fix generation's comments and patch, which stay for the submit that pushes them.
    fs::create_dir_all(run.join("fixes/1")).unwrap();
    fs::write(run.join("fixes/1/1.patch"), "patch").unwrap();
    fs::write(run.join("run.json"), "{}").unwrap();
    let clone = clone_of(w);
    for (tree, commit) in [("head", &head), ("base", &merge_base)] {
        let path = run.join(tree);
        w.git(
            &clone,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                path.to_str().unwrap(),
                commit,
            ],
        );
    }
    w.git(
        &clone,
        &["update-ref", "refs/whooper/20300101T000000Z-12/head", &head],
    );
    run
}

#[test]
fn clean_lists_what_killed_reviews_left_and_removes_it_only_with_yes() {
    let w = Whooper::new();
    let run = leftover(&w);
    let clone = clone_of(&w);

    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains("Would remove 4 folders of reviews that no longer run"),
        "{listed}"
    );
    assert!(!listed.contains("20300101T000000Z-12/asks"), "{listed}");
    assert!(
        !listed.contains("20300101T000000Z-12/description"),
        "{listed}"
    );
    for tree in ["head", "base", "tfcache", "tmp"] {
        assert!(
            listed.contains(&format!("20300101T000000Z-12/{tree}")),
            "{listed}"
        );
        assert!(run.join(tree).is_dir(), "{tree}");
    }
    assert!(
        listed.contains("Would delete 1 ref under refs/whooper/"),
        "{listed}"
    );
    assert!(
        listed.contains("cache/whooper/repos/sample-org-plain-repo, the repo's clone"),
        "{listed}"
    );
    assert!(listed.contains("the reviews' Go build cache"), "{listed}");
    assert!(listed.contains("Run folders in"), "{listed}");
    assert!(listed.contains("whooper clean deletes none"), "{listed}");

    let removed = w.ok(&["clean", "--yes"]);
    assert!(removed.contains("Removed 4 folders"), "{removed}");
    assert!(
        removed.contains("Deleted 1 ref under refs/whooper/ and 2 worktree entries"),
        "{removed}"
    );
    for tree in ["head", "base", "tfcache", "tmp"] {
        assert!(!run.join(tree).exists(), "{tree}");
    }
    assert!(run.join("run.json").exists());
    assert!(run.join("asks/1.json").exists());
    assert!(run.join("description/1.png").exists());
    assert!(run.join("captures/1/head/1.png").exists());
    assert!(run.join("code-explain/k1.json").exists());
    assert!(run.join("fixes/1/1.patch").exists());
    assert_eq!(w.git(&clone, &["for-each-ref", "refs/whooper/"]), "");
    assert!(!clone.join(".git/worktrees").exists());

    let again = w.ok(&["clean"]);
    assert!(
        again.contains("No checkouts or scratch folders of reviews that no longer run."),
        "{again}"
    );
}

/// What a review killed with its fix agent left beside its run folder's files: its session's tmp/
/// beside the session's transcript; the lock of PR 14, with its work/, whose process is gone; and the
/// marker of its fix agent, whose ask's process is gone too. Returns the run folder, the lock, and the
/// marker.
fn left_by_dead_processes(w: &Whooper) -> (PathBuf, PathBuf, PathBuf) {
    let mut gone = std::process::Command::new("true").spawn_locked().unwrap();
    gone.wait().unwrap();
    let run = w.state.join("runs/20300101T000000Z-14");
    fs::create_dir_all(run.join("sessions/1/tmp")).unwrap();
    fs::write(run.join("sessions/1/tmp/build.out"), vec![1u8; 64 * 1024]).unwrap();
    fs::write(run.join("sessions/1/transcript.jsonl"), "{}\n").unwrap();
    fs::write(run.join("run.json"), "{}").unwrap();
    let lock = w.state.join("locks/sample-org-plain-repo-14");
    w.hold(&lock, gone.id());
    fs::write(lock.join("run_id"), "20300101T000000Z-14\n").unwrap();
    fs::create_dir_all(lock.join("work/provider")).unwrap();
    fs::write(lock.join("work/provider/plugin"), vec![1u8; 64 * 1024]).unwrap();
    fs::create_dir_all(run.join("asks")).unwrap();
    let asking = serde_json::json!({"status": "asking", "pid": gone.id()});
    fs::write(run.join("asks/1.json"), asking.to_string()).unwrap();
    let marker = w.state.join("fixing/20300101T000000Z-14");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(&marker, r#"{"ask": 1}"#).unwrap();
    (run, lock, marker)
}

#[test]
fn clean_lists_the_locks_markers_and_session_scratch_dead_processes_left_and_removes_them_only_with_yes()
 {
    let w = Whooper::new();
    let (run, lock, marker) = left_by_dead_processes(&w);

    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains("Would remove 1 folder of reviews that no longer run"),
        "{listed}"
    );
    assert!(
        listed.contains("20300101T000000Z-14/sessions/1/tmp"),
        "{listed}"
    );
    assert!(
        listed.contains("Would remove 1 PR lock of reviews that no longer run"),
        "{listed}"
    );
    assert!(
        listed.contains("locks/sample-org-plain-repo-14"),
        "{listed}"
    );
    assert!(
        listed.contains("Would remove 1 fix-agent marker under"),
        "{listed}"
    );
    assert!(run.join("sessions/1/tmp/build.out").is_file());
    assert!(lock.join("work/provider/plugin").is_file());
    assert!(marker.is_file());

    let removed = w.ok(&["clean", "--yes"]);
    assert!(removed.contains("Removed 1 folder"), "{removed}");
    assert!(removed.contains("Removed 1 PR lock"), "{removed}");
    assert!(removed.contains("Removed 1 fix-agent marker"), "{removed}");
    assert!(!run.join("sessions/1/tmp").exists());
    assert!(run.join("sessions/1/transcript.jsonl").is_file());
    assert!(run.join("asks/1.json").is_file());
    assert!(!lock.exists());
    assert!(!marker.exists());

    let again = w.ok(&["clean"]);
    assert!(
        again.contains("No PR locks of reviews that no longer run."),
        "{again}"
    );
    assert!(!again.contains("fix-agent marker"), "{again}");
}

#[test]
fn a_round_removes_stale_pr_locks_leftover_fix_agent_markers_and_session_scratch_with_reviews_on_a_provider()
 {
    let w = Whooper::new();
    let (run, lock, marker) = left_by_dead_processes(&w);
    // A review that runs, whose lock and session's tmp/ stay.
    let holder = w.holder("whooper-review");
    let live = w.state.join("locks/sample-org-plain-repo-15");
    w.hold(&live, holder.id());
    fs::write(live.join("run_id"), "20300101T000000Z-15\n").unwrap();
    let running = w.state.join("runs/20300101T000000Z-15");
    fs::create_dir_all(running.join("sessions/1/tmp")).unwrap();
    // A lock with no process ID yet, as a command killed while making it left, which stays for the
    // PR's next review to take over.
    let making = w.state.join("locks/sample-org-plain-repo-16");
    fs::create_dir_all(&making).unwrap();
    // eevee's config names a provider for reviews, so the round doesn't count the fix agents'
    // markers (fixing::running); its sweep removes the stale one anyway.
    let eevee = w.root().join("eevee.toml");
    fs::write(
        &eevee,
        format!(
            "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n",
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();

    let out = w
        .command(&["round"])
        .env("EEVEE_CONFIG", &eevee)
        .output_locked()
        .unwrap();
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed
            .contains("removed what reviews that no longer run left: 1 checkout or scratch folder"),
        "{printed}"
    );
    assert!(printed.contains("; 1 stale PR lock, "), "{printed}");
    assert!(printed.contains("; 1 fix-agent marker"), "{printed}");
    assert!(!lock.exists());
    assert!(!marker.exists());
    assert!(!run.join("sessions/1/tmp").exists());
    assert!(run.join("sessions/1/transcript.jsonl").is_file());
    assert!(live.join("pid").is_file());
    assert!(running.join("sessions/1/tmp").is_dir());
    assert!(making.is_dir());
}

#[test]
fn a_review_that_ends_removes_the_folders_its_agent_made_and_keeps_its_files() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude(
        "mkdir -p \"$WHOOPER_RUN/tfcache/registry\" && echo p > \"$WHOOPER_RUN/tfcache/registry/provider\"; echo probe > \"$WHOOPER_RUN/probe.txt\"; echo t > \"$TMPDIR/t\";",
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    for folder in ["tfcache", "tmp", "head", "base"] {
        assert!(!run.join(folder).exists(), "{folder}");
    }
    assert!(run.join("probe.txt").is_file());
    assert!(run.join("findings.json").is_file());
}

#[test]
fn a_review_builds_go_in_whoopers_own_cache() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        "go version > /dev/null; echo \"$GOCACHE\" > \"$WHOOPER_RUN/setup-gocache\"",
    );
    w.fake("go", "echo \"$GOCACHE\" >> \"${0%/*}/go-calls\"");
    w.fake_claude("echo \"$GOCACHE\" > \"$WHOOPER_RUN/agent-gocache\";");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let cache = w.root().join("cache/whooper/go-build");
    let expected = vec![cache.display().to_string()];
    assert_eq!(lines(&run.join("setup-gocache")), expected);
    assert_eq!(lines(&run.join("agent-gocache")), expected);
    // The setup script's go, and any a step starts.
    let calls = lines(&w.fakes.join("go-calls"));
    assert!(
        !calls.is_empty() && calls.iter().all(|c| *c == expected[0]),
        "{calls:?}"
    );
    assert!(cache.is_dir());
}

#[test]
fn a_round_trims_the_go_cache_above_its_cap_oldest_first() {
    let w = Whooper::new();
    // 1 MiB.
    w.set_config("[review]\n", "[review]\ngo_cache_gb = 0.0009765625\n");
    let cache = w.root().join("cache/whooper/go-build");
    fs::create_dir_all(cache.join("aa")).unwrap();
    fs::write(cache.join("README"), "go's cache").unwrap();
    // 12 files of 128 KiB, 1.5 MiB, each used a minute after the one before.
    let start = SystemTime::now() - Duration::from_secs(3600);
    let files: Vec<PathBuf> = (0..12)
        .map(|n| {
            let path = cache.join(format!("aa/{n:02}-d"));
            fs::write(&path, vec![7u8; 128 * 1024]).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(start + Duration::from_secs(60 * n))
                .unwrap();
            path
        })
        .collect();

    // The round's poll fails, as gh does, and the round still trims: to 3/4 of the cap, 768 KiB, the
    // 6 newest files.
    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(printed.contains("trimmed the Go build cache"), "{printed}");
    for (n, file) in files.iter().enumerate() {
        assert_eq!(file.exists(), n >= 6, "{}", file.display());
    }
    assert!(cache.join("README").exists());

    // Below the cap, the next round trims nothing.
    let out = w.run(&["round"]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("trimmed"));
    assert_eq!(files.iter().filter(|f| f.exists()).count(), 6);
}

/// Writes count files of 128 KiB in the Go build cache's folder aa, each last changed ago before now,
/// named first, first + 1, and so on.
fn cache_files(cache: &Path, first: usize, count: usize, ago: Duration) -> Vec<PathBuf> {
    fs::create_dir_all(cache.join("aa")).unwrap();
    (first..first + count)
        .map(|n| {
            let path = cache.join(format!("aa/{n:02}-d"));
            fs::write(&path, vec![7u8; 128 * 1024]).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() - ago + Duration::from_secs(n as u64))
                .unwrap();
            path
        })
        .collect()
}

#[test]
fn while_a_review_runs_a_trim_deletes_only_go_cache_files_unchanged_for_2_hours() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // 1 MiB.
    w.set_config("[review]\n", "[review]\ngo_cache_gb = 0.0009765625\n");
    w.fake(
        "claude",
        "echo $$ >> \"${0%/*}/claude-pids\"\nexec sleep 30",
    );
    let mut kill = Kill(vec![], vec![]);
    let (running, _) = start_review(&w, &item, 1);
    kill.0.push(running);
    kill.1
        .push(lines(&w.fakes.join("claude-pids"))[0].parse().unwrap());
    let cache = w.root().join("cache/whooper/go-build");
    // 1.5 MiB: 3 files last used 3 hours ago, and 9 a running build may use.
    let old = cache_files(&cache, 0, 3, Duration::from_secs(3 * 3600));
    let recent = cache_files(&cache, 3, 9, Duration::from_secs(600));

    let out = w.ok(&["clean", "--yes"]);
    assert!(
        out.contains(", as a review runs and uses the rest"),
        "{out}"
    );
    assert!(old.iter().all(|f| !f.exists()));
    assert!(recent.iter().all(|f| f.exists()));
}

#[test]
fn a_round_trims_the_go_cache_after_each_review_not_only_at_its_end() {
    let w = Whooper::new();
    // Each review's go adds 1.5 MiB to the cache, above its cap of 1 MiB, and the round runs one
    // review at a time.
    crate::parallel::fake_prs(
        &w,
        &[12, 13],
        1,
        "mkdir -p \"$GOCACHE/aa\" && head -c 1572864 /dev/zero > \"$GOCACHE/aa/$WHOOPER_RUN_ID-d\"",
    );
    w.set_config("[review]\n", "[review]\ngo_cache_gb = 0.0009765625\n");
    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{printed}");
    // After the first review, and after the second; the round's end then finds it below the cap.
    assert_eq!(
        printed.matches("trimmed the Go build cache").count(),
        2,
        "{printed}"
    );
    assert_eq!(
        fs::read_dir(w.root().join("cache/whooper/go-build/aa"))
            .unwrap()
            .count(),
        0
    );
}

/// Puts 512 KiB of installed packages in the head worktree of checkout folder n, and marks the folder
/// last used ago before now.
fn install(w: &Whooper, n: usize, ago: Duration) -> PathBuf {
    let folder = w
        .root()
        .join(format!("cache/whooper/checkouts/sample-org-plain-repo/{n}"));
    let package = folder.join("head/web/node_modules/pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("index.js"), vec![7u8; 512 * 1024]).unwrap();
    let used = folder.join("last-used");
    fs::write(&used, "").unwrap();
    fs::File::options()
        .write(true)
        .open(&used)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
    package
}

#[test]
fn clean_trims_the_checkouts_node_modules_above_their_cap_least_recently_used_first_and_skips_a_held_folder()
 {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    // 1 MiB.
    w.set_config("[review]\n", "[review]\nnode_modules_gb = 0.0009765625\n");
    w.fake(
        "claude",
        "echo $$ >> \"${0%/*}/claude-pids\"\nexec sleep 30",
    );
    let mut kill = Kill(vec![], vec![]);
    // The running review holds folder 0, the least recently used of the four.
    let (running, _) = start_review(&w, &item, 1);
    kill.0.push(running);
    kill.1
        .push(lines(&w.fakes.join("claude-pids"))[0].parse().unwrap());
    let held = install(&w, 0, Duration::from_secs(4 * 3600));
    let oldest = install(&w, 1, Duration::from_secs(3 * 3600));
    let middle = install(&w, 2, Duration::from_secs(2 * 3600));
    let newest = install(&w, 3, Duration::from_secs(3600));

    // Without --yes it only says what it would delete.
    let out = w.ok(&["clean"]);
    assert!(out.contains("would trim 2 MB to 512 KB"), "{out}");
    assert!(oldest.exists());

    // 2 MiB, trimmed to 3/4 of the cap: the three folders no review holds, oldest first.
    let out = w.ok(&["clean", "--yes"]);
    assert!(out.contains("trimmed 2 MB to 512 KB"), "{out}");
    assert!(held.exists());
    for gone in [&oldest, &middle, &newest] {
        assert!(!gone.parent().unwrap().exists(), "{}", gone.display());
    }
    // The worktree itself stays.
    assert!(oldest.parent().unwrap().parent().unwrap().is_dir());
}

#[test]
fn clean_leaves_an_ask_conversations_node_modules_alone() {
    let w = Whooper::new();
    // 1 MiB.
    w.set_config("[review]\n", "[review]\nnode_modules_gb = 0.0009765625\n");
    let oldest = install(&w, 1, Duration::from_secs(4 * 3600));
    let older = install(&w, 2, Duration::from_secs(3 * 3600));
    let newer = install(&w, 3, Duration::from_secs(2 * 3600));
    // An Ask conversation's folder, used a minute ago, has no last-used of its own.
    let ask = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/ask-0");
    let package = ask.join("head/web/node_modules/pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("index.js"), vec![7u8; 512 * 1024]).unwrap();
    fs::write(ask.join("ask.json"), r#"{"conversation": "run/1"}"#).unwrap();

    // The review folders' 1.5 MiB, trimmed to 3/4 of the cap, the oldest first; the conversation's
    // packages, which its next ask needs, aren't counted or trimmed.
    let out = w.ok(&["clean", "--yes"]);
    assert!(out.contains("trimmed 2 MB to 512 KB"), "{out}");
    assert!(package.exists());
    assert!(!oldest.exists() && !older.exists());
    assert!(newer.exists());
}

#[test]
fn a_round_trims_the_checkouts_node_modules_above_their_cap() {
    let w = Whooper::new();
    w.set_config("[review]\n", "[review]\nnode_modules_gb = 0.0009765625\n");
    let oldest = install(&w, 0, Duration::from_secs(2 * 3600));
    let middle = install(&w, 1, Duration::from_secs(3600));
    let newest = install(&w, 2, Duration::from_secs(60));
    // The round's poll fails, as gh does, and the round still trims: 1.5 MiB to 3/4 of the cap.
    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed.contains("trimmed the checkouts' node_modules"),
        "{printed}"
    );
    assert!(!oldest.exists() && !middle.exists());
    assert!(newest.exists());
}

/// whooper clean --devin-sessions lists the sessions Whooper's runs left in the user's Devin session
/// store, which Devin Desktop lists: those Whooper's records name and those whose first prompt is one
/// of Whooper's, wherever they ran, and not the user's own, even in a folder of Whooper's. It leaves a
/// session a running devin holds, and, when Whooper's runs use the user's store, one an ask
/// conversation resumes next. With --yes it deletes the rest with devin rm, from the user's store.
#[test]
fn clean_devin_sessions_deletes_only_whoopers_sessions_from_the_users_store() {
    let w = Whooper::new();
    let store = w.home.join(".local/share/devin/cli");
    fs::create_dir_all(store.join("session_locks")).unwrap();
    let checkout = w.root().join("cache/whooper/checkouts/o-r/0/head");
    let sessions = [
        ("old-review", "/tmp/gone", ""),
        (
            "lost-poll",
            "/tmp/gone",
            "You find review asks for one person in one Slack channel. The person's Slack user ID",
        ),
        ("an-ask", "/tmp/gone", ""),
        ("mine", checkout.to_str().unwrap(), "Fix the flaky test"),
        (
            "running-review",
            checkout.to_str().unwrap(),
            "You review one pull request for the GitHub user sam (Sam) and return your findings",
        ),
        (
            "stale-lock",
            "/tmp/gone",
            "You find review asks for one person in one Slack channel. The person's Slack user ID",
        ),
    ];
    let mut sql = String::from(
        "CREATE TABLE sessions (id TEXT PRIMARY KEY, working_directory TEXT NOT NULL, title TEXT, created_at INTEGER NOT NULL);
         CREATE TABLE prompt_history (id INTEGER PRIMARY KEY AUTOINCREMENT, content TEXT NOT NULL, timestamp INTEGER NOT NULL, session_id TEXT NOT NULL);\n",
    );
    for (n, (id, folder, prompt)) in sessions.iter().enumerate() {
        sql.push_str(&format!(
            "INSERT INTO sessions VALUES ('{id}', '{folder}', 'Title of {id}', {});\n",
            1_800_000_000 + n
        ));
        if !prompt.is_empty() {
            sql.push_str(&format!(
                "INSERT INTO prompt_history (content, timestamp, session_id) VALUES ('{}', 0, '{id}');\n",
                prompt.replace('\'', "''")
            ));
        }
    }
    let made = std::process::Command::new("sqlite3")
        .arg(store.join("sessions.db"))
        .arg(sql)
        .status_locked()
        .unwrap();
    assert!(made.success());
    // A review's exported transcript names old-review, and an ask's ACP transcript an-ask.
    let run = w.state.join("runs/20310727T010000Z-12");
    fs::create_dir_all(run.join("asks")).unwrap();
    fs::write(
        run.join("transcript.json"),
        r#"{"session_id": "old-review", "steps": []}"#,
    )
    .unwrap();
    fs::write(
        run.join("asks/1.transcript.jsonl"),
        r#"{"jsonrpc":"2.0","id":5,"method":"session/prompt","params":{"sessionId":"an-ask","prompt":[]}}"#,
    )
    .unwrap();
    // A running devin holds running-review; stale-lock's lock names a process that is not devin.
    let hold = w.root().join("hold");
    fs::create_dir_all(&hold).unwrap();
    std::os::unix::fs::symlink("/bin/sleep", hold.join("devin")).unwrap();
    let devin = Started::spawn(std::process::Command::new(hold.join("devin")).arg("30"));
    let other = Started::spawn(std::process::Command::new("sleep").arg("30"));
    let lock = |id: &str, pid: u32| {
        fs::write(
            store.join(format!("session_locks/{id}.lock")),
            pid.to_string(),
        )
        .unwrap()
    };
    lock("running-review", devin.id());
    lock("stale-lock", other.id());
    w.fake(
        "devin",
        &format!(
            "printf '%s %s\\n' \"$*\" \"${{DEVIN_SESSIONS_DIR:-}}\" >> '{}'",
            w.fakes.join("removed").display()
        ),
    );
    let listed = |out: &str| -> Vec<String> {
        out.lines()
            .filter(|l| l.starts_with("  "))
            .map(|l| l.split_whitespace().nth(3).unwrap().to_string())
            .collect()
    };

    let out = w.ok(&["clean", "--devin-sessions"]);
    assert_eq!(
        listed(&out),
        ["old-review", "lost-poll", "an-ask", "stale-lock"],
        "{out}"
    );
    assert!(out.contains("By job: 1 ask, 2 poll, 1 review."), "{out}");
    assert!(
        out.contains("Left alone: running-review (a running devin has it open)."),
        "{out}"
    );
    assert!(!w.fakes.join("removed").exists());

    // With `delete`, Whooper's runs use the user's store, where a conversation keeps an-ask for its
    // next ask.
    w.set_config(
        "review_model = \"devin-review-model\"\n",
        "review_model = \"devin-review-model\"\nsessions = \"delete\"\n",
    );
    let ask = w.root().join("cache/whooper/checkouts/o-r/ask-0");
    fs::create_dir_all(&ask).unwrap();
    fs::write(
        ask.join("ask.json"),
        r#"{"session": {"agent": "devin", "id": "an-ask", "asked_at": 0}}"#,
    )
    .unwrap();
    let out = w.ok(&["clean", "--devin-sessions", "--yes"]);
    assert!(
        out.contains("Left alone: an-ask (an ask conversation resumes it next)."),
        "{out}"
    );
    assert!(out.contains("Deleted 3 sessions."), "{out}");
    assert_eq!(
        fs::read_to_string(w.fakes.join("removed")).unwrap(),
        "rm old-review --force \nrm lost-poll --force \nrm stale-lock --force \n"
    );
}

/// Sets path's modification time to ago before now.
fn age(path: &Path, ago: Duration) {
    fs::File::open(path)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
}

/// Checks merge_base out as head/, a worktree of the clone, in checkout folder name, with an install
/// and a Rust build in it, and marks the folder last used ago before now.
fn checkout(w: &Whooper, merge_base: &str, name: &str, ago: Duration) -> PathBuf {
    let folder = w.root().join(format!(
        "cache/whooper/checkouts/sample-org-plain-repo/{name}"
    ));
    fs::create_dir_all(&folder).unwrap();
    let head = folder.join("head");
    w.git(
        &clone_of(w),
        &[
            "worktree",
            "add",
            "--detach",
            head.to_str().unwrap(),
            merge_base,
        ],
    );
    for build in ["web/node_modules/pkg", "target/debug"] {
        fs::create_dir_all(head.join(build)).unwrap();
        fs::write(head.join(build).join("a.out"), vec![7u8; 64 * 1024]).unwrap();
    }
    fs::write(
        head.join("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55",
    )
    .unwrap();
    fs::write(folder.join("last-used"), "").unwrap();
    age(&folder.join("last-used"), ago);
    age(&folder, ago);
    folder
}

#[test]
fn a_round_removes_the_worktrees_of_checkout_folders_unused_for_3_days_beyond_local_parallel() {
    let w = Whooper::new();
    let (_, merge_base) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.set_config("[review]\n", "[review]\nlocal_parallel = 2\n");
    let days = |n: u64| Duration::from_secs(n * 24 * 3600);
    let kept = checkout(&w, &merge_base, "1", days(4));
    let recent = checkout(&w, &merge_base, "2", days(2));
    let idle = checkout(&w, &merge_base, "3", days(4));
    let held = checkout(&w, &merge_base, "4", days(4));
    let swarm = checkout(&w, &merge_base, "swarm-0", days(4));
    let ask = checkout(&w, &merge_base, "ask-0", days(4));
    fs::write(ask.join("ask.json"), r#"{"conversation": "run/1"}"#).unwrap();
    age(&ask, days(4));
    let lock = fs::File::open(&held).unwrap();
    assert_eq!(
        unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX) },
        0
    );

    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(printed.contains("freed"), "{printed}");
    assert!(
        printed.contains("worktrees of checkout folders unused for 3 days"),
        "{printed}"
    );
    // Folders up to local_parallel stay, as do one used lately, one a review holds, and an Ask
    // conversation's; the others lose their worktrees, which the clone no longer lists.
    for gone in [&idle, &swarm] {
        assert!(!gone.join("head").exists(), "{}", gone.display());
        assert!(gone.join("last-used").exists());
    }
    for stays in [&kept, &recent, &held, &ask] {
        assert!(stays.join("head/a.txt").exists(), "{}", stays.display());
    }
    let listed = w.git(&clone_of(&w), &["worktree", "list"]);
    assert!(!listed.contains(idle.to_str().unwrap()), "{listed}");
    assert!(listed.contains(kept.to_str().unwrap()), "{listed}");
}

#[test]
fn a_round_removes_installs_and_rust_builds_from_checkout_folders_unused_for_a_day() {
    let w = Whooper::new();
    let (_, merge_base) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let idle = checkout(&w, &merge_base, "0", Duration::from_secs(25 * 3600));
    let swarm = checkout(&w, &merge_base, "swarm-1", Duration::from_secs(25 * 3600));
    let recent = checkout(&w, &merge_base, "1", Duration::from_secs(3600));
    // A folder named target that no build made, such as a repo's own, stays.
    fs::create_dir_all(idle.join("head/web/target")).unwrap();
    age(&idle, Duration::from_secs(25 * 3600));

    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed.contains("node_modules and Rust target folders"),
        "{printed}"
    );
    for gone in [&idle, &swarm] {
        assert!(!gone.join("head/web/node_modules").exists());
        assert!(!gone.join("head/target").exists());
        assert!(gone.join("head/a.txt").exists());
    }
    assert!(idle.join("head/web/target").exists());
    assert!(recent.join("head/web/node_modules").exists());
    assert!(recent.join("head/target").exists());
}

#[test]
fn a_round_removes_go_build_folders_over_a_day_old_from_tmpdir() {
    let w = Whooper::new();
    let tmp = w.temp.path();
    let old = tmp.join("go-build2247255637");
    let new = tmp.join("go-build3730292254");
    let other = tmp.join("go-build-mine");
    for folder in [&old, &new, &other] {
        fs::create_dir_all(folder.join("b001")).unwrap();
        fs::write(folder.join("b001/a.out"), vec![7u8; 64 * 1024]).unwrap();
    }
    for folder in [&old, &other] {
        age(&folder.join("b001"), Duration::from_secs(25 * 3600));
        age(folder, Duration::from_secs(25 * 3600));
    }
    let out = w.run(&["round"]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(printed.contains("go-build folders in TMPDIR"), "{printed}");
    assert!(!old.exists());
    assert!(new.exists() && other.exists());
}
