//! Black-box tests of whooper ask-read, the reads an ask's agent may make beyond the review's record:
//! GitHub's REST API with GET only, a PR's head fetched into the cache's clone, and git's read commands
//! there. gh is a fake that records its arguments.

use std::fs;

use crate::common::*;

const REPO: &str = "sample-org/plain-repo";

fn refused(w: &Whooper, args: &[&str], why: &str) {
    let mut all = vec!["ask-read"];
    all.extend(args);
    let out = w.run(&all);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
    assert!(err.contains(why), "{args:?}: {err}");
    assert!(out.stdout.is_empty(), "{args:?}");
}

#[test]
fn github_reads_any_rest_endpoint_with_get_and_refuses_anything_that_could_write() {
    let w = Whooper::new();
    w.fake(
        "gh",
        r#"printf '%s\n' "$@" >> "${0%/*}/gh.log"; echo '{"title": "Change 12"}'"#,
    );
    let out = w.ok(&[
        "ask-read",
        "github",
        "repos/o/r/pulls/12",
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
        "api\n--method\nGET\nrepos/o/r/pulls/12\n--jq\n.title\n-f\nper_page=5\n--paginate\n--include\n"
    );
    let before = log();
    for args in [
        &["github", "repos/o/r/issues/12/comments", "-X", "POST"][..],
        &["github", "repos/o/r/issues/12/comments", "--method=PATCH"],
        &["github", "repos/o/r/pulls/12", "--input", "body.json"],
        &[
            "github",
            "repos/o/r/issues/12/comments",
            "-F",
            "body=@/etc/passwd",
        ],
        &[
            "github",
            "repos/o/r/pulls/12",
            "-H",
            "X-HTTP-Method-Override: DELETE",
        ],
    ] {
        refused(&w, args, "is not an option ask-read passes to gh api");
    }
    refused(
        &w,
        &["github", "graphql", "-f", "query=mutation { x }"],
        "ask-read reads only GitHub's REST API, with GET",
    );
    refused(
        &w,
        &["github", "https://example.com/steal"],
        "ask-read reads only GitHub's REST API, with GET",
    );
    refused(&w, &["github", "a", "b"], "one endpoint at a time");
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
    assert_eq!(w.ok(&["ask-read", "pr", REPO, "12"]), format!("{head}\n"));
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
    ] {
        let mut all = vec!["git", REPO];
        all.extend(args);
        refused(&w, &all, "so ask-read refuses it");
    }
    assert!(!out.exists());
}
