//! Black-box tests of whooper backfill (src/backfill.rs): it fetches the file contents of the default
//! branch's recent history into a blob-less clone of a local origin, and not older ones; it drops what a
//! clone over its cap fetched, keeping what was made locally; and it holds no lock reviews and asks wait
//! for.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::common::*;
use eevee_sandbox::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";

/// The blob names of the history's file versions.
struct History {
    origin: PathBuf,
    clone: PathBuf,
    /// a.txt 400 days ago, which kept.txt keeps since.
    old_a: String,
    kept: String,
    /// a.txt and big.bin 200 days ago; the next commit deletes big.bin.
    middle_a: String,
    big: String,
    /// a.txt and b.txt a day ago.
    new_a: String,
    new_b: String,
}

/// git in folder with the tests' environment.
fn git_in(w: &Whooper, folder: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(folder);
    for (k, v) in w.command(&[]).get_envs() {
        match v {
            Some(v) => command.env(k, v),
            None => command.env_remove(k),
        };
    }
    command
}

/// Commits files in folder as of days ago, deleting those whose bytes are None, and returns the commit.
fn commit_at(w: &Whooper, folder: &Path, days: i64, files: &[(&str, Option<&[u8]>)]) -> String {
    for (name, bytes) in files {
        match bytes {
            Some(bytes) => fs::write(folder.join(name), bytes).unwrap(),
            None => fs::remove_file(folder.join(name)).unwrap(),
        }
    }
    let when = format!(
        "{} +0000",
        jiff::Timestamp::now().as_second() - days * 86_400
    );
    w.git(folder, &["add", "--all"]);
    let out = git_in(w, folder)
        .args(["commit", "--quiet", "-m", "change"])
        .env("GIT_AUTHOR_DATE", &when)
        .env("GIT_COMMITTER_DATE", &when)
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    w.git(folder, &["rev-parse", "HEAD"])
}

/// 2 MB that git cannot compress.
fn incompressible() -> Vec<u8> {
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    (0..2 * 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A local origin of sample-org/plain-repo with 400 days of history, and the cache's blob-less clone
/// of it, which fetches each file content it lacks from the origin.
fn history(w: &Whooper) -> History {
    let origin = w.root().join("origin");
    fs::create_dir_all(&origin).unwrap();
    w.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
    w.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    w.git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let big = incompressible();
    commit_at(
        w,
        &origin,
        400,
        &[("a.txt", Some(b"old a\n")), ("kept.txt", Some(b"kept\n"))],
    );
    commit_at(
        w,
        &origin,
        200,
        &[("a.txt", Some(b"middle a\n")), ("big.bin", Some(&big))],
    );
    commit_at(w, &origin, 150, &[("big.bin", None)]);
    commit_at(
        w,
        &origin,
        1,
        &[("a.txt", Some(b"new a\n")), ("b.txt", Some(b"new b\n"))],
    );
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
    let blob = |rev: &str| w.git(&origin, &["rev-parse", rev]);
    History {
        old_a: blob("HEAD~3:a.txt"),
        kept: blob("HEAD~3:kept.txt"),
        middle_a: blob("HEAD~2:a.txt"),
        big: blob("HEAD~2:big.bin"),
        new_a: blob("HEAD:a.txt"),
        new_b: blob("HEAD:b.txt"),
        origin,
        clone,
    }
}

/// Whether the clone holds object, without fetching it.
fn has(w: &Whooper, clone: &Path, object: &str) -> bool {
    git_in(w, clone)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["cat-file", "-e", object])
        .status_locked()
        .unwrap()
        .success()
}

fn add_cache(w: &Whooper, settings: &str) {
    let mut text = fs::read_to_string(&w.config).unwrap();
    text.push_str(&format!("\n[cache]\n{settings}\n"));
    fs::write(&w.config, text).unwrap();
}

#[test]
fn a_backfill_fetches_the_file_versions_of_the_default_branchs_recent_days_and_not_older_ones() {
    let w = Whooper::new();
    let h = history(&w);
    add_cache(&w, "history_days = 100");
    assert!(!has(&w, &h.clone, &h.new_a));

    let out = w.ok(&["backfill"]);
    // The commit of a day ago holds a.txt, b.txt, and kept.txt, unchanged since 400 days ago.
    assert!(
        out.starts_with(
            "sample-org-plain-repo: fetched the 3 file versions the last 100 days of the default branch hold that it lacked, in 1 batch,"
        ),
        "{out}"
    );
    assert!(out.contains("[cache] clone_gb = 2\n"), "{out}");
    for (blob, wanted) in [
        (&h.new_a, true),
        (&h.new_b, true),
        (&h.kept, true),
        (&h.middle_a, false),
        (&h.old_a, false),
        (&h.big, false),
    ] {
        assert_eq!(has(&w, &h.clone, blob), wanted, "{blob}");
    }
    // No ref changed, and nothing waits for the backfill's flock.
    assert_eq!(
        w.git(&h.clone, &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/main\nrefs/remotes/origin/HEAD\nrefs/remotes/origin/main"
    );

    let again = w.ok(&["backfill"]);
    assert!(
        again.starts_with(
            "sample-org-plain-repo: the last 100 days of the default branch hold no file version it lacks;"
        ),
        "{again}"
    );
    assert_eq!(w.ok(&["backfill", "--quiet"]), "");

    // A wider window fetches the versions it adds, and the origin's new commits.
    commit_at(&w, &h.origin, 0, &[("b.txt", Some(b"newer b\n"))]);
    w.set_config("history_days = 100", "history_days = 300");
    let wider = w.ok(&["backfill", "--quiet"]);
    assert!(
        wider.contains("fetched the 3 file versions the last 300 days"),
        "{wider}"
    );
    assert!(has(&w, &h.clone, &h.middle_a) && has(&w, &h.clone, &h.big));
    assert!(!has(&w, &h.clone, &h.old_a));
}

#[test]
fn a_clone_over_its_cap_drops_the_file_contents_it_fetched_and_keeps_what_was_made_locally() {
    let w = Whooper::new();
    let h = history(&w);
    add_cache(&w, "history_days = 100\nclone_gb = 0.001");
    // A worktree at the first commit, with a commit and a staged file of its own, as an agent makes.
    let tree = w.root().join("tree");
    let first = w.git(&h.origin, &["rev-parse", "HEAD~3"]);
    w.git(
        &h.clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            tree.to_str().unwrap(),
            &first,
        ],
    );
    fs::write(tree.join("local.txt"), "made here\n").unwrap();
    w.git(&tree, &["add", "local.txt"]);
    w.git(&tree, &["commit", "--quiet", "-m", "local"]);
    fs::write(tree.join("staged.txt"), "staged here\n").unwrap();
    w.git(&tree, &["add", "staged.txt"]);
    let local = w.git(&tree, &["rev-parse", "HEAD:local.txt"]);
    let staged = w.git(&tree, &["rev-parse", ":staged.txt"]);
    // A read of the big file fetches it, which takes the clone over 0.001 GB.
    w.git(&h.clone, &["cat-file", "-s", &h.big]);
    assert!(has(&w, &h.clone, &h.big) && has(&w, &h.clone, &h.old_a));

    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains("sample-org-plain-repo, the repo's clone, whose file contents whooper run fills in for the last [cache] history_days = 100 days of its default branch, and drops once it takes more than [cache] clone_gb = 0.001; whooper clean --yes drops the file contents it fetched"),
        "{listed}"
    );
    assert!(has(&w, &h.clone, &h.big));

    let out = w.ok(&["backfill"]);
    assert!(
        out.contains(
            "above [cache] clone_gb = 0.001, so dropped the file contents it fetched, down to"
        ),
        "{out}"
    );
    assert!(!has(&w, &h.clone, &h.big) && !has(&w, &h.clone, &h.old_a));
    for kept in [&local, &staged] {
        assert!(has(&w, &h.clone, kept), "{kept}");
    }
    assert_eq!(w.git(&tree, &["log", "--format=%s", "-2"]), "local\nchange");
    assert_eq!(w.git(&tree, &["status", "--porcelain"]), "A  staged.txt");
    let promisor: Vec<_> = fs::read_dir(h.clone.join(".git/objects/pack"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "promisor")
        })
        .collect();
    // One pack of the commits and trees, and one of the window's files fetched again.
    assert_eq!(promisor.len(), 2);
    // The window's files came back, and git fetches the dropped one again when a command needs it.
    assert!(has(&w, &h.clone, &h.new_a), "{out}");
    assert_eq!(w.git(&h.clone, &["cat-file", "-p", &h.old_a]), "old a");

    // whooper clean --yes drops too.
    w.git(&h.clone, &["cat-file", "-s", &h.big]);
    let cleaned = w.ok(&["clean", "--yes"]);
    assert!(
        cleaned.contains("; dropped the file contents it fetched, down to"),
        "{cleaned}"
    );
    assert!(!has(&w, &h.clone, &h.big));
}

#[test]
fn a_clone_its_own_backfill_took_over_the_cap_is_not_dropped_and_fetched_again() {
    let w = Whooper::new();
    let h = history(&w);
    // The commits and trees fit under 3/4 of the cap, and the window's 2 MB file takes it over.
    add_cache(&w, "history_days = 300\nclone_gb = 0.0015");
    let first = w.ok(&["backfill"]);
    assert!(
        first.contains("its own fetches took it over [cache] clone_gb = 0.0015, so the next backfill leaves it: raise [cache] clone_gb or lower [cache] history_days"),
        "{first}"
    );
    assert!(has(&w, &h.clone, &h.big));

    let again = w.ok(&["backfill"]);
    assert!(
        again.contains("its last backfill's own fetches took it over [cache] clone_gb = 0.0015, so it drops and fetches nothing: raise [cache] clone_gb or lower [cache] history_days"),
        "{again}"
    );
    assert!(has(&w, &h.clone, &h.big));
    let listed = w.ok(&["clean"]);
    assert!(
        listed.contains("; its own backfill took it over, so raise [cache] clone_gb or lower [cache] history_days"),
        "{listed}"
    );

    // whooper clean --yes drops it still, and the next backfill fetches the window again.
    let cleaned = w.ok(&["clean", "--yes"]);
    assert!(
        cleaned.contains("; dropped the file contents it fetched, down to"),
        "{cleaned}"
    );
    let refilled = w.ok(&["backfill"]);
    assert!(
        refilled.contains("its own fetches took it over"),
        "{refilled}"
    );

    // A file a review fetched since grows it further, which a backfill drops as before.
    let other = w.root().join("other.bin");
    fs::write(
        &other,
        incompressible()
            .iter()
            .map(|b| b ^ 0x5a)
            .collect::<Vec<u8>>(),
    )
    .unwrap();
    let blob = w.git(&h.origin, &["hash-object", "-w", other.to_str().unwrap()]);
    w.git(&h.clone, &["cat-file", "-s", &blob]);
    let dropped = w.ok(&["backfill"]);
    assert!(
        dropped.contains("so dropped the file contents it fetched"),
        "{dropped}"
    );

    // Lowering history_days, as the line says, drops it too, and fills the shorter window.
    w.set_config("history_days = 300", "history_days = 100");
    let shorter = w.ok(&["backfill"]);
    assert!(
        shorter.contains("so dropped the file contents it fetched"),
        "{shorter}"
    );
    assert!(!has(&w, &h.clone, &h.big));
}

#[test]
fn a_cap_below_the_commits_and_trees_alone_says_to_raise_it_at_every_backfill() {
    let w = Whooper::new();
    history(&w);
    add_cache(&w, "history_days = 300\nclone_gb = 0.000001");
    for _ in 0..2 {
        let line = w.ok(&["backfill"]);
        assert!(
            line.contains("its commits and trees alone take more than [cache] clone_gb = 0.000001, so raise it"),
            "{line}"
        );
        // Lowering history_days can't help, so the line doesn't say to.
        assert!(!line.contains("own fetches took it over"), "{line}");
    }
}

#[test]
fn a_backfill_holds_no_lock_reviews_and_asks_wait_for_and_says_when_origin_fails() {
    let w = Whooper::new();
    let h = history(&w);
    add_cache(&w, "history_days = 100");
    // An origin that holds each backfill request until the file ORIGIN_SLOW names exists, saying so
    // in waiting, or that answers none.
    let slow = w.root().join("slow-upload-pack");
    let (waiting, answer) = (
        w.root().join("origin-waiting"),
        w.root().join("origin-answers"),
    );
    script(
        &slow,
        &format!(
            "[ -n \"$ORIGIN_FAILS\" ] && {{ echo 'fatal: the origin is down' >&2; exit 1; }}\nif [ -n \"$ORIGIN_SLOW\" ]; then touch '{}'; while [ ! -e \"$ORIGIN_SLOW\" ]; do sleep 0.05; done; fi\nexec git upload-pack \"$@\"",
            waiting.display()
        ),
    );
    w.git(
        &h.clone,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );

    let log = w.root().join("backfill.log");
    let mut backfill = Started::spawn(
        w.command(&["backfill"])
            .env("ORIGIN_SLOW", &answer)
            .stdout(fs::File::create(&log).unwrap()),
    );
    wait_for("the backfill to ask origin", || waiting.exists());
    // The read ends while origin holds the backfill's fetch, so it waited on no lock the backfill holds.
    let mut read = Started::spawn(
        w.command(&["ask-read", "git", REPO, "log", "--format=%s", "-1"])
            .stdout(std::process::Stdio::piped()),
    );
    assert_eq!(
        ends(&mut read, 30),
        Some(0),
        "the read waited for the backfill"
    );
    let mut said = String::new();
    std::io::Read::read_to_string(&mut read.stdout.take().unwrap(), &mut said).unwrap();
    assert_eq!(said.trim(), "change");
    assert!(
        backfill.try_wait().unwrap().is_none(),
        "the backfill was still fetching"
    );
    fs::write(&answer, "").unwrap();
    assert_eq!(ends(&mut backfill, 30), Some(0));
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("fetched the 3 file versions")
    );

    commit_at(&w, &h.origin, 0, &[("b.txt", Some(b"newer b\n"))]);
    let out = w
        .command(&["backfill", "--quiet"])
        .env("ORIGIN_FAILS", "1")
        .output_locked()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with(
            "sample-org-plain-repo: couldn't reach origin, so fetched nothing: fatal: "
        ),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn whooper_run_backfills_beside_its_rounds_logs_what_it_fetched_and_stops_the_backfill_when_it_stops()
 {
    let w = Whooper::new();
    let h = history(&w);
    add_cache(&w, "history_days = 100");
    // An origin that answers a backfill's first request only after 60 seconds while ORIGIN_SLOW is set.
    let asked = w.root().join("origin-asked");
    let slow = w.root().join("slow-upload-pack");
    script(
        &slow,
        &format!(
            "[ -n \"$ORIGIN_SLOW\" ] && {{ touch '{}'; sleep 60; }}\nexec git upload-pack \"$@\"",
            asked.display()
        ),
    );
    w.git(
        &h.clone,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );

    let log = w.root().join("run.log");
    let mut run = w.start(&["run"], &log);
    let deadline = Instant::now() + Duration::from_secs(30);
    // Without ORIGIN_SLOW, whooper run's backfill fetches at once.
    while !fs::read_to_string(&log).unwrap_or_default().contains(
        " backfill sample-org-plain-repo: fetched the 3 file versions the last 100 days of the default branch hold that it lacked",
    ) {
        assert!(Instant::now() < deadline, "{}", fs::read_to_string(&log).unwrap());
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc::kill(run.id() as i32, libc::SIGTERM) };
    assert_eq!(ends(&mut run, 20), Some(130));

    // A stop while the backfill waits for the origin stops the backfill too; Whooper's drop fails the
    // test on any process left running.
    commit_at(&w, &h.origin, 0, &[("b.txt", Some(b"newer b\n"))]);
    let mut run = Started::spawn(
        w.command(&["run"])
            .env("ORIGIN_SLOW", "1")
            .stdout(fs::File::create(&log).unwrap())
            .stderr(std::process::Stdio::null()),
    );
    while !asked.exists() {
        assert!(
            Instant::now() < deadline + Duration::from_secs(30),
            "no backfill"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc::kill(run.id() as i32, libc::SIGTERM) };
    assert_eq!(ends(&mut run, 20), Some(130));
}

#[test]
fn a_backfill_first_packs_the_one_file_packs_gits_own_fetches_leave_as_gc_would() {
    let w = Whooper::new();
    let h = history(&w);
    add_cache(&w, "history_days = 100");
    w.git(&h.clone, &["config", "gc.autoPackLimit", "3"]);
    let packs = || {
        fs::read_dir(h.clone.join(".git/objects/pack"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "pack")
            })
            .count()
    };
    // Each read of a missing file fetches it into a pack of its own.
    for blob in [&h.old_a, &h.middle_a, &h.big] {
        w.git(&h.clone, &["cat-file", "-s", blob]);
    }
    assert_eq!(packs(), 4);
    let out = w.ok(&["backfill"]);
    assert!(out.contains("fetched the 3 file versions"), "{out}");
    // gc's one pack, and the backfill's batch.
    assert_eq!(packs(), 2, "{out}");
    assert!(has(&w, &h.clone, &h.old_a) && has(&w, &h.clone, &h.new_a));
}
