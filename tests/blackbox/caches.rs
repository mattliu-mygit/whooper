//! Black-box tests of Whooper's caches (src/cache.rs): whooper status, reviews, and show print the same
//! with them as without, a cached value goes as soon as a file it came from changes, a damaged cache, a
//! new build's values but the indexes, and a new cache layout read as empty, and whooper cache clear
//! deletes them.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::common::*;
use serde_json::{Value, json};

/// The ID of a run of PR pr that started minutes ago, which whooper status lists.
fn recent(minutes: i64, pr: i64) -> String {
    let started = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::from_mins(minutes))
        .unwrap();
    format!("{}-{pr}", started.strftime("%Y%m%dT%H%M%SZ"))
}

fn cache_folder(w: &Whooper) -> PathBuf {
    w.root().join("cache/whooper/derived")
}

/// The index of run summaries in w's cache folder, which keeps its indexes in index/.
fn runs_index(w: &Whooper) -> PathBuf {
    fsx_entries(&cache_folder(w).join("index"))
        .into_iter()
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("runs-")
        })
        .expect("a runs index")
}

fn fsx_entries(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .map(|l| l.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default()
}

/// What args print with the cache as it is, and then with none, after whooper cache clear.
fn both(w: &Whooper, args: &[&str]) -> (String, String) {
    let cached = w.ok(args);
    w.ok(&["cache", "clear"]);
    (cached, w.ok(args))
}

/// Rewrites path with text, which must be as long as what it holds, and sets its access and
/// modification times back to what they were, as a rewrite within the same nanosecond would leave
/// them.
fn rewrite_in_place(path: &Path, text: &str) {
    let before = fs::metadata(path).unwrap();
    assert_eq!(before.len() as usize, text.len(), "{}", path.display());
    fs::write(path, text).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            fs::FileTimes::new()
                .set_accessed(before.accessed().unwrap())
                .set_modified(before.modified().unwrap()),
        )
        .unwrap();
    let after = fs::metadata(path).unwrap();
    assert_eq!(
        (after.len(), after.modified().unwrap()),
        (before.len(), before.modified().unwrap())
    );
}

/// Review runs of each kind whooper status tells apart: reviewed, failed, waiting, not reviewed,
/// parked, removed, submitted, carried forward, and running, each of its own PR, with a record of
/// one PR's newer head under prs/.
fn runs(w: &Whooper) -> Vec<PathBuf> {
    let nit = findings(vec![finding("1", "include")], "approve_once_ci_passes");
    let mut made = vec![];
    for (i, kind) in [
        "reviewed",
        "failed",
        "waiting",
        "not-reviewed",
        "parked",
        "removed",
        "submitted",
        "rebased",
        "running",
    ]
    .iter()
    .enumerate()
    {
        let pr = 20 + i as i64;
        let run = w.finished_run(
            &recent(60 - i as i64, pr),
            "example-org/example-repo",
            pr,
            nit.clone(),
        );
        fs::write(
            run.join("github.json"),
            json!({"pr": {"title": "Old title", "author": "alice"}}).to_string(),
        )
        .unwrap();
        match *kind {
            "failed" => {
                fs::write(run.join("failure.txt"), "the setup script failed\n").unwrap();
                fs::write(
                    run.join("failure.json"),
                    json!({"id": "setup_failed", "summary": "The repo's setup script failed", "scope": "all"}).to_string(),
                )
                .unwrap();
            }
            "waiting" => fs::write(
                run.join("waiting.json"),
                json!({"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"}).to_string(),
            )
            .unwrap(),
            "not-reviewed" => fs::write(
                run.join("findings.json"),
                json!({"status": "skipped", "skip_reason": "Only a version bump.", "findings": [],
                       "approval": {"verdict": "approve_once_ci_passes", "reason": "Nothing to read."}})
                .to_string(),
            )
            .unwrap(),
            "parked" => park(&run),
            "removed" => remove(&run),
            "submitted" => fs::write(
                run.join("submit.json"),
                json!({"status": "posted", "request": {"event": "APPROVE"}}).to_string(),
            )
            .unwrap(),
            "rebased" => fs::write(
                run.join("rebased.json"),
                json!({"head_sha": "c".repeat(40), "from": "a".repeat(40), "by": "sync"}).to_string(),
            )
            .unwrap(),
            _ => {}
        }
        made.push(run);
    }
    let record = w.state.join("prs/example-org-example-repo-20");
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join(format!("{}.first_review.json", "d".repeat(40))),
        json!({"status": "done", "started_at": "2031-07-27T01:02:46+00:00"}).to_string(),
    )
    .unwrap();
    made
}

/// Holds the PR lock of run for a live whooper-review, which makes it a running review.
fn running(w: &Whooper, run: &Path) -> Holder {
    let holder = w.holder("whooper-review");
    let lock = w.state.join("locks/example-org-example-repo-28");
    w.hold(&lock, holder.id());
    fs::write(
        lock.join("run_id"),
        run.file_name().unwrap().to_string_lossy().as_ref(),
    )
    .unwrap();
    holder
}

fn status_reviews(w: &Whooper) -> Value {
    let status: Value = serde_json::from_str(&w.ok(&["status", "--reviews"])).unwrap();
    status["reviews"].clone()
}

#[test]
fn status_and_reviews_print_the_same_with_the_cache_as_without_and_the_cache_saves_reading_the_runs()
 {
    let w = Whooper::new();
    let made = runs(&w);
    let _review = running(&w, &made[8]);
    let since = jiff::Zoned::now().date().to_string();
    for args in [
        vec!["status"],
        vec!["status", "--reviews"],
        vec!["reviews"],
        vec!["reviews", "--since", &since],
    ] {
        // The first run fills the cache, and the second reads it.
        let (first, uncached) = both(&w, &args);
        let (second, _) = both(&w, &args);
        assert_eq!(first, uncached, "{args:?}");
        assert_eq!(second, uncached, "{args:?}");
    }
    let reviews = status_reviews(&w);
    let outcomes: Vec<&str> = reviews
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(
        outcomes,
        [
            "running", "reviewed", "reviewed", "reviewed", "reviewed", "reviewed", "waiting",
            "failed", "reviewed"
        ]
    );
    // The cache is what status reads: a title changed in it, with the stamps it was saved with, shows.
    let index = runs_index(&w);
    let mut saved = read_json(&index);
    let first = made[0].file_name().unwrap().to_string_lossy().into_owned();
    saved["folders"][&first]["value"]["title"] = json!("From the cache");
    fs::write(&index, saved.to_string()).unwrap();
    assert_eq!(status_reviews(&w)[8]["title"], "From the cache");
    // A new build of Whooper keeps the summaries, whose index names the version of what they hold,
    // so the first command after an update reads no run again.
    let build = fs::read_to_string(cache_folder(&w).join("BUILD")).unwrap();
    let layout = build.split(' ').next().unwrap();
    fs::write(
        cache_folder(&w).join("BUILD"),
        format!("{layout} an older build"),
    )
    .unwrap();
    assert_eq!(status_reviews(&w)[8]["title"], "From the cache");
    // A new layout of the cache folder empties it, the summaries too.
    fs::write(cache_folder(&w).join("BUILD"), "0 an older build").unwrap();
    assert_eq!(status_reviews(&w)[8]["title"], "Old title");
    assert!(!read_json(&runs_index(&w))["folders"][&first]["value"].is_null());
    // A damaged index reads as empty, and the next command writes it whole.
    fs::write(runs_index(&w), "{\"key\": ").unwrap();
    let (cached, uncached) = both(&w, &["status", "--reviews"]);
    assert_eq!(cached, uncached);
    assert!(
        read_json(&runs_index(&w))["folders"]
            .as_object()
            .unwrap()
            .len()
            >= made.len()
    );
    // whooper cache clear deletes it all.
    assert_eq!(
        w.ok(&["cache", "clear"]),
        format!("Deleted {}\n", cache_folder(&w).display())
    );
    assert!(!cache_folder(&w).exists());
    assert_eq!(w.ok(&["status", "--reviews"]), uncached);
}

#[test]
fn a_change_to_any_file_a_run_summary_comes_from_shows_at_once_even_at_the_same_size_and_modification_time()
 {
    let w = Whooper::new();
    let made = runs(&w);
    let run = &made[0];
    let review = |w: &Whooper| status_reviews(w)[8].clone();
    let mut last = review(&w);
    let mut check = |change: &dyn Fn(), field: &str, want: Value| {
        // Fill the cache, change one file, and read again.
        review(&w);
        change();
        let (cached, uncached) = both(&w, &["status", "--reviews"]);
        assert_eq!(cached, uncached, "{field}");
        let now = review(&w);
        assert_eq!(now[field], want, "{field}");
        assert_ne!(now, last, "{field}");
        last = now;
    };
    let findings_path = run.join("findings.json");
    let text = fs::read_to_string(&findings_path).unwrap();
    check(
        &|| rewrite_in_place(&findings_path, &text.replace("\"nit\"", "\"bug\"")),
        "safe_to_approve",
        json!(false),
    );
    let github = run.join("github.json");
    let text = fs::read_to_string(&github).unwrap();
    check(
        &|| rewrite_in_place(&github, &text.replace("Old title", "New title")),
        "title",
        json!("New title"),
    );
    let patch = run.join("diff.patch");
    let text = fs::read_to_string(&patch).unwrap();
    check(
        &|| rewrite_in_place(&patch, &text.replace(" one\n", "-one\n")),
        "deletions",
        json!(1),
    );
    let item = run.join("run.json");
    let text = fs::read_to_string(&item).unwrap();
    check(
        &|| rewrite_in_place(&item, &text.replace(&"a".repeat(40), &"e".repeat(40))),
        "head_sha",
        json!("e".repeat(40)),
    );
    check(
        &|| {
            fs::write(
                run.join("rebased.json"),
                json!({"head_sha": "f".repeat(40)}).to_string(),
            )
            .unwrap()
        },
        "rebased",
        json!({"head_sha": "f".repeat(40)}),
    );
    check(
        &|| {
            fs::write(
                run.join("submit.json"),
                json!({"status": "posted", "request": {"event": "COMMENT"}}).to_string(),
            )
            .unwrap()
        },
        "needs_you",
        json!(false),
    );
    check(&|| remove(run), "removed_by_user", json!(true));
    check(
        &|| fs::write(run.join("failure.txt"), "the review failed\n").unwrap(),
        "outcome",
        json!("failed"),
    );
    check(
        &|| {
            fs::write(run.join("failure.json"), json!({"id": "time_limit", "summary": "The review ran past its time limit", "scope": "pr"}).to_string()).unwrap()
        },
        "cause",
        json!({"id": "time_limit", "summary": "The review ran past its time limit", "scope": "pr"}),
    );
    check(
        &|| {
            fs::write(run.join("waiting.json"), json!({"id": "docker_unavailable", "summary": "Docker isn't running", "scope": "all"}).to_string()).unwrap()
        },
        "outcome",
        json!("waiting"),
    );
    // A newer record of the PR's head under prs/.
    let records = w.state.join("prs/example-org-example-repo-20");
    check(
        &|| {
            fs::write(
                records.join(format!("{}.first_review.json", "9".repeat(40))),
                json!({"status": "running", "started_at": "2032-01-01T00:00:00+00:00"}).to_string(),
            )
            .unwrap()
        },
        "pr_head_sha",
        json!("9".repeat(40)),
    );
}

#[test]
fn a_review_that_rewrites_its_files_while_status_reads_them_leaves_no_stale_summary() {
    let w = Whooper::new();
    let made = runs(&w);
    let findings_path = made[0].join("findings.json");
    let text = fs::read_to_string(&findings_path).unwrap();
    let other = text.replace("\"nit\"", "\"bug\"");
    let path = findings_path.clone();
    let writer = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_millis(1500);
        let mut i = 0;
        while Instant::now() < end {
            // Rewritten in place, as an agent writes it, and truncated for a moment each time.
            fs::write(&path, if i % 2 == 0 { &other } else { &text }).unwrap();
            i += 1;
        }
    });
    while !writer.is_finished() {
        w.ok(&["status", "--reviews"]);
    }
    writer.join().unwrap();
    let (cached, uncached) = both(&w, &["status", "--reviews"]);
    assert_eq!(cached, uncached);
}

/// A clone of sample-org/plain-repo whose last three commits each change a.go and b.go, and a
/// finished review of PR 12 whose diff changes a.go, at that history's head; the run's ID.
fn co_change_run(w: &Whooper, merge_base: Option<&str>) -> (String, PathBuf) {
    let origin = w.root().join("origin");
    fs::create_dir_all(&origin).unwrap();
    w.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
    for n in 0..3 {
        fs::write(origin.join("a.go"), format!("package a // {n}\n")).unwrap();
        fs::write(origin.join("b.go"), format!("package b // {n}\n")).unwrap();
        w.git(&origin, &["add", "."]);
        w.git(
            &origin,
            &["commit", "--quiet", "-m", &format!("change {n}")],
        );
    }
    let head = w.git(&origin, &["rev-parse", "HEAD"]);
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    w.git(
        &w.root(),
        &[
            "clone",
            "--quiet",
            "--no-checkout",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let run_id = recent(1, 12);
    let run = w.finished_run(
        &run_id,
        "sample-org/plain-repo",
        12,
        findings(vec![], "approve_once_ci_passes"),
    );
    let mut item = read_json(&run.join("run.json"));
    item["merge_base"] = json!(merge_base.unwrap_or(&head));
    fs::write(run.join("run.json"), item.to_string()).unwrap();
    fs::write(
        run.join("diff.patch"),
        "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -1,1 +1,1 @@\n-package a // 2\n+package a // 3\n",
    )
    .unwrap();
    (run_id, clone)
}

fn co_change(w: &Whooper, run_id: &str) -> Value {
    serde_json::from_str::<Value>(&w.ok(&["show", run_id])).unwrap()["co_change"].clone()
}

#[test]
fn show_reads_a_commits_history_for_the_files_that_change_together_once_and_never_saves_a_failed_read()
 {
    let w = Whooper::new();
    let (run_id, clone) = co_change_run(&w, None);
    let together = json!([{"path": "b.go", "partner": "a.go", "ratio": 1.0, "commits": 3}]);
    // Without the clone, git fails, which saves nothing: the next show reads the history once there.
    let moved = w.root().join("moved-clone");
    fs::rename(&clone, &moved).unwrap();
    assert_eq!(co_change(&w, &run_id), json!([]));
    fs::rename(&moved, &clone).unwrap();
    let (cached, uncached) = both(&w, &["show", &run_id]);
    assert_eq!(cached, uncached);
    assert_eq!(co_change(&w, &run_id), together);
    // The history of a commit named by its full hash cannot change, so show reads it no more: with
    // the clone gone, it still knows.
    fs::remove_dir_all(&clone).unwrap();
    assert_eq!(co_change(&w, &run_id), together);
    // A merge base named any other way, which a fetch could move, is read each time.
    let w = Whooper::new();
    let (run_id, clone) = co_change_run(&w, Some("main"));
    assert_eq!(co_change(&w, &run_id), together);
    fs::remove_dir_all(&clone).unwrap();
    assert_eq!(co_change(&w, &run_id), json!([]));
}
