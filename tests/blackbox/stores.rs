//! Dependency stores (src/stores.rs): a repo whose environment file names a `store` gets a snapshot of
//! its default branch after the store's setup, which a review whose lockfiles match starts from
//! instead of running the repo's setup, checking out the head and the merge base over it.
//!
//! The provider is whooper-fake-provider, as in env_reviews.rs; origin's default branch is the PR's
//! merge base.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use crate::env_reviews::{
    GO_MOD, OnProvider, PRICES, PRICES_PR, agent, environment, environment_path, reviewed, rooted,
};
use eevee_sandbox::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";

/// The environment file: the review's own setup leaves deps.txt saying so; the store's setup says it
/// ran, with EEVEE_STORE, and installs head/installed.txt, a file git doesn't track, and
/// head/app/deps/one.txt, in a folder the store keeps as an archive.
pub(crate) fn with_store(invalidate: &[&str]) -> Value {
    let mut env = environment(
        "echo by-review > deps.txt; echo \"${WHOOPER_STORE_COMMIT:-none}\" > store-commit.txt; echo 'The review set up.'",
        "true",
    );
    env["store"] = json!({
        "setup": "echo \"store setup ran with EEVEE_STORE=$EEVEE_STORE\"; echo installed > head/installed.txt; mkdir -p head/app/deps && echo packed > head/app/deps/one.txt",
        "lockfiles": ["**/deps.lock"],
        "invalidate": invalidate,
        "archive": ["head/app/deps", "missing"],
    });
    env
}

fn store_pr(head: &[(&str, &str)], invalidate: &[&str]) -> OnProvider {
    let base = [
        ("a.txt", "1\n"),
        ("app/deps.lock", "v1\n"),
        ("db/1.sql", "x\n"),
    ];
    OnProvider::of(&base, head, Some(with_store(invalidate)))
}

pub(crate) fn stores(p: &OnProvider) -> Vec<Value> {
    fs::read_to_string(p.w.root().join("eevee/stores/index.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["stores"].as_array().cloned())
        .unwrap_or_default()
}

pub(crate) fn build(p: &OnProvider) -> Value {
    let out = p
        .whooper(&["eevee-env", "store", "build", REPO])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let built = stores(p);
    assert_eq!(built.len(), 1, "{built:?}");
    built[0].clone()
}

/// The agent writes what the environment holds: the store's installed file, the head's and the
/// merge base's a.txt, and what git says differs between them.
fn seeing(p: &OnProvider) {
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "cat \"$FAKE_PROVIDER_ROOT/workspace/head/app/deps/one.txt\" > '{fakes}/seen-packed' 2>/dev/null; git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD\" status --porcelain --untracked-files=all > '{fakes}/seen-status'; cat \"$FAKE_PROVIDER_ROOT/workspace/head/installed.txt\" \"$FAKE_PROVIDER_ROOT/workspace/deps.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD/a.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE/a.txt\" > '{fakes}/seen' 2>/dev/null; git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD\" diff --stat HEAD \"$(git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE\" rev-parse HEAD)\" > '{fakes}/seen-diff'; w=\"$FAKE_PROVIDER_ROOT/workspace\"; {{ ls \"$w\"/.whooper-store/deps.tar.* >/dev/null 2>&1 && echo tar; [ -e \"$w/head/app/deps\" ] && echo deps-folder; [ -f \"$w/deps.txt\" ] && echo deps.txt; cat \"$w/store-commit.txt\" 2>/dev/null; }} > '{fakes}/seen-workspace';"
        ),
    );
}

/// The creates sent, without the review's sandbox asked for early from the newest store, which
/// a review that doesn't start from that store deletes: checks there was one, from snapshot.
fn without_early(created: Vec<Value>, snapshot: &str) -> Vec<Value> {
    let early = |c: &Value| {
        c["idempotency_key"]
            .as_str()
            .unwrap()
            .contains("-sandbox-early-")
    };
    let asked: Vec<&Value> = created.iter().filter(|c| early(c)).collect();
    assert_eq!(asked.len(), 1, "{created:?}");
    assert_eq!(asked[0]["from_snapshot"], snapshot);
    assert_eq!(asked[0]["labels"]["phase"], "sandbox");
    created.into_iter().filter(|c| !early(c)).collect()
}

/// The archive of a store's folders in the snapshot kept: eevee-env compresses it with zstd when
/// the environment has it, else with gzip.
fn archive(kept: &Path) -> PathBuf {
    ["deps.tar.zst", "deps.tar.gz"]
        .iter()
        .map(|name| kept.join(".eevee-store").join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no archive in {}", kept.display()))
}

/// The paths a compressed archive holds, one a line.
fn listed(archive: &Path) -> String {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("case $1 in *.zst) zstd -q -d -c \"$1\" ;; *) gzip -d -c \"$1\" ;; esac | tar -tf -")
        .arg("sh")
        .arg(archive)
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn seen(p: &OnProvider) -> String {
    fs::read_to_string(p.w.fakes.join("seen")).unwrap_or_default()
}

#[test]
fn a_review_whose_lockfiles_match_a_store_starts_from_it_without_a_setup() {
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    let origin = p.w.root().join("origin");
    let main = p.w.git(&origin, &["rev-parse", "main"]);

    // The build: one environment of its own, labelled as a store's, from no snapshot, with the
    // default branch checked out alone, and the store's setup run there with EEVEE_STORE.
    let store = build(&p);
    assert_eq!(store["commit"], main.as_str());
    assert_eq!(store["repo"], REPO);
    assert_eq!(store["provider"], "fake");
    assert_eq!(store["lockfiles"].as_object().unwrap().len(), 1, "{store}");
    assert!(
        store["setup_output"]
            .as_str()
            .unwrap()
            .contains("store setup ran with EEVEE_STORE=1"),
        "{store}"
    );
    let created = p.sent("create");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["from_snapshot"], Value::Null);
    assert_eq!(created[0]["labels"]["job"], "store");
    assert_eq!(
        created[0]["definition"]["network"],
        json!({"mode": "allow", "hosts": ["proxy.golang.org"]})
    );
    assert_eq!(
        created[0]["definition"]["secrets"],
        json!(["GITHUB_READ_TOKEN"])
    );
    let snapshot = store["snapshot"].as_str().unwrap().to_string();
    let kept = p.w.root().join("provider/snapshots").join(&snapshot);
    assert!(kept.join("head/installed.txt").is_file());
    assert!(!kept.join("base").exists());
    // The archived folders are one compressed tar, which each environment unpacks; a folder the
    // setup didn't make is left out.
    assert!(!kept.join("head/app/deps").exists());
    assert!(listed(&archive(&kept)).contains("head/app/deps/"));
    assert_eq!(
        fs::read_to_string(kept.join(".eevee-store/deps.path")).unwrap(),
        "head/app/deps\n"
    );
    assert_eq!(p.left().0, Vec::<String>::new());

    // The review: one environment, its sandbox, which the agent uses, from the store, with the
    // head and the merge base checked out over it; no setup and no snapshot of its own.
    seeing(&p);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("store: hit, the store of"), "{err}");
    assert_eq!(seen(&p), "installed\n2\n1\n");
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("seen-packed")).unwrap(),
        "packed\n"
    );
    // git sees neither the unpacked folder nor the setup's file as the PR's.
    let status = fs::read_to_string(p.w.fakes.join("seen-status")).unwrap();
    assert!(!status.contains("deps"), "{status}");
    assert!(
        fs::read_to_string(p.w.fakes.join("seen-diff"))
            .unwrap()
            .contains("a.txt | 2 +-")
    );
    let created = p.sent("create");
    assert_eq!(created.len(), 2, "{created:?}");
    assert_eq!(created[1]["from_snapshot"], snapshot.as_str());
    assert_eq!(created[1]["labels"]["phase"], "sandbox");
    // It is the one asked for as the review started, before the fetch.
    assert!(
        created[1]["idempotency_key"]
            .as_str()
            .unwrap()
            .contains("-sandbox-early-"),
        "{created:?}"
    );
    assert_eq!(p.sent("snapshot").len(), 1);
    // The sandbox, which lives the whole review, unpacks the store's archives and the merge base
    // in memory when the archives take at most a quarter of its 32 GiB, else on its disk, in
    // /var/tmp, leaving its memory to the builds.
    let checkouts: Vec<String> = p
        .sent("exec")
        .iter()
        .filter_map(|e| e["argv"][2].as_str().map(str::to_string))
        .filter(|script| script.contains("\nset -- '"))
        .collect();
    assert_eq!(checkouts.len(), 1, "{checkouts:?}");
    assert!(
        checkouts[0].contains(" -le 8388608 ] 2>/dev/null; then memory=memory\nelse EEVEE_SHM=${FAKE_PROVIDER_ROOT-}/var/tmp; fi\nset -- ")
            && checkouts[0].contains(" $memory\n"),
        "{}",
        checkouts[0]
    );
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["store"]["hit"], true, "{place}");
    assert_eq!(place["store"]["snapshot"], snapshot.as_str());
    assert!(place["snapshot"].is_null(), "{place}");
    assert_eq!(place["ran"]["setup"], "store", "{place}");
    let setup = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(setup.contains("started from a dependency store"), "{setup}");
    assert!(
        setup.contains("store setup ran with EEVEE_STORE=1"),
        "{setup}"
    );
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("store setup ran with EEVEE_STORE=1"),
        "{prompt}"
    );
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(log.contains("started from a dependency store"), "{log}");
    // Whooper told eevee it used the store.
    let usage = read_json(&p.w.root().join("eevee/stores/usage/whooper.json"));
    assert!(usage["used"][snapshot.as_str()].as_i64() >= store["built_at"].as_i64());

    // whooper clean and the review's end leave the store, which the index keeps.
    let out = p.whooper(&["clean", "--yes"]).output_locked().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(p.left(), (vec![], vec![snapshot.clone()]));
    assert_eq!(stores(&p).len(), 1);

    let out = p.whooper(&["store", "status"]).output_locked().unwrap();
    let status = String::from_utf8_lossy(&out.stdout);
    assert!(
        status.contains(&format!("store of {}", &main[..12])),
        "{status}"
    );
    assert!(
        status.contains("sample-org/plain-repo: 1 of 1 started from a store"),
        "{status}"
    );
}

#[test]
fn a_pr_that_changes_a_lockfile_or_an_invalidated_file_tops_up_the_newest_store_saying_why() {
    for (head, why) in [
        (
            vec![("a.txt", "2\n"), ("app/deps.lock", "v2\n")],
            "store: near miss, app/deps.lock changed",
        ),
        (
            vec![("a.txt", "2\n"), ("db/1.sql", "y\n")],
            "store: near miss, db/1.sql changed, which the store's invalidate rules out",
        ),
    ] {
        let p = store_pr(&head, &["db/**"]);
        let store = build(&p);
        let snapshot = store["snapshot"].as_str().unwrap().to_string();
        seeing(&p);
        let out = p.review();
        let run = reviewed(&out);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(why), "{err}");
        assert!(err.contains("(topped up in "), "{err}");
        // The review's own setup ran on top of the store, from its snapshot, and the agent from
        // the review's snapshot, which keeps the store's folders as archives, unpacked again.
        assert_eq!(seen(&p), "installed\nby-review\n2\n1\n");
        assert_eq!(
            fs::read_to_string(p.w.fakes.join("seen-packed")).unwrap(),
            "packed\n"
        );
        let status = fs::read_to_string(p.w.fakes.join("seen-status")).unwrap();
        assert!(!status.contains("app/deps/"), "{status}");
        // The merge base's worktree, made in the setup's environment, works in the agent's.
        let diff = fs::read_to_string(p.w.fakes.join("seen-diff")).unwrap();
        assert!(
            diff.contains("a.txt ") && diff.contains("2 files changed"),
            "{diff:?}"
        );
        let created = without_early(p.sent("create"), &snapshot);
        assert_eq!(created.len(), 3, "{created:?}");
        assert_eq!(created[1]["from_snapshot"], snapshot.as_str());
        assert_eq!(created[1]["labels"]["phase"], "setup");
        let place = read_json(&run.join("run.json"))["place"].clone();
        assert_eq!(place["store"]["hit"], false, "{place}");
        assert_eq!(place["store"]["near"], true, "{place}");
        assert!(place["store"]["topped_up_seconds"].is_u64(), "{place}");
        assert!(
            place["store"]["line"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{why} (topped up in ")),
            "{place}"
        );
        // The sandbox started from the review's own snapshot, which kept the store's folders as
        // archives and what the setup added, and which the review deleted as it ended.
        let own = created[2]["from_snapshot"].as_str().unwrap();
        assert_ne!(own, snapshot);
        assert_eq!(place.get("snapshot"), None, "{place}");
        assert_eq!(p.left(), (vec![], vec![snapshot.clone()]));
        // The setup got the store's commit.
        assert_eq!(
            fs::read_to_string(p.w.fakes.join("seen-workspace")).unwrap(),
            format!(
                "tar\ndeps-folder\ndeps.txt\n{}\n",
                store["commit"].as_str().unwrap()
            )
        );
        // The store itself is never written.
        let shared = p.w.root().join("provider/snapshots").join(&snapshot);
        assert!(!shared.join("deps.txt").exists());
        let log = fs::read_to_string(run.join("log.md")).unwrap();
        assert!(
            log.contains("so the repo's setup ran on top of the newest"),
            "{log}"
        );
        let out = p.whooper(&["store", "status"]).output_locked().unwrap();
        let status = String::from_utf8_lossy(&out.stdout);
        assert!(
            status.contains("0 of 1 started from a store, 1 topped one up"),
            "{status}"
        );
    }
}

#[test]
fn a_setup_that_fails_on_top_of_the_store_runs_again_from_the_image() {
    let p = store_pr(&[("a.txt", "2\n"), ("app/deps.lock", "v2\n")], &[]);
    let snapshot = build(&p)["snapshot"].as_str().unwrap().to_string();
    // The review's setup refuses what the store installed, as one that makes a data folder would.
    let mut env = with_store(&[]);
    env["setup"] = json!(
        "if [ -e head/installed.txt ]; then echo 'already there' >&2; exit 3; fi; echo by-review > deps.txt"
    );
    fs::write(environment_path(&p.w), env.to_string()).unwrap();
    seeing(&p);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("store: the top-up failed, so the setup runs from the image"),
        "{err}"
    );
    assert_eq!(seen(&p), "by-review\n2\n1\n");
    let created = without_early(p.sent("create"), &snapshot);
    assert_eq!(created.len(), 4, "{created:?}");
    assert_eq!(created[2]["from_snapshot"], Value::Null);
    // The top-up's environment has a key of its own, which the setup from the image doesn't reuse.
    let key = |c: &Value| c["idempotency_key"].as_str().unwrap().to_string();
    assert!(
        key(&created[1]).contains("-setup-near-"),
        "{}",
        key(&created[1])
    );
    assert_ne!(key(&created[1]), key(&created[2]));
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert!(place["store"]["top_up_failed"].is_string(), "{place}");
    assert!(place["snapshot_archives"].is_null(), "{place}");
    assert!(run.join("setup-top-up.log").is_file());
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(log.contains("failed on top of the newest"), "{log}");
    assert_eq!(p.left().0, Vec::<String>::new());
}

#[test]
fn a_store_of_another_image_leaves_the_review_to_set_up_from_the_image() {
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    build(&p);
    // Another image is another recipe, whose store isn't built yet, and one whose work can't
    // start from the earlier recipe's store.
    let mut env = with_store(&[]);
    env["image"] = json!("registry.example.com/whooper-review:2");
    fs::write(environment_path(&p.w), env.to_string()).unwrap();
    seeing(&p);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "store: miss, no store matches the environment file's image, setup, and lockfiles yet"
        ),
        "{err}"
    );
    assert_eq!(seen(&p), "by-review\n2\n1\n");
    let created = p.sent("create");
    assert_eq!(created[1]["from_snapshot"], Value::Null);
    let log = fs::read_to_string(run.join("log.md")).unwrap();
    assert!(log.contains("No dependency store fit this review"), "{log}");
}

#[test]
fn a_store_that_prunes_drops_what_no_review_runs_before_archiving() {
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    let mut env = with_store(&[]);
    env["store"]["setup"] = json!(
        "mkdir -p head/app/deps/pkg/__tests__ && echo kept > head/app/deps/pkg/index.js && echo map > head/app/deps/pkg/index.js.map && echo t > head/app/deps/pkg/__tests__/a.js"
    );
    env["store"]["prune"] = json!(true);
    fs::write(environment_path(&p.w), env.to_string()).unwrap();
    let store = build(&p);
    let kept =
        p.w.root()
            .join("provider/snapshots")
            .join(store["snapshot"].as_str().unwrap());
    let listed = listed(&archive(&kept));
    assert!(listed.contains("deps/pkg/index.js\n"), "{listed}");
    assert!(!listed.contains("index.js.map"), "{listed}");
    assert!(!listed.contains("__tests__"), "{listed}");
}

#[test]
fn a_review_of_a_repo_without_a_built_store_says_none_is_built_yet() {
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    seeing(&p);
    let out = p.review();
    reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("store: miss, none is built yet"), "{err}");
}

#[test]
fn the_steps_that_run_the_prs_code_check_out_over_the_store_too() {
    let base = [
        ("go.mod", GO_MOD),
        ("go.sum", ""),
        ("prices/prices.go", PRICES),
    ];
    let p = OnProvider::of(
        &base,
        &[
            ("go.mod", GO_MOD),
            ("go.sum", ""),
            ("prices/prices.go", PRICES_PR),
        ],
        None,
    );
    let mut env = environment("echo by-review > deps.txt", "true");
    env["store"] = json!({"setup": "echo installed > head/installed.txt", "lockfiles": ["go.sum"]});
    fs::write(environment_path(&p.w), env.to_string()).unwrap();
    rooted(&p);
    build(&p);
    let root = p.w.root().display().to_string();
    let request = json!({"package": "prices",
        "functions": [{"name": "Clamp", "path": "prices/prices.go", "line": 4}],
        "inputs": [{"function": "Clamp", "input": "150"}]});
    fs::write(p.w.fakes.join("examples.json"), request.to_string()).unwrap();
    fs::write(
        p.w.fakes.join("whooper_examples_test.go"),
        "package prices\n",
    )
    .unwrap();
    agent(
        &p.w,
        "cp \"${0%/*}/examples.json\" \"${0%/*}/whooper_examples_test.go\" \"$run/\";",
    );
    // go in the step's environment answers what Clamp returns by the checkout's prices.go, which
    // tells the head's from the merge base's, and says whether the store's file is beside it.
    p.w.fake(
        "go",
        &format!(
            r#"case "$*" in
  'env GOWORK GOVERSION') echo; echo go1.21.0; exit ;;
  'env GOVERSION') echo go1.21.0; exit ;;
  'env GOMODCACHE') echo /workspace/go/mod; exit ;;
esac
if grep -q 'return 100' prices.go; then r=100; else r=150; fi
[ -f "$FAKE_PROVIDER_ROOT/workspace/head/installed.txt" ] && echo installed >> '{root}/step-saw'
echo '{{"Action":"run","Test":"TestWhooperExamples","Package":"example.com/shop/prices"}}'
printf '{{"Action":"output","Test":"TestWhooperExamples","Package":"example.com/shop/prices","Output":"{{\\"function\\":\\"Clamp\\",\\"input\\":\\"150\\",\\"result\\":%s}}\\n"}}\n' "$r"
echo '{{"Action":"pass","Test":"TestWhooperExamples","Package":"example.com/shop/prices"}}'"#
        ),
    );
    let out = p.review();
    let run = reviewed(&out);
    let examples = read_json(&run.join("examples.json"));
    assert_eq!(examples["rows"][0]["before"], "150", "{examples}");
    assert_eq!(examples["rows"][0]["after"], "100", "{examples}");
    assert!(
        fs::read_to_string(p.w.root().join("step-saw"))
            .unwrap_or_default()
            .contains("installed")
    );
    let snapshot = stores(&p)[0]["snapshot"].clone();
    let created = p.sent("create");
    for c in &created[1..] {
        assert_eq!(c["from_snapshot"], snapshot, "{c}");
    }
    let puts: Vec<Value> = p
        .sent("put")
        .into_iter()
        .filter(|put| put["path"] == "/workspace/.whooper-store-pack")
        .collect();
    assert!(!puts.is_empty());
    assert_eq!(p.left().0, Vec::<String>::new());
}

/// Waits up to a minute for the index to hold n stores.
fn wait_for_stores(p: &OnProvider, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while stores(p).len() < n || building(p) {
        assert!(
            Instant::now() < deadline,
            "{:?} {}",
            stores(p),
            fs::read_to_string(build_log(p)).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn build_log(p: &OnProvider) -> PathBuf {
    p.w.root()
        .join("eevee/stores/repos/sample-org/plain-repo/build.log")
}

fn building(p: &OnProvider) -> bool {
    let out = p.whooper(&["store", "status"]).output_locked().unwrap();
    String::from_utf8_lossy(&out.stdout).contains("building")
}

fn commit_on_main(origin: &Path, p: &OnProvider, file: &str, text: &str) {
    fs::write(origin.join(file), text).unwrap();
    p.w.git(origin, &["commit", "--quiet", "-am", "main moves"]);
}

#[test]
fn a_sync_builds_a_store_when_the_default_branchs_lockfiles_match_none() {
    let p = store_pr(&[("a.txt", "2\n")], &["db/**"]);
    let origin = p.w.root().join("origin");
    let sync = || {
        let out = p.whooper(&["store", "sync"]).output_locked().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let said = sync();
    assert!(
        said.contains("sample-org/plain-repo: started a build of its store at")
            && said.contains("as it has none of its recipe"),
        "{said}"
    );
    wait_for_stores(&p, 1);
    let said = sync();
    assert!(
        said.contains("matches the default branch's lockfiles"),
        "{said}"
    );

    // A commit that changes no lockfile builds nothing; one that does builds again.
    commit_on_main(&origin, &p, "a.txt", "3\n");
    assert!(sync().contains("matches the default branch's lockfiles"));
    commit_on_main(&origin, &p, "app/deps.lock", "v2\n");
    let said = sync();
    assert!(
        said.contains("as the default branch's lockfiles changed"),
        "{said}"
    );
    wait_for_stores(&p, 2);
    let main = p.w.git(&origin, &["rev-parse", "main"]);
    assert!(stores(&p).iter().any(|s| s["commit"] == main.as_str()));
    // So does a change to a file invalidate matches, such as a migration the setup applies.
    commit_on_main(&origin, &p, "db/1.sql", "y\n");
    let said = sync();
    assert!(
        said.contains("as files the store's invalidate matches changed on the default branch"),
        "{said}"
    );
    wait_for_stores(&p, 3);
    // All stay, past keep: each was used within the last minutes, which eviction leaves.
    assert_eq!(p.left().1.len(), 3);
}

#[test]
fn an_environment_file_with_a_bad_store_is_refused_naming_it() {
    let mut env = environment("true", "true");
    env["store"] = json!({"lockfiles": []});
    let p = OnProvider::new(Some(env));
    let out = p.review();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("store must be"), "{err}");
}

#[test]
fn a_sync_deletes_the_stores_of_a_repo_whose_environment_file_names_none_but_not_one_it_cant_read()
{
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    let store = build(&p);
    let env = environment_path(&p.w);
    let sync = || {
        let out = p
            .whooper(&["store", "sync"])
            .env("WHOOPER_STORE_RECENT_SECONDS", "0")
            .output_locked()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // A file being edited, which doesn't read, keeps the store.
    let text = fs::read_to_string(&env).unwrap();
    fs::write(&env, &text[..text.len() / 2]).unwrap();
    sync();
    assert_eq!(stores(&p).len(), 1);
    assert_eq!(
        p.left().1,
        vec![store["snapshot"].as_str().unwrap().to_string()]
    );
    // One that names no store gives it up, from the provider and the index.
    let mut without: Value = serde_json::from_str(&text).unwrap();
    without.as_object_mut().unwrap().remove("store");
    fs::write(&env, without.to_string()).unwrap();
    let said = sync();
    assert!(
        said.contains("sample-org/plain-repo: deleted the store of"),
        "{said}"
    );
    assert_eq!(stores(&p).len(), 0);
    assert_eq!(p.left().1, Vec::<String>::new());
}

#[test]
fn a_changed_recipe_whose_build_fails_keeps_the_repos_last_store_until_one_of_it_is_recorded() {
    let p = store_pr(&[("a.txt", "2\n")], &[]);
    let older = build(&p);
    let snapshot = older["snapshot"].as_str().unwrap().to_string();
    let env = environment_path(&p.w);
    let with_setup = |setup: &str| {
        let mut changed = with_store(&[]);
        changed["store"]["setup"] = json!(setup);
        fs::write(&env, changed.to_string()).unwrap();
    };
    let sync = || {
        let out = p
            .whooper(&["store", "sync"])
            .env("WHOOPER_STORE_RECENT_SECONDS", "0")
            .output_locked()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // The store's setup changes, which is another recipe, and its build fails after the sync that
    // started it evicted, as a provider's error would end it.
    with_setup("echo 'the registry is down' >&2; exit 1");
    let said = sync();
    assert!(said.contains("started a build of its store"), "{said}");
    let record =
        p.w.root()
            .join("eevee/stores/repos/sample-org/plain-repo/build.json");
    let deadline = Instant::now() + Duration::from_secs(60);
    while read_json(&record)["ok"] != false || building(&p) {
        assert!(Instant::now() < deadline, "{}", read_json(&record));
        std::thread::sleep(Duration::from_millis(200));
    }
    let log = fs::read_to_string(build_log(&p)).unwrap();
    assert!(log.contains("the setup exited 1"), "{log}");
    sync();
    let left = stores(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["snapshot"], snapshot.as_str());
    assert_eq!(p.left().1, vec![snapshot.clone()]);
    // A review meanwhile tops it up rather than setting up from the image.
    seeing(&p);
    let out = p.review();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("store: near miss, no store of the environment file's recipe is built yet"),
        "{err}"
    );
    assert_eq!(seen(&p), "installed\nby-review\n2\n1\n");
    let place = read_json(&run.join("run.json"))["place"].clone();
    assert_eq!(place["store"]["snapshot"], snapshot.as_str(), "{place}");
    // Its replacement, once built and recorded, is the one kept.
    with_setup("echo fixed > head/installed.txt; mkdir -p head/app/deps");
    let out = p
        .whooper(&["eevee-env", "store", "build", REPO])
        .env("WHOOPER_STORE_RECENT_SECONDS", "0")
        .output_locked()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("deleted the store of"), "{said}");
    let left = stores(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_ne!(left[0]["snapshot"], snapshot.as_str());
    assert!(!p.left().1.contains(&snapshot));
}

#[test]
fn a_snapshot_the_provider_has_no_room_for_deletes_an_older_store_and_is_taken_again() {
    let p = store_pr(&[("a.txt", "2\n"), ("app/deps.lock", "v3\n")], &[]);
    let origin = p.w.root().join("origin");
    let older = build(&p);
    // The default branch's lockfile moves on, and a newer store is built from it.
    commit_on_main(&origin, &p, "app/deps.lock", "v2\n");
    let out = p
        .whooper(&["eevee-env", "store", "build", REPO])
        .output_locked()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stores(&p).len(), 2);
    seeing(&p);
    // The provider has no room for the review's snapshot once.
    fs::write(p.w.root().join("snapshot-quota"), "1").unwrap();
    let out = p
        .command()
        .env("WHOOPER_STORE_RECENT_SECONDS", "0")
        .output_locked()
        .unwrap();
    let run = reviewed(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("has no room for the setup's snapshot")
            && err.contains("CWSANDBOX_FSS_QUOTA_EXCEEDED"),
        "{err}"
    );
    // The older store went, which no review used, and the near miss's newest stayed.
    let older_commit = older["commit"].as_str().unwrap();
    assert!(
        err.contains(&format!(
            "{REPO}: deleted the store of {}",
            &older_commit[..12]
        )),
        "{err}"
    );
    let left = stores(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_ne!(left[0]["snapshot"], older["snapshot"]);
    assert_eq!(p.sent("snapshot").len(), 2 + 2);
    assert_eq!(
        read_json(&run.join("run.json"))["place"]["store"]["near"],
        true
    );
}

#[test]
fn migrate_moves_whoopers_stores_and_environment_file_to_eevee_keeping_each_store() {
    // Whooper's own layout from before eevee kept stores: the file the table names, in Whooper's
    // names, whose store's setup tests WHOOPER_STORE, and an index of one store built by it.
    let p = OnProvider::of(&[("a.txt", "1\n")], &[("a.txt", "2\n")], None);
    let mut env = environment("true", "true");
    env.as_object_mut().unwrap().remove("work_network");
    env["review_network"] = json!({"mode": "off"});
    env["store"] =
        json!({"setup": "[ -n \"$WHOOPER_STORE\" ] && make deps", "lockfiles": ["**/deps.lock"]});
    let legacy = p.w.config.parent().unwrap().join("env.json");
    fs::write(&legacy, env.to_string()).unwrap();
    p.w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nenvironment = \"env.json\"\n",
    );
    fs::write(
        p.w.root().join("eevee.toml"),
        format!(
            "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n",
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();
    p.w.set_config("[review]\n", "[review]\nstore_budget_gb = 20\n");
    let (file, _) = parse_legacy(&env);
    let store = json!({
        "repo": REPO, "provider": "fake", "recipe": eevee_env_key(&file), "commit": "c".repeat(40),
        "lockfiles": {"app/deps.lock": "b".repeat(40)}, "invalidated": "", "snapshot": "snap-old",
        "path": "/usr/bin:/bin", "image": file.image, "size_bytes": 7, "built_at": 1, "last_used_at": 2,
        "setup_output": "",
    });
    let old = p.w.state.join("stores");
    fs::create_dir_all(old.join("sample-org-plain-repo")).unwrap();
    let index = json!({"format": 1, "stores": [store.clone()]});
    fs::write(old.join("index.json"), index.to_string()).unwrap();
    fs::write(
        old.join("sample-org-plain-repo/build.json"),
        json!({"ok": false, "error": "it failed"}).to_string(),
    )
    .unwrap();

    // Until it moves, a sync builds nothing and says why, even with an index of eevee's, as
    // another product's, and a rebuild is refused.
    fs::create_dir_all(p.w.root().join("eevee/stores")).unwrap();
    fs::write(
        p.w.root().join("eevee/stores/index.json"),
        json!({"format": 1, "stores": []}).to_string(),
    )
    .unwrap();
    let out = p
        .whooper(&["store", "rebuild", REPO])
        .output_locked()
        .unwrap();
    assert!(!out.status.success());
    let out = p.whooper(&["store", "sync"]).output_locked().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("run `whooper store migrate`"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    let out = p.whooper(&["store", "migrate"]).output_locked().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The file, in eevee's names, with the variable its setup tests; the old one stays.
    let moved: Value = read_json(&environment_path(&p.w));
    assert_eq!(moved["work_network"], json!({"mode": "off"}), "{moved}");
    assert!(moved.get("review_network").is_none(), "{moved}");
    assert_eq!(moved["store"]["variable"], "WHOOPER_STORE", "{moved}");
    assert!(legacy.is_file());
    // The store, unchanged, in eevee's index, and the old index moved aside.
    assert_eq!(stores(&p), vec![store]);
    assert!(!old.join("index.json").exists());
    assert!(old.join("index.json.moved-to-eevee").is_file());
    assert_eq!(
        read_json(
            &p.w.root()
                .join("eevee/stores/repos/sample-org/plain-repo/build.json")
        )["error"],
        "it failed"
    );
    // eevee builds on the provider reviews run on.
    let eevee = fs::read_to_string(p.w.root().join("eevee.toml")).unwrap();
    assert!(eevee.contains("[stores]\nbuild = \"fake\""), "{eevee}");
    assert!(eevee.contains("budget_gb = 20"), "{eevee}");
    // The store still fits the moved file's recipe.
    let out = p.whooper(&["store", "status"]).output_locked().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("snapshot snap-old"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let (file, _) = parse_new(&moved);
    assert_eq!(eevee_env_key(&file), stores(&p)[0]["recipe"]);
    // Again, it moves nothing more.
    let out = p.whooper(&["store", "migrate"]).output_locked().unwrap();
    assert!(out.status.success());
    assert_eq!(stores(&p).len(), 1);
}

fn parse_legacy(env: &Value) -> (eevee_env::EnvironmentFile, ()) {
    let format = eevee_env::Format {
        work_network: "review_network",
        work_resources: "review_resources",
        ..eevee_env::Format::default()
    };
    (
        eevee_env::EnvironmentFile::parse(&env.to_string(), &format).unwrap(),
        (),
    )
}

fn parse_new(env: &Value) -> (eevee_env::EnvironmentFile, ()) {
    (
        eevee_env::EnvironmentFile::parse(&env.to_string(), &eevee_env::Format::default()).unwrap(),
        (),
    )
}

fn eevee_env_key(file: &eevee_env::EnvironmentFile) -> Value {
    json!(eevee_env::stores::recipe_key(file).unwrap())
}
