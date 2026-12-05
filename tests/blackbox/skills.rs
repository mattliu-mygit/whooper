//! Black-box tests of where a review's skills come from ([skills]): a skills repository fetched at a
//! ref from a local file:// origin, [skills] local_dir overriding it, a missing skill, and fetches
//! that fail.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use serde_json::json;

fn review(w: &Whooper, item: &Path) -> (std::process::Output, PathBuf) {
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (out, run)
}

fn err(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A skills repository at <root>/skills-origin whose skills/ holds each (name, SKILL.md text), committed
/// on main. Returns its file:// address.
fn skills_repo(w: &Whooper, skills: &[(&str, &str)]) -> String {
    let origin = w.root().join("skills-origin");
    fs::create_dir_all(&origin).unwrap();
    w.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
    commit_skills(w, skills);
    format!("file://{}", origin.display())
}

/// Writes each skill into the skills repository and commits; returns the commit.
fn commit_skills(w: &Whooper, skills: &[(&str, &str)]) -> String {
    let origin = w.root().join("skills-origin");
    for (name, text) in skills {
        let folder = origin.join("skills").join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), text).unwrap();
    }
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "skills"]);
    w.git(&origin, &["rev-parse", "HEAD"])
}

fn use_skills(w: &Whooper, table: &str) {
    w.set_config(
        "[skills]\nrepo = \"\"\nlocal_dir = \"~/.claude/skills\"\n",
        &format!("[skills]\n{table}\n"),
    );
}

/// A PR for the review tests, with claude answering.
fn pr(w: &Whooper) -> PathBuf {
    let (item, _) = w.pull_request(&[("app.py", "x = 1\n")], &[("app.py", "x = 2\n")]);
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    item
}

/// The repository's skills load at the tag; local_dir's same-named skills win and its other skills
/// load too. run.json records each skill's source and hash, and the prompt points at the run's copies.
#[test]
fn local_skills_override_the_repositorys_and_run_json_records_each_source() {
    let w = Whooper::new();
    let url = skills_repo(
        &w,
        &[
            ("review-skill", "# public review-skill\n"),
            ("public-only", "# public-only\n"),
        ],
    );
    let origin = w.root().join("skills-origin");
    w.git(&origin, &["tag", "-a", "v1", "-m", "v1"]);
    let sha = w.git(&origin, &["rev-parse", "v1^{commit}"]);
    use_skills(
        &w,
        &format!("repo = \"{url}\"\nref = \"v1\"\nlocal_dir = \"~/.claude/skills\""),
    );
    let item = pr(&w);
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        ran["skill_sources"],
        json!({
            "frontend-review": "local",
            "language-skill": "local",
            "public-only": format!("{url}@{sha}"),
            "review-skill": "local",
        })
    );
    let hashed: Vec<&String> = ran["skills"].as_object().unwrap().keys().collect();
    assert_eq!(
        hashed,
        [
            "frontend-review",
            "language-skill",
            "public-only",
            "review-skill"
        ]
    );
    assert_eq!(
        fs::read_to_string(run.join("skills/review-skill/SKILL.md")).unwrap(),
        "# review-skill\n"
    );
    assert_eq!(
        fs::read_to_string(run.join("skills/public-only/SKILL.md")).unwrap(),
        "# public-only\n"
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!(
            "Load the skills `review-skill`, `language-skill` before you read the diff. Read each one's `SKILL.md` in `{}/<skill>/`",
            run.join("skills").display()
        )),
        "{prompt}"
    );
}

/// Without local_dir the review reads the repository's copies. A tag is fetched once: with the
/// repository gone, the next review still reads the copy fetched before, without a warning.
#[test]
fn without_local_dir_the_review_reads_the_repositorys_copy_and_a_tag_is_fetched_once() {
    let w = Whooper::new();
    let url = skills_repo(
        &w,
        &[
            ("review-skill", "# public review-skill\n"),
            ("language-skill", "# public language-skill\n"),
        ],
    );
    let origin = w.root().join("skills-origin");
    w.git(&origin, &["tag", "v1"]);
    let sha = w.git(&origin, &["rev-parse", "v1"]);
    use_skills(&w, &format!("repo = \"{url}\""));
    let item = pr(&w);
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    let source = format!("{url}@{sha}");
    assert_eq!(
        read_json(&run.join("run.json"))["skill_sources"],
        json!({"language-skill": source, "review-skill": source})
    );
    assert_eq!(
        fs::read_to_string(run.join("skills/review-skill/SKILL.md")).unwrap(),
        "# public review-skill\n"
    );
    fs::rename(&origin, w.root().join("gone")).unwrap();
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(!err(&out).contains("could not fetch"), "{}", err(&out));
    assert_eq!(
        read_json(&run.join("run.json"))["skill_sources"]["review-skill"],
        json!(source)
    );
}

/// A branch is looked up on every review, so a new commit loads; when the repository cannot be
/// reached, the review uses the last copy fetched and says so; a ref never fetched fails clearly.
#[test]
fn a_branch_refreshes_each_review_and_an_unreachable_repository_falls_back_to_the_last_copy() {
    let w = Whooper::new();
    let url = skills_repo(
        &w,
        &[
            ("review-skill", "# one\n"),
            ("language-skill", "# language\n"),
        ],
    );
    use_skills(&w, &format!("repo = \"{url}\"\nref = \"main\""));
    let item = pr(&w);
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert_eq!(
        fs::read_to_string(run.join("skills/review-skill/SKILL.md")).unwrap(),
        "# one\n"
    );
    let second = commit_skills(&w, &[("review-skill", "# two\n")]);
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert_eq!(
        read_json(&run.join("run.json"))["skill_sources"]["review-skill"],
        json!(format!("{url}@{second}"))
    );
    assert_eq!(
        fs::read_to_string(run.join("skills/review-skill/SKILL.md")).unwrap(),
        "# two\n"
    );
    fs::rename(w.root().join("skills-origin"), w.root().join("gone")).unwrap();
    let (out, run) = review(&w, &item);
    assert!(out.status.success(), "{}", err(&out));
    assert!(
        err(&out).contains(&format!("could not fetch the skills from {url} at main"))
            && err(&out).contains(&format!("using the copy fetched before, at {second}")),
        "{}",
        err(&out)
    );
    assert_eq!(
        fs::read_to_string(run.join("skills/review-skill/SKILL.md")).unwrap(),
        "# two\n"
    );
    w.set_config("ref = \"main\"", "ref = \"v9\"");
    let (out, _) = review(&w, &item);
    assert!(!out.status.success());
    assert!(
        err(&out).contains(&format!(
            "could not fetch the skills from {url} at v9, and no copy was fetched before"
        )),
        "{}",
        err(&out)
    );
}

/// A review whose skill neither source has fails before the agent starts, naming the skill and where
/// Whooper looked.
#[test]
fn a_skill_no_source_has_fails_the_review_and_names_it() {
    let w = Whooper::new();
    w.set_config(
        "skills = [\"review-skill\", \"language-skill\"]",
        "skills = [\"review-skill\", \"missing-skill\"]",
    );
    let item = pr(&w);
    let (out, _) = review(&w, &item);
    assert!(!out.status.success());
    assert!(
        err(&out).contains(&format!(
            "the review loads `missing-skill`, which {} does not have",
            w.home.join(".claude/skills").display()
        )),
        "{}",
        err(&out)
    );
}

/// [skills] repo = "" with no local_dir leaves no skills to load, which the config check refuses.
#[test]
fn turning_the_repository_off_needs_a_local_dir() {
    let w = Whooper::new();
    use_skills(&w, "repo = \"\"");
    let out = w.run(&["status"]);
    assert!(!out.status.success());
    assert!(
        err(&out).contains("[skills] repo = \"\" turns the skills repository off"),
        "{}",
        err(&out)
    );
}
