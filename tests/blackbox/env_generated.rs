//! A review on a provider of a repo that has no environment file, while [review] default_image names
//! an image (src/env_init.rs): the review clones the repo when Whooper has no clone, writes its
//! starter environment file to eevee's folder, adds the repo's table when it has none, and sets up by
//! it; a later review reads the file as the user left it. A file a table names from before eevee kept
//! them is still read.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::*;
use crate::env_reviews::{OnProvider, agent, reviewed};
use eevee_os::spawn::Spawn;

const REPO: &str = "sample-org/plain-repo";
const IMAGE: &str = "registry.example.com/whooper-review:1";

/// Reviews on the fake provider of PR 12 of a repo with a lockfile its PR doesn't change, with
/// [review] default_image set, the repo's table taken out of the config, and Whooper's clone of it
/// deleted, which GitHub's address, through the tests' git config, clones again from origin.
fn new_repo() -> OnProvider {
    let p = known_repo();
    let clone = clone(&p.w);
    fs::remove_dir_all(&clone).unwrap();
    fs::write(
        p.w.home.join(".gitconfig"),
        format!(
            "[url \"{}\"]\n\tinsteadOf = https://github.com/{REPO}.git\n",
            p.w.root().join("origin").display()
        ),
    )
    .unwrap();
    p
}

/// new_repo, keeping Whooper's clone of the repo.
fn known_repo() -> OnProvider {
    let p = OnProvider::of(
        &[("a.txt", "1\n"), ("web/package-lock.json", "{}\n")],
        &[("a.txt", "2\n")],
        None,
    );
    p.w.set_config(&format!("[repos.\"{REPO}\"]\n"), "");
    p.w.set_config(
        "[review]\n",
        &format!("[review]\ndefault_image = \"{IMAGE}\"\n"),
    );
    agent(&p.w, "");
    p
}

fn clone(w: &Whooper) -> PathBuf {
    w.root().join("cache/whooper/repos/sample-org-plain-repo")
}

fn environment_file(w: &Whooper) -> PathBuf {
    w.root().join("environments/sample-org/plain-repo.json")
}

fn err(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn failure(run: &Path) -> String {
    fs::read_to_string(run.join("failure.txt")).unwrap()
}

#[test]
fn a_review_on_a_provider_of_a_repo_without_a_table_writes_its_environment_and_table_once() {
    let p = new_repo();
    let out = p.review();
    let run = reviewed(&out);
    let path = environment_file(&p.w);

    // The file names the config's image and says Whooper wrote it, with what to check.
    let file: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file["image"], IMAGE, "{file}");
    assert_eq!(file["setup"]["steps"][0]["uses"], "npm", "{file}");
    assert_eq!(
        file["store"]["lockfiles"][0], "**/package-lock.json",
        "{file}"
    );
    assert!(
        file["generated"]["private_registries"]
            .as_str()
            .unwrap()
            .contains("setup_secrets"),
        "{file}"
    );
    // Whooper added the repo's table, saying so, which names no file: eevee's folder holds it.
    let config = fs::read_to_string(&p.w.config).unwrap();
    assert!(
        config.contains(&format!("[repos.\"{REPO}\"]\n")),
        "{config}"
    );
    assert!(!config.contains("environment ="), "{config}");
    assert!(
        config.contains("# Whooper added this table on "),
        "{config}"
    );
    assert!(clone(&p.w).join(".git").is_dir());

    // The review's log and run.json, which the page reads, say it.
    let note = format!(
        "Generated an environment for {REPO}: check it, {}",
        path.display()
    );
    assert!(
        err(&out).contains(&format!("whooper-review: {note}")),
        "{}",
        err(&out)
    );
    let ran = read_json(&run.join("run.json"));
    let generated = &ran["environment_generated"];
    assert!(
        generated["note"].as_str().unwrap().starts_with(&note),
        "{ran}"
    );
    assert!(
        generated["note"]
            .as_str()
            .unwrap()
            .contains("cloned the repo to"),
        "{ran}"
    );
    assert_eq!(generated["path"], path.display().to_string());
    // It set up on the provider by that file.
    assert_eq!(ran["place"]["provider"], "fake", "{ran}");
    let shown: Value =
        serde_json::from_str(&p.w.ok(&["show", run.file_name().unwrap().to_str().unwrap()]))
            .unwrap();
    assert_eq!(shown["run"]["environment_generated"], *generated);

    // A later review reads the file as the user left it, and writes nothing.
    let edited = fs::read_to_string(&path).unwrap().replace(
        "\"work_network\"",
        "\"start\": \"true\",\n  \"work_network\"",
    );
    fs::write(&path, &edited).unwrap();
    let out = p.review();
    let run = reviewed(&out);
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);
    assert_eq!(fs::read_to_string(&p.w.config).unwrap(), config);
    assert!(
        !err(&out).contains("Generated an environment"),
        "{}",
        err(&out)
    );
    assert!(read_json(&run.join("run.json"))["environment_generated"].is_null());
}

#[test]
fn a_failed_setup_by_a_file_whooper_wrote_names_it_until_its_generated_key_goes() {
    let p = new_repo();
    reviewed(&p.review());
    let path = environment_file(&p.w);
    let mut file: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    file["setup"] = "echo the registry refused us >&2; exit 3".into();
    fs::write(&path, file.to_string()).unwrap();

    let out = p.review();
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
    let run = only_failed(&p.w);
    let said = format!(
        "Whooper generated the environment file it set up by, {}",
        path.display()
    );
    assert!(failure(&run).contains(&said), "{}", failure(&run));
    assert!(err(&out).contains(&said), "{}", err(&out));
    // It failed on the provider, as any setup does, and didn't move to this Mac.
    assert_eq!(
        read_json(&run.join("failure.json"))["id"],
        "setup_failed",
        "{}",
        failure(&run)
    );

    // Once the user deletes the key, a failure is any setup's.
    file.as_object_mut().unwrap().remove("generated");
    fs::write(&path, file.to_string()).unwrap();
    fs::remove_dir_all(&run).unwrap();
    let out = p.review();
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
    let run = only_failed(&p.w);
    assert!(
        !failure(&run).contains("Whooper generated"),
        "{}",
        failure(&run)
    );
}

#[test]
fn without_a_default_image_a_repo_without_an_environment_file_is_refused_as_before() {
    let p = new_repo();
    p.w.set_config(&format!("default_image = \"{IMAGE}\"\n"), "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
    assert!(
        err(&out).contains(&format!("has no [repos.\"{REPO}\"] table")),
        "{}",
        err(&out)
    );
    assert!(!environment_file(&p.w).exists());
    assert!(p.sent("create").is_empty());
}

/// The one run folder of a review that failed.
fn only_failed(w: &Whooper) -> PathBuf {
    let failed: Vec<PathBuf> = fs::read_dir(w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|r| r.join("failure.txt").exists())
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    failed[0].clone()
}

#[test]
fn a_table_without_an_environment_file_is_left_as_it_is() {
    let p = OnProvider::new(None);
    p.w.set_config(
        &format!("[repos.\"{REPO}\"]\n"),
        &format!("[repos.\"{REPO}\"]\nnotes = \"notes.md\" # the prompt's notes\n"),
    );
    p.w.set_config(
        "[review]\n",
        &format!("[review]\ndefault_image = \"{IMAGE}\"\n"),
    );
    agent(&p.w, "");
    let out = p.review();
    let run = reviewed(&out);
    let config = fs::read_to_string(&p.w.config).unwrap();
    assert!(
        config.ends_with(&format!(
            "[repos.\"{REPO}\"]\nnotes = \"notes.md\" # the prompt's notes\n"
        )),
        "{config}"
    );
    assert!(!config.contains("# Whooper added"), "{config}");
    let note = read_json(&run.join("run.json"))["environment_generated"]["note"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        note.ends_with(&format!("{}.", environment_file(&p.w).display())),
        "{note}"
    );
    // A repo without lockfiles gets a file with no setup, which still reviews.
    let file = read_json(&environment_file(&p.w));
    assert!(file["setup"].is_null(), "{file}");
}

#[test]
fn a_review_that_waited_while_another_wrote_the_repos_file_sets_up_by_it() {
    let p = known_repo();
    // Another review of the repo holds the lock as it writes the file and the table.
    let clones = p.w.root().join("cache/whooper/repos");
    let held = fs::File::open(&clones).unwrap();
    assert_eq!(
        unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&held), libc::LOCK_EX) },
        0
    );
    let review = p
        .command()
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn_locked()
        .unwrap();
    let runs = p.w.state.join("runs");
    wait_for("the review's run folder", || {
        fs::read_dir(&runs)
            .map(|mut e| e.next().is_some())
            .unwrap_or(false)
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    fs::write(
        p.w.config.with_file_name("by-the-other.json"),
        serde_json::json!({"image": IMAGE, "review_network": {"mode": "off"}}).to_string(),
    )
    .unwrap();
    let config = fs::read_to_string(&p.w.config).unwrap();
    fs::write(
        &p.w.config,
        format!("{config}\n[repos.\"{REPO}\"]\nenvironment = \"by-the-other.json\"\n"),
    )
    .unwrap();
    drop(held);
    let out = review.wait_with_output().unwrap();
    let run = reviewed(&out);
    let ran = read_json(&run.join("run.json"));
    assert!(ran["environment_generated"].is_null(), "{ran}");
    assert_eq!(ran["place"]["provider"], "fake", "{ran}");
    assert!(!environment_file(&p.w).exists());
}

/// The PRs whooper select picks, in order, as a round with p's provider would.
fn selected(p: &OnProvider) -> Vec<i64> {
    let out = p.whooper(&["select"]).output_locked().unwrap();
    assert!(out.status.success(), "{}", err(&out));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["pr"]
                .as_i64()
                .unwrap()
        })
        .collect()
}

/// new_repo, with the newest poll listing a GitHub review request of PR 13 and a Slack ask about
/// PR 12, and the recheck list a whooper request of PR 14, all of the repo without a table.
fn polled_new_repo() -> OnProvider {
    let p = new_repo();
    let mut asked = read_json(&p.item);
    asked["source"] = "slack_ask".into();
    asked["slack"] = serde_json::json!({"ts": "1.1", "tagged_user": true, "permalink": "p"});
    fs::write(&p.item, asked.to_string()).unwrap();
    let plain = work_item(REPO, 13, &"d".repeat(40));
    fs::create_dir_all(p.w.state.join("poll")).unwrap();
    fs::write(
        p.w.state.join("poll/20310727T020000Z.json"),
        serde_json::json!({"items": [plain, asked]}).to_string(),
    )
    .unwrap();
    let mut request = work_item(REPO, 14, &"e".repeat(40));
    request["source"] = "request".into();
    request["rereview"] = false.into();
    fs::create_dir_all(p.w.state.join("rechecks")).unwrap();
    fs::write(
        p.w.state.join("rechecks/sample-org-plain-repo-14.json"),
        request.to_string(),
    )
    .unwrap();
    p
}

#[test]
fn a_repo_without_a_table_is_set_up_for_a_review_someone_asked_for_not_a_plain_request() {
    let p = polled_new_repo();
    // The whooper request and the Slack ask are taken; the GitHub review request is dropped.
    assert_eq!(selected(&p), [14, 12]);

    // The Slack ask's review sets the repo up, and the repo's PRs are reviewed from then on.
    reviewed(&p.review());
    let config = fs::read_to_string(&p.w.config).unwrap();
    assert!(
        config.contains(&format!("[repos.\"{REPO}\"]\n")),
        "{config}"
    );
    assert!(environment_file(&p.w).exists());
    assert_eq!(selected(&p), [14, 13]);
}

#[test]
fn with_auto_environment_all_a_plain_request_takes_a_repo_without_a_table_too() {
    let p = polled_new_repo();
    p.w.set_config(
        &format!("default_image = \"{IMAGE}\"\n"),
        &format!("default_image = \"{IMAGE}\"\nauto_environment = \"all\"\n"),
    );
    assert_eq!(selected(&p), [14, 13, 12]);
}

/// `whooper env init` writes the starter file without the archive folder of a lockfile whose path
/// holds a control character, which git allows and an environment file can't name.
#[test]
fn env_init_leaves_out_a_folder_whose_name_holds_a_control_character() {
    let w = Whooper::new();
    w.pull_request(
        &[
            ("web/package-lock.json", "{}\n"),
            ("we\u{1}b/package-lock.json", "{}\n"),
        ],
        &[("a.txt", "2\n")],
    );
    let out = w.run(&["env", "init", REPO]);
    assert!(out.status.success(), "{}", err(&out));
    let path = w
        .home
        .join(".config/eevee/environments/sample-org/plain-repo.json");
    let file: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        file["store"]["archive"],
        serde_json::json!([".cache", "head/web/node_modules"]),
        "{file}"
    );
}
