//! Black-box tests of whooper fixes on a finished review of sample-org/plain-repo#12, with a fake
//! claude that, as the fix agent, commits fixes in its working directory and writes
//! .whooper-fixes/fixes.json there; and of whooper submit --with-fixes, which pushes them to a bare
//! repository standing in for GitHub's.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

pub const RUN_ID: &str = "20310727T010246Z-12";

/// A finished review whose head changes a.txt to eight lines, with five comments on it, each included:
/// 1 and 3 nits, 2 a bug, 4 a question, 5 a design change; returns the Whooper and the run folder.
pub fn review() -> (Whooper, PathBuf) {
    let w = Whooper::new();
    // The one-shot `claude -p` below, which runs a fix agent at auto; fixes_level full, Claude's
    // default, and ask run it as a session (fixes_level.rs).
    w.set_config(
        "[agents.claude]\n",
        "[agents.claude]\nfixes_level = \"auto\"\n",
    );
    let lines = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    let (_, base) = w.pull_request(&[("a.txt", "one\n")], &[("a.txt", lines)]);
    let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
    let run = w.state.join("runs").join(RUN_ID);
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("run.json"),
        json!({"repo": "sample-org/plain-repo", "pr": 12, "head_sha": head,
               "merge_base": base, "run_id": RUN_ID, "agent": "claude"})
        .to_string(),
    )
    .unwrap();
    let finding = |id: &str, line: i64, kind: &str| {
        json!({"id": id, "path": "a.txt", "line": line, "side": "RIGHT", "title": format!("Line {line}"),
               "draft": format!("Line {line} is wrong."), "kind": kind})
    };
    fs::write(
        run.join("findings.json"),
        json!({"status": "reviewed", "skip_reason": "",
               "approval": {"verdict": "look_first", "reason": "Bugs."},
               "findings": [finding("1", 1, "nit"), finding("2", 8, "caller_visible_bug"),
                            finding("3", 2, "nit"), finding("4", 3, "question"),
                            finding("5", 4, "other")]})
        .to_string(),
    )
    .unwrap();
    let included: serde_json::Map<String, Value> = ["1", "2", "3", "4", "5"]
        .iter()
        .map(|id| (id.to_string(), json!({"included": true})))
        .collect();
    fs::write(
        run.join("drafts.json"),
        json!({"event": "COMMENT", "message": "", "findings": included}).to_string(),
    )
    .unwrap();
    for name in ["log.md", "github.json", "diff.patch", "prompt.md"] {
        fs::write(run.join(name), "").unwrap();
    }
    // On its first ask: fixes 1 on line 1, 2 on line 8, and 3 on line 2, beside 1's fix, so 3's patch
    // needs 1's; declines 5; lists a comment it was not asked about and an entry that breaks the
    // schema. Later asks change nothing.
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
pwd >> "$fakes/cwds"
if [ ! -f .whooper-fixes/fixes.json ]; then
  fix() { perl -pi -e "s/^$1\$/$2/" a.txt; git -c user.name=t -c user.email=t@example.com commit -qam "Fix: $1" -m "Capitalized $1."; git rev-parse HEAD; }
  c1=$(fix one ONE); c2=$(fix eight EIGHT); c3=$(fix two TWO)
  mkdir -p .whooper-fixes
  cat > .whooper-fixes/fixes.json <<EOF
[{"comment": "1", "status": "fixed", "reason": "Capitalized it.", "commit": "$c1", "tests_run": ["make test: passed"]},
 {"comment": "2", "status": "fixed", "reason": "Capitalized it.", "commit": "$c2", "tests_run": []},
 {"comment": "3", "status": "fixed", "reason": "Capitalized it.", "commit": "$c3"},
 {"comment": "5", "status": "declined", "reason": "needs a schema change"},
 {"comment": "9", "status": "declined", "reason": "not asked"},
 {"comment": "1", "status": "fixed", "reason": "no commit"}]
EOF
fi
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Fixed 3.""#,
    );
    (w, run)
}

/// Ask n's record once it has its answer.
pub fn answered(run: &std::path::Path, n: u64) -> Value {
    let path = run.join(format!("asks/{n}.json"));
    let mut record = Value::Null;
    wait_for(&format!("ask {n}'s answer"), || {
        record = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        record["status"] == "answered"
    });
    record
}

#[test]
fn fixes_are_saved_as_patches_under_their_comments() {
    let (w, run) = review();
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    assert_eq!(started["fixes"], 1);
    // The question has no fix to make.
    assert_eq!(started["comments"], 4);
    let record = answered(&run, started["ask"].as_u64().unwrap());
    assert_eq!(record["fixes"], 1);
    assert_eq!(record["swarm"]["title"], "Fixes");
    assert_eq!(record["swarm"]["timeout_minutes"], 30.0);
    let question = record["question"].as_str().unwrap();
    assert!(question.starts_with("Fixes: make the fix"), "{question}");
    assert!(
        question.contains("- 2 at a.txt:8 (issue):\n  Line 8 is wrong."),
        "{question}"
    );
    assert!(!question.contains("- 4 at"), "{question}");

    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    let fixes = &shown["fixes"];
    assert_eq!(fixes["jobs"][0]["status"], "done", "{fixes}");
    assert_eq!(
        fixes["jobs"][0]["dropped"].as_array().unwrap().len(),
        2,
        "{fixes}"
    );
    let comments = &fixes["comments"];
    for id in ["1", "2"] {
        assert_eq!(comments[id]["status"], "fixed");
        assert_eq!(comments[id]["applies_alone"], true, "{id}");
        assert_eq!(comments[id]["included"], true, "{id}");
        assert!(
            comments[id]["patch"]
                .as_str()
                .unwrap()
                .contains("Subject: [PATCH] Fix:")
        );
    }
    assert!(comments["1"]["patch"].as_str().unwrap().contains("+ONE"));
    assert_eq!(comments["1"]["tests_run"], json!(["make test: passed"]));
    // 3's patch needs 1's, which is included, so 3's is too.
    assert_eq!(comments["3"]["applies_alone"], false);
    assert_eq!(comments["3"]["depends_on"], json!(["1"]));
    assert_eq!(comments["3"]["included"], true);
    assert_eq!(comments["5"]["status"], "declined");
    assert_eq!(comments["5"]["reason"], "needs a schema change");
    assert_eq!(comments["5"]["patch"], Value::Null);
    assert!(comments.get("4").is_none() && comments.get("9").is_none());

    // The user leaves 2's fix out, then 1's, which leaves 3's out with it.
    w.ok(&["draft", RUN_ID, "leave-out-fix", "2"]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["2"]["included"], false);
    assert_eq!(shown["fixes"]["comments"]["3"]["included"], true);
    w.ok(&["draft", RUN_ID, "leave-out-fix", "1"]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["3"]["included"], false);
}

#[test]
fn a_fix_agent_and_its_follow_ups_run_on_fixes_model() {
    let (w, run) = review();
    w.set_config(
        "fixes_level = \"auto\"\n",
        "fixes_level = \"auto\"\nswarm_model = \"swarm-model\"\nfixes_model = \"fix-model\"\n",
    );
    w.fake(
        "claude",
        r#"printf '%s\n' "$@" >> "${0%/*}/args"
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Fixed none.""#,
    );
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = started["ask"].as_u64().unwrap();
    let record = answered(&run, n);
    assert_eq!(record["swarm"]["model"], "fix-model");
    w.ok(&["ask", RUN_ID, "Try again.", "--thread", &n.to_string()]);
    let args = fs::read_to_string(w.fakes.join("args")).unwrap();
    assert_eq!(args.matches("--model=fix-model\n").count(), 2, "{args}");
    assert!(!args.contains("swarm-model"), "{args}");
}

#[test]
fn generating_again_asks_the_same_conversation_about_comments_without_a_fix() {
    let (w, run) = review();
    let first: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = first["ask"].as_u64().unwrap();
    answered(&run, n);
    // The user changes 1's text, so its fix no longer matches it.
    w.ok(&["draft", RUN_ID, "text", "1", "Line 1 should shout."]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["1"]["stale"], true);
    assert_eq!(shown["fixes"]["comments"]["1"]["included"], false);

    let again: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    assert_eq!(again["fixes"], 2);
    let record = answered(&run, again["ask"].as_u64().unwrap());
    assert_eq!(record["thread"], n);
    let question = record["question"].as_str().unwrap();
    assert!(question.starts_with("Fixes again:"), "{question}");
    assert!(
        question.contains("- 1 at a.txt:1 (nit):\n  Line 1 should shout."),
        "{question}"
    );
    assert!(question.contains("- 5 at"), "{question}");
    assert!(
        !question.contains("- 2 at") && !question.contains("- 3 at"),
        "{question}"
    );
    // Both asks worked in the conversation's one folder, whose commits the second still has.
    let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    let cwds: Vec<&str> = cwds.lines().collect();
    assert_eq!(cwds.len(), 2);
    assert_eq!(cwds[0], cwds[1]);
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["jobs"][1]["status"], "done");
    assert_eq!(shown["fixes"]["comments"]["2"]["generation"], 2);
}

#[test]
fn fixes_refuses_a_review_with_nothing_to_fix_and_one_submitted() {
    let (w, run) = review();
    fs::write(
        run.join("drafts.json"),
        json!({"event": "COMMENT", "message": "", "findings": {"4": {"included": true}}})
            .to_string(),
    )
    .unwrap();
    let out = w.run(&["fixes", RUN_ID]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no included comment needs a fix"));
    fs::write(run.join("submit.json"), "{}").unwrap();
    let out = w.run(&["fixes", RUN_ID]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("the review was submitted"));
    assert!(!run.join("fixes").exists());
}

/// review() with its fixes generated, as fixes_are_saved_as_patches_under_their_comments finds them,
/// and its diff saved; the PR's branch on GitHub a bare copy of origin that git reaches at
/// https://github.com/sample-org/plain-repo.git (url.insteadOf in the tests' git config, which also
/// gives the user's identity); and a fake gh that reads the PR from pr.json, the base branch's rules
/// from rules, after it runs on-rules when a test wrote one, and saves each review it posts as posted-<n>.json. Returns the Whooper, the run, the
/// bare repository, and the PR's head.
fn generated() -> (Whooper, PathBuf, PathBuf, String) {
    let (w, run) = review();
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    answered(&run, started["ask"].as_u64().unwrap());
    let origin = w.root().join("origin");
    let ran = read_json(&run.join("run.json"));
    let (base, head) = (
        ran["merge_base"].as_str().unwrap(),
        ran["head_sha"].as_str().unwrap(),
    );
    let patch = w.git(&origin, &["diff", "--no-color", base, head]);
    fs::write(run.join("diff.patch"), patch + "\n").unwrap();
    let bare = github(&w, head);
    (w, run, bare, head.to_string())
}

/// A bare repository standing in for GitHub's, cloned from the PR's origin, with the user's git
/// identity, and a fake gh that reads the PR at head and takes the review's post. Returns the bare
/// repository.
pub fn github(w: &Whooper, head: &str) -> PathBuf {
    let origin = w.root().join("origin");
    let github = w.root().join("github");
    let bare = github.join("sample-org/plain-repo.git");
    w.git(
        &w.root(),
        &[
            "clone",
            "--quiet",
            "--bare",
            origin.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    fs::write(
        w.home.join(".gitconfig"),
        format!(
            "[user]\n\tname = Sam Example\n\temail = sam@example.com\n[url \"{}/\"]\n\tinsteadOf = https://github.com/\n",
            github.display()
        ),
    )
    .unwrap();
    fs::write(
        w.fakes.join("pr.json"),
        json!({"sha": head, "branch": "pr-12", "repo": "sample-org/plain-repo",
               "maintainer_can_modify": false, "base": "main"})
        .to_string(),
    )
    .unwrap();
    fs::write(w.fakes.join("rules"), "false").unwrap();
    w.fake(
        "gh",
        r#"fakes="${0%/*}"
echo "$*" >> "$fakes/calls.log"
case "$*" in
  "api repos/sample-org/plain-repo/pulls/12 --jq .head.sha") sed 's/.*"sha":"\([0-9a-f]*\)".*/\1/' "$fakes/pr.json" ;;
  "api repos/sample-org/plain-repo/pulls/12 --jq "*) cat "$fakes/pr.json" ;;
  "api repos/sample-org/plain-repo/rules/branches/main?per_page=100 --jq "*)
    [ -x "$fakes/on-rules" ] && "$fakes/on-rules"
    cat "$fakes/rules" ;;
  "api --method POST repos/sample-org/plain-repo/pulls/12/reviews --input "*)
    for arg; do [ "$previous" = --input ] && input="$arg"; previous="$arg"; done
    # A review without an event is a draft (pending) review, which submit makes to check one.
    if ! grep -q '"event"' "$input"; then
      n=$(ls "$fakes" | grep -c '^pending-')
      cp "$input" "$fakes/pending-$n.json"
      if [ -f "$fakes/refuse-check" ]; then
        printf '{"message":"Unprocessable Entity","errors":["%s"],"status":"422"}\n' "$(cat "$fakes/refuse-check")"
        echo 'gh: Unprocessable Entity (HTTP 422)' >&2
        exit 1
      fi
      echo '{"id": 6001, "state": "PENDING"}'
      exit 0
    fi
    [ -f "$fakes/on-post" ] && sh "$fakes/on-post"
    if [ -f "$fakes/post-in-transit" ]; then
      # GitHub took the review, but its answer never arrived.
      n=$(ls "$fakes" | grep -c '^posted-')
      cp "$input" "$fakes/posted-$n.json"
      echo 'gh: Bad Gateway (HTTP 502)' >&2
      exit 1
    fi
    if [ -f "$fakes/refuse-post" ]; then
      printf '{"message":"Unprocessable Entity","errors":["%s"],"status":"422"}\n' "$(cat "$fakes/refuse-post")"
      echo 'gh: Unprocessable Entity (HTTP 422)' >&2
      exit 1
    fi
    n=$(ls "$fakes" | grep -c '^posted-')
    cp "$input" "$fakes/posted-$n.json"
    echo '{"id": 7001, "html_url": "https://github.com/sample-org/plain-repo/pull/12#pullrequestreview-7001"}' ;;
  "api --method DELETE repos/sample-org/plain-repo/pulls/12/reviews/6001")
    if [ -f "$fakes/delete-fails" ]; then echo 'gh: Bad Gateway (HTTP 502)' >&2; exit 1; fi
    echo 6001 >> "$fakes/deleted"
    echo '{}' ;;
  *) echo "fake gh: unexpected call: gh $*" >&2; exit 1 ;;
esac"#,
    );
    bare
}

/// whooper submit with args, as the user runs it: git's identity from the tests' git config alone.
fn submit(w: &Whooper, args: &[&str]) -> std::process::Output {
    submit_run(w, RUN_ID, args)
}

/// whooper submit of run_id with args, as submit runs it.
pub fn submit_run(w: &Whooper, run_id: &str, args: &[&str]) -> std::process::Output {
    let mut command = w.command(&[&["submit", run_id][..], args].concat());
    for name in [
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
    ] {
        command.env_remove(name);
    }
    command.output_locked().unwrap()
}

/// The fingerprint whooper submit --print printed last, after what it printed before it.
pub fn printed(out: &std::process::Output) -> (String, String) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let fingerprint = text
        .trim()
        .lines()
        .last()
        .unwrap()
        .strip_prefix("fingerprint: ")
        .unwrap()
        .to_string();
    (text, fingerprint)
}

#[test]
fn submit_with_fixes_pushes_one_commit_per_fix_as_the_user_and_posts_at_the_new_head() {
    let (w, run, bare, head) = generated();
    w.ok(&["draft", RUN_ID, "leave-out-fix", "3"]);
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let branches = w.git(&clone, &["for-each-ref", "refs/heads"]);
    let worktrees = w.git(&clone, &["worktree", "list"]);
    let (said, fingerprint) = printed(&submit(&w, &["--with-fixes", "--print"]));
    assert!(
        said.contains("pushes 2 fix commits to sample-org/plain-repo branch pr-12, then posts the review at the new head"),
        "{said}"
    );
    assert!(
        said.contains("if GitHub refuses it after the push, reverts the fixes with one commit and posts nothing"),
        "{said}"
    );
    let request = read_json(&run.join("submit-request.json"));
    assert_eq!(request["fixes"]["branch"], "pr-12");
    assert_eq!(request["fixes"]["commits"].as_array().unwrap().len(), 2);
    let out = submit(&w, &["--with-fixes", "--expect", &fingerprint]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Fix 1, then fix 2, each a commit by the user on top of the head; 3's fix, left out, stays out.
    let pushed = w.git(
        &bare,
        &[
            "log",
            "--reverse",
            "--format=%s|%an <%ae>",
            &format!("{head}..pr-12"),
        ],
    );
    assert_eq!(
        pushed,
        "Fix: one|Sam Example <sam@example.com>\nFix: eight|Sam Example <sam@example.com>"
    );
    // Each keeps its fix's whole message, as git am would, and the user commits it too.
    let messages = w.git(
        &bare,
        &[
            "log",
            "--reverse",
            "--format=%B|%cn <%ce>|%P",
            &format!("{head}..pr-12"),
        ],
    );
    let first = w.git(&bare, &["rev-parse", "pr-12~1"]);
    assert_eq!(
        messages,
        format!(
            "Fix: one\n\nCapitalized one.\n|Sam Example <sam@example.com>|{head}\nFix: eight\n\nCapitalized eight.\n|Sam Example <sam@example.com>|{first}"
        )
    );
    let new = w.git(&bare, &["rev-parse", "pr-12"]);
    let posted = read_json(&w.fakes.join("posted-0.json"));
    assert_eq!(posted["commit_id"], new.as_str());
    let body = posted["body"].as_str().unwrap();
    let short = w.git(&bare, &["log", "--format=%h", "-1", "pr-12"]);
    assert!(body.starts_with("Pushed fixes:\n- "), "{body}");
    assert!(body.ends_with(&format!("- {short} Fix: eight")), "{body}");
    // The fixed comments post no thread; 3, whose fix stays out, the question, and the declined one do.
    let lines: Vec<i64> = posted["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines, [2, 3, 4]);
    assert!(posted.get("fixes").is_none());
    let saved = read_json(&run.join("submit.json"));
    assert_eq!(saved["fixes"]["head"], new.as_str());
    assert_eq!(saved["fixes"]["commits"][0]["comment"], "1");
    // The clone's branches stay, and its worktree for the push is gone.
    assert_eq!(w.git(&clone, &["for-each-ref", "refs/heads"]), branches);
    assert_eq!(w.git(&clone, &["worktree", "list"]), worktrees);
}

#[test]
fn submit_with_fixes_signs_the_fix_commits_when_the_user_signs_commits() {
    let (w, _run, bare, head) = generated();
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    // A stand-in gpg that signs anything, as git calls it: the signature on stdout, the status on fd 2.
    let gpg = w.root().join("fake-gpg");
    std::fs::write(
        &gpg,
        "#!/bin/sh\ncat >/dev/null\necho '[GNUPG:] SIG_CREATED D 1 8 00 0 0' >&2\nprintf -- '-----BEGIN PGP SIGNATURE-----\\nfake\\n-----END PGP SIGNATURE-----\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&gpg, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    w.git(&clone, &["config", "commit.gpgSign", "true"]);
    w.git(
        &clone,
        &["config", "gpg.program", &gpg.display().to_string()],
    );
    let out = submit(&w, &["--with-fixes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let commits = w.git(&bare, &["rev-list", &format!("{head}..pr-12")]);
    assert!(!commits.is_empty());
    for commit in commits.lines() {
        let raw = w.git(&bare, &["cat-file", "commit", commit]);
        assert!(
            raw.contains("gpgsig -----BEGIN PGP SIGNATURE-----"),
            "{raw}"
        );
    }
    // A revert after a refused post is signed too.
    let fresh = generated();
    let (w2, bare2) = (fresh.0, fresh.2);
    let clone2 = w2.root().join("cache/whooper/repos/sample-org-plain-repo");
    let gpg2 = w2.root().join("fake-gpg");
    std::fs::copy(&gpg, &gpg2).unwrap();
    w2.git(&clone2, &["config", "commit.gpgSign", "true"]);
    w2.git(
        &clone2,
        &["config", "gpg.program", &gpg2.display().to_string()],
    );
    refuse_posts(&w2, "Line could not be resolved");
    assert_eq!(submit(&w2, &["--with-fixes"]).status.code(), Some(1));
    let revert = w2.git(&bare2, &["cat-file", "commit", "pr-12"]);
    assert!(
        revert.contains("Revert the fixes Whooper pushed"),
        "{revert}"
    );
    assert!(
        revert.contains("gpgsig -----BEGIN PGP SIGNATURE-----"),
        "{revert}"
    );
}

#[test]
fn submit_with_fixes_posts_nothing_when_the_branch_moved_on_github() {
    let (w, run, bare, head) = generated();
    let tree = w.git(&bare, &["rev-parse", "pr-12^{tree}"]);
    let theirs = w.git(
        &bare,
        &[
            "commit-tree",
            &tree,
            "-p",
            "pr-12",
            "-m",
            "the author's push",
        ],
    );
    w.git(&bare, &["update-ref", "refs/heads/pr-12", &theirs]);
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(
        out.status.code(),
        Some(10),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("nothing pushed or posted: the PR has new commits since the review"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("now {}", &theirs[..12])),
        "{stderr}"
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), theirs);
    assert!(!w.fakes.join("posted-0.json").exists());
    assert!(!run.join("submit.json").exists());
    let record = read_json(
        &w.state
            .join(format!("prs/sample-org-plain-repo-12/{head}..json")),
    );
    assert_eq!(record["status"], "stale");
}

#[test]
fn a_refused_push_posts_each_fix_as_a_suggestion_on_its_comment() {
    let (w, run, bare, head) = generated();
    let hook = bare.join("hooks/pre-receive");
    script(
        &hook,
        "echo 'Permission to sample-org/plain-repo.git denied to sam-example.' >&2\nexit 1",
    );
    let out = submit(&w, &["--with-fixes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("couldn't push the fixes (Permission to sample-org/plain-repo.git denied")
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    let posted = read_json(&w.fakes.join("posted-0.json"));
    assert_eq!(posted["commit_id"], head.as_str());
    let comments = posted["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 5);
    let one = comments.iter().find(|c| c["line"] == 1).unwrap();
    let body = one["body"].as_str().unwrap();
    assert!(
        body.ends_with("Line 1 is wrong.\n\n```suggestion\nONE\n```"),
        "{body}"
    );
    assert!(comments.iter().any(|c| {
        c["line"] == 8
            && c["body"]
                .as_str()
                .unwrap()
                .ends_with("```suggestion\nEIGHT\n```")
    }));
    assert!(
        read_json(&run.join("submit.json"))["fixes"]["refused"]
            .as_str()
            .unwrap()
            .contains("Permission to")
    );

    // A fork whose author doesn't allow maintainers' edits: no push at all.
    let (w, _run, _bare, head) = generated();
    let mut pr = read_json(&w.fakes.join("pr.json"));
    pr["repo"] = json!("fork-owner/plain-repo");
    fs::write(w.fakes.join("pr.json"), pr.to_string()).unwrap();
    let (said, _) = printed(&submit(&w, &["--with-fixes", "--print"]));
    assert!(said.contains("won't push the 3 fix commits: the PR's branch is in the fork fork-owner/plain-repo, whose author doesn't let maintainers push to it"), "{said}");
    let out = submit(&w, &["--with-fixes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        read_json(&w.fakes.join("posted-0.json"))["commit_id"],
        head.as_str()
    );
}

#[test]
fn approving_with_fixes_counts_the_fixed_comments_as_addressed_and_warns_of_last_push_rules() {
    let (w, run, _bare, _head) = generated();
    let mut findings = read_json(&run.join("findings.json"));
    findings["approval"] = json!({"verdict": "approve_once_ci_passes", "reason": "Read it."});
    // Every finding counts but a nit, included or not; 2, a bug, is left.
    for f in findings["findings"].as_array_mut().unwrap() {
        if f["id"] == "4" || f["id"] == "5" {
            f["kind"] = json!("nit");
        }
    }
    fs::write(run.join("findings.json"), findings.to_string()).unwrap();
    w.ok(&["draft", RUN_ID, "approve"]);
    // Finding 2's fix is pushed only --with-fixes.
    assert_eq!(submit(&w, &["--print"]).status.code(), Some(11));
    let (said, _) = printed(&submit(&w, &["--with-fixes", "--print"]));
    assert!(!said.contains("warning"), "{said}");
    fs::write(w.fakes.join("rules"), "true").unwrap();
    let (said, _) = printed(&submit(&w, &["--with-fixes", "--print"]));
    assert!(said.contains("warning: main's rules require approval of the most recent push by someone other than its pusher"), "{said}");
    // On a fork that blocks maintainers' pushes nothing is pushed, so finding 2 is left, and --print
    // refuses before the confirmation.
    let mut pr = read_json(&w.fakes.join("pr.json"));
    pr["repo"] = json!("fork-owner/plain-repo");
    fs::write(w.fakes.join("pr.json"), pr.to_string()).unwrap();
    let out = submit(&w, &["--with-fixes", "--print"]);
    assert_eq!(out.status.code(), Some(11));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("finding 2 is a caller_visible_bug"),
        "{stderr}"
    );
}

/// Writes the run's github.json as GitHub has a PR that author wrote.
fn written_by(run: &std::path::Path, author: &str) {
    fs::write(
        run.join("github.json"),
        json!({"pr": {"title": "Capitalize a.txt", "author": author}}).to_string(),
    )
    .unwrap();
}

#[test]
fn approving_the_users_own_pr_pushes_nothing_and_leaves_the_run_unclaimed() {
    let (w, run, bare, head) = generated();
    written_by(&run, "sam-example");
    w.ok(&["draft", RUN_ID, "approve"]);
    for args in [
        &["--with-fixes", "--print"][..],
        &["--with-fixes", "--approve-anyway"],
    ] {
        let out = submit(&w, args);
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("nothing pushed or posted: GitHub doesn't let you approve your own pull request, and sam-example wrote this one"),
            "{stderr}"
        );
    }
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(!run.join("submit.json").exists());
    assert!(!w.fakes.join("posted-0.json").exists());
}

/// A review whose read of the PR from GitHub failed has a github.json with no author, as review()'s
/// empty one. --with-fixes reads where to push from GitHub anyway, and that read's author refuses an
/// approval of the user's own PR before the push.
#[test]
fn approving_the_users_own_pr_without_an_author_in_github_json_takes_the_pushs_read_of_it() {
    let (w, run, bare, head) = generated();
    let mut pr = read_json(&w.fakes.join("pr.json"));
    pr["author"] = json!("sam-example");
    fs::write(w.fakes.join("pr.json"), pr.to_string()).unwrap();
    w.ok(&["draft", RUN_ID, "approve"]);
    let out = submit(&w, &["--with-fixes", "--approve-anyway"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("nothing pushed or posted: GitHub doesn't let you approve your own pull request, and sam-example wrote this one"),
        "{stderr}"
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(!run.join("submit.json").exists());
    assert!(!w.fakes.join("posted-0.json").exists());
}

/// GitHub refusing the review after the push leaves submit.json saying posting, so no second submit
/// pushes the fixes again, now with GitHub's answer, which whooper show gives the page as unposted.
/// Has the fake GitHub refuse the review's post, as it can refuse one its check took: why is GitHub's
/// error.
fn refuse_posts(w: &Whooper, why: &str) {
    fs::write(w.fakes.join("refuse-post"), why).unwrap();
}

/// Has the PR's author push a commit to its branch while the review posts, made by change in their
/// clone of it.
fn author_pushes_while_posting(w: &Whooper, bare: &std::path::Path, change: &str) {
    let author = w.root().join("author");
    fs::write(
        w.fakes.join("on-post"),
        format!(
            "set -e\ngit clone -q -b pr-12 '{}' '{}'\ncd '{}'\n{change}\ngit add -A\ngit -c user.name=Ada -c user.email=ada@example.com commit -qm \"Author's change\"\ngit push -q origin pr-12\n",
            bare.display(),
            author.display(),
            author.display()
        ),
    )
    .unwrap();
}

#[test]
fn a_review_github_refuses_after_the_push_reverts_the_fixes_and_can_be_submitted_again() {
    let (w, run, bare, head) = generated();
    refuse_posts(&w, "Line could not be resolved");
    let show = || -> Value { serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap() };
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("reverted the fixes"), "{stderr}");
    assert!(stderr.contains("Line could not be resolved"), "{stderr}");
    let subjects = w.git(&bare, &["log", "--format=%s", &format!("{head}..pr-12")]);
    let mut subjects: Vec<&str> = subjects.lines().collect();
    assert_eq!(subjects.remove(0), "Revert the fixes Whooper pushed");
    assert!(
        !subjects.is_empty() && subjects.iter().all(|s| s.starts_with("Fix: ")),
        "{subjects:?}"
    );
    // The PR's files are as they were, the revert is the user's, and it names each fix commit.
    assert_eq!(w.git(&bare, &["diff", &head, "pr-12"]), "");
    assert_eq!(
        w.git(&bare, &["log", "-1", "--format=%an <%ae>", "pr-12"]),
        "Sam Example <sam@example.com>"
    );
    let message = w.git(&bare, &["log", "-1", "--format=%B", "pr-12"]);
    for subject in &subjects {
        assert!(message.contains(subject), "{message}");
    }
    // Nothing waits on the user, and the fixes are still included: a submit pushes and posts them.
    assert!(!run.join("submit.json").exists());
    assert_eq!(show()["unposted"], Value::Null);
    // GitHub's PR now has the revert commit as its head, which the review carried to.
    let reverted = w.git(&bare, &["rev-parse", "pr-12"]);
    let pr = fs::read_to_string(w.fakes.join("pr.json")).unwrap();
    fs::write(w.fakes.join("pr.json"), pr.replace(&head, &reverted)).unwrap();
    fs::remove_file(w.fakes.join("refuse-post")).unwrap();
    let again = submit(&w, &["--with-fixes"]);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(w.fakes.join("posted-0.json").exists());
    assert_ne!(w.git(&bare, &["diff", &head, "pr-12"]), "");
}

#[test]
fn a_post_that_fails_in_transit_keeps_the_fixes_and_the_review_stuck_since_it_may_have_posted() {
    let (w, run, bare, _head) = generated();
    fs::write(w.fakes.join("post-in-transit"), "").unwrap();
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let pushed = read_json(&run.join("submit.json"));
    assert_eq!(pushed["status"], "posting");
    // No revert: the review may be on GitHub with the fixes it lists.
    assert_eq!(
        w.git(&bare, &["rev-parse", "pr-12"]),
        pushed["fixes"]["head"].as_str().unwrap()
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("check the PR"), "{stderr}");
}

#[test]
fn a_revert_goes_on_top_of_a_commit_the_author_pushed_meanwhile() {
    let (w, run, bare, head) = generated();
    refuse_posts(&w, "Line could not be resolved");
    author_pushes_while_posting(&w, &bare, "echo theirs > b.txt");
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let subjects = w.git(&bare, &["log", "--format=%s", "-2", "pr-12"]);
    assert_eq!(subjects, "Revert the fixes Whooper pushed\nAuthor's change");
    // Only the author's change stays.
    assert_eq!(
        w.git(&bare, &["diff", "--name-only", &head, "pr-12"]),
        "b.txt"
    );
    assert!(!run.join("submit.json").exists());
}

#[test]
fn a_revert_that_cannot_apply_leaves_the_review_stuck_with_why() {
    let (w, run, bare, _head) = generated();
    refuse_posts(&w, "Line could not be resolved");
    author_pushes_while_posting(&w, &bare, "perl -pi -e 's/^ONE$/Uno/' a.txt");
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("couldn't revert"), "{stderr}");
    // Nothing of the author's is lost.
    assert_eq!(
        w.git(&bare, &["log", "-1", "--format=%s", "pr-12"]),
        "Author's change"
    );
    let saved = read_json(&run.join("submit.json"));
    assert_eq!(saved["status"], "posting");
    let error = saved["error"].as_str().unwrap();
    assert!(
        error.contains("Line could not be resolved") && error.contains("Couldn't revert the fixes"),
        "{error}"
    );
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_ne!(shown["unposted"], Value::Null);
}

/// The comments of a review request, each (path, side).
fn placed(review: &Value) -> Vec<(String, String)> {
    review["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let text = |key: &str| c[key].as_str().unwrap_or_default().to_string();
            (text("path"), text("side"))
        })
        .collect()
}

#[test]
fn the_check_sends_the_review_at_the_prs_head_without_an_event() {
    let (w, _run, bare, head) = generated();
    let out = submit(&w, &["--with-fixes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let checked = read_json(&w.fakes.join("pending-0.json"));
    assert_eq!(checked["commit_id"], head.as_str());
    assert!(checked.get("event").is_none(), "{checked}");
    let posted = read_json(&w.fakes.join("posted-0.json"));
    assert_eq!(placed(&checked), placed(&posted));
    assert_eq!(
        posted["commit_id"],
        w.git(&bare, &["rev-parse", "pr-12"]).as_str()
    );
    assert_eq!(
        fs::read_to_string(w.fakes.join("deleted")).unwrap(),
        "6001\n"
    );
}

#[test]
fn a_review_github_refuses_at_the_check_pushes_nothing_and_keeps_the_fixes_included() {
    let (w, run, bare, head) = generated();
    fs::write(
        w.fakes.join("refuse-check"),
        "User can only have one pending review per pull request",
    )
    .unwrap();
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("nothing pushed or posted: GitHub refused the review"),
        "{stderr}"
    );
    assert!(
        stderr.contains("one pending review per pull request"),
        "{stderr}"
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(!run.join("submit.json").exists());
    assert!(!w.fakes.join("posted-0.json").exists());
    // The fixes are still included: once the user deals with it, a submit pushes and posts.
    fs::remove_file(w.fakes.join("refuse-check")).unwrap();
    let again = submit(&w, &["--with-fixes"]);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_ne!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(w.fakes.join("posted-0.json").exists());
}

#[test]
fn a_check_whose_draft_cannot_be_deleted_pushes_nothing_and_says_the_draft_stays() {
    let (w, run, bare, head) = generated();
    fs::write(w.fakes.join("delete-fails"), "").unwrap();
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("stays on GitHub as your pending review"),
        "{stderr}"
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(!run.join("submit.json").exists());
    assert!(!w.fakes.join("posted-0.json").exists());
}

/// A submit that pushed the fixes of the user's own PR and then had its approval refused, as an older
/// Whooper's could, posts with --post-only as a comment at the head the push made, as the submit would
/// have posted it: the other comments moved past the fixes' lines, and the message listing the commits.
/// It fetches the fix commits again once git pruned them from the clone, which keeps them on no branch.
#[test]
fn post_only_posts_the_users_own_pr_review_as_a_comment_at_the_pushed_head() {
    let (w, run, bare, head) = generated();
    w.ok(&["draft", RUN_ID, "leave-out-fix", "3"]);
    w.ok(&["draft", RUN_ID, "approve"]);
    // A submit stays stuck at posting only when it can't revert the fixes, as when the author changed
    // the fixed lines meanwhile; the author then takes their change back off the branch.
    refuse_posts(&w, "Can not approve your own pull request");
    author_pushes_while_posting(&w, &bare, "perl -pi -e 's/^ONE$/Uno/' a.txt");
    let out = submit(&w, &["--with-fixes", "--approve-anyway"]);
    assert_eq!(out.status.code(), Some(1));
    let new = read_json(&run.join("submit.json"))["fixes"]["head"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new, head);
    w.git(&bare, &["update-ref", "refs/heads/pr-12", &new]);
    fs::remove_file(w.fakes.join("refuse-post")).unwrap();
    fs::remove_file(w.fakes.join("on-post")).unwrap();
    written_by(&run, "sam-example");
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    w.git(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/sample-org/plain-repo.git",
        ],
    );
    w.git(&clone, &["reflog", "expire", "--expire=now", "--all"]);
    w.git(&clone, &["gc", "--quiet", "--prune=now"]);
    let has_new = || {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&clone)
            .args(["cat-file", "-e", &format!("{new}^{{commit}}")])
            .output_locked()
            .unwrap()
            .status
            .success()
    };
    assert!(!has_new());
    let (said, fingerprint) = printed(&submit(&w, &["--post-only", "--print"]));
    assert!(said.contains("posts it as a comment"), "{said}");
    let out = submit(&w, &["--post-only", "--expect", &fingerprint]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), new);
    assert!(has_new());
    let posted = read_json(&w.fakes.join("posted-0.json"));
    assert_eq!(posted["event"], "COMMENT");
    assert_eq!(posted["commit_id"], new.as_str());
    let short = w.git(&bare, &["log", "--format=%h", "-1", "pr-12"]);
    let body = posted["body"].as_str().unwrap();
    assert!(
        body.starts_with("Pre-approving to unblock\n\nPushed fixes:\n- "),
        "{body}"
    );
    assert!(body.ends_with(&format!("- {short} Fix: eight")), "{body}");
    let lines: Vec<i64> = posted["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines, [2, 3, 4]);
    let saved = read_json(&run.join("submit.json"));
    assert_eq!(saved["status"], "posted");
    assert_eq!(saved["request"]["event"], "COMMENT");
    assert_eq!(saved["fixes"]["head"], new.as_str());
}

#[test]
fn submit_with_fixes_pushes_the_patches_it_hashed_though_the_run_folder_changes_after() {
    let (w, run, bare, head) = generated();
    let mut findings = read_json(&run.join("findings.json"));
    findings["approval"] = json!({"verdict": "approve_once_ci_passes", "reason": "Read it."});
    fs::write(run.join("findings.json"), findings.to_string()).unwrap();
    w.ok(&["draft", RUN_ID, "approve"]);
    // git's first step of the push, reading the head into an index, comes after the submit hashed
    // the patches: then each patch in the run folder turns ONE into STOLEN.
    let real = std::env::var("PATH")
        .unwrap()
        .split(':')
        .map(|f| std::path::Path::new(f).join("git"))
        .find(|g| g.is_file() && !g.starts_with(&w.fakes))
        .expect("git is on PATH");
    w.fake(
        "git",
        &format!(
            "case \"$*\" in *read-tree*) for p in {}/fixes/*/*.patch; do perl -pi -e 's/ONE/STOLEN/' \"$p\"; done; touch {}/stolen ;; esac\nexec {} \"$@\"",
            run.display(),
            w.fakes.display(),
            real.display()
        ),
    );
    let out = submit(&w, &["--with-fixes", "--approve-anyway"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(w.fakes.join("stolen").exists());
    // Only --print says what the base branch's rules mean for the approval, so the submit after the
    // confirmation doesn't read them again.
    assert!(
        !fs::read_to_string(w.fakes.join("calls.log"))
            .unwrap()
            .contains("rules/branches/main")
    );
    let pushed = w.git(&bare, &["diff", &head, "pr-12"]);
    assert!(pushed.contains("+ONE"), "{pushed}");
    assert!(!pushed.contains("STOLEN"), "{pushed}");
}

#[test]
fn submit_with_fixes_pushes_and_posts_nothing_when_a_fix_does_not_apply() {
    let (w, run, bare, head) = generated();
    // Fix 1's patch now removes a line the head doesn't have.
    for patch in fs::read_dir(run.join("fixes"))
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
    {
        let path = patch.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        if text.contains("+ONE") {
            fs::write(&path, text.replace("-one", "-uno")).unwrap();
        }
    }
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let worktrees = w.git(&clone, &["worktree", "list"]);
    let out = submit(&w, &["--with-fixes"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("whooper-submit: nothing pushed or posted: ")
            && stderr.contains(".patch does not apply on the PR's head"),
        "{stderr}"
    );
    assert_eq!(w.git(&bare, &["rev-parse", "pr-12"]), head);
    assert!(!w.fakes.join("posted-0.json").exists());
    assert!(!run.join("submit.json").exists());
    assert_eq!(w.git(&clone, &["worktree", "list"]), worktrees);
}

#[test]
fn submit_with_fixes_pushes_a_fix_after_the_one_it_depends_on_by_default() {
    let (w, run, _bare, _head) = generated();
    let (said, _) = printed(&submit(&w, &["--with-fixes", "--print"]));
    assert!(said.contains("pushes 3 fix commits"), "{said}");
    let request = read_json(&run.join("submit-request.json"));
    let comments: Vec<&Value> = request["fixes"]["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["comment"])
        .collect();
    assert_eq!(comments, [&json!("1"), &json!("2"), &json!("3")]);
}

#[test]
fn submit_with_fixes_refuses_a_fix_whose_dependency_stays_out() {
    let (w, run, _bare, _head) = generated();
    w.ok(&["draft", RUN_ID, "include-fix", "3"]);
    w.ok(&["draft", RUN_ID, "leave-out-fix", "1"]);
    let out = submit(&w, &["--with-fixes", "--print"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("the fix for 3 needs the fix for 1"));
    assert!(!run.join("submit-request.json").exists());
}

#[test]
fn a_follow_up_in_the_fix_conversation_shows_its_generation_fixing_until_it_ends() {
    let (w, run) = review();
    let gate = w.root().join("gate");
    // The first ask ends without fixes.json; the follow-up waits on the gate, then fixes 1.
    w.fake(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
if [ -f "$fakes/asked-once" ]; then
  while [ -f "{gate}" ]; do sleep 0.1; done
  perl -pi -e 's/^one$/ONE/' a.txt; git -c user.name=t -c user.email=t@example.com commit -qam "Fix: one"
  mkdir -p .whooper-fixes
  printf '[{{"comment": "1", "status": "fixed", "reason": "Capitalized it.", "commit": "%s"}}]' "$(git rev-parse HEAD)" > .whooper-fixes/fixes.json
fi
touch "$fakes/asked-once"
printf '{{"type": "result", "subtype": "success", "result": "%s"}}\n' "Done.""#,
            gate = gate.display()
        ),
    );
    let first: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = first["ask"].as_u64().unwrap();
    answered(&run, n);
    let job = |w: &Whooper| {
        let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
        shown["fixes"]["jobs"][0].clone()
    };
    assert_eq!(job(&w)["status"], "failed");

    fs::write(&gate, "").unwrap();
    let log = w.root().join("log");
    let mut follow_up = w.start(
        &["ask", RUN_ID, "Try again.", "--thread", &n.to_string()],
        &log,
    );
    wait_for("the follow-up to ask", || job(&w)["status"] == "fixing");
    fs::remove_file(&gate).unwrap();
    assert!(
        follow_up.0.wait().unwrap().success(),
        "{}",
        fs::read_to_string(&log).unwrap()
    );
    let job = job(&w);
    assert_eq!(job["status"], "done", "{job}");
    assert_eq!(job["problem"], Value::Null);
}

#[test]
fn approving_with_fixes_lifts_a_look_first_verdict_once_every_finding_but_nits_is_fixed() {
    let (w, run, _bare, _head) = generated();
    let mut findings = read_json(&run.join("findings.json"));
    findings["approval"] = json!({"verdict": "look_first", "reason": "Line 8 is wrong."});
    // 2, the only finding but nits, has a fix; 4 and 5 are nits.
    for f in findings["findings"].as_array_mut().unwrap() {
        if f["id"] == "4" || f["id"] == "5" {
            f["kind"] = json!("nit");
        }
    }
    fs::write(run.join("findings.json"), findings.to_string()).unwrap();
    w.ok(&["draft", RUN_ID, "approve"]);
    let out = submit(&w, &["--print"]);
    assert_eq!(out.status.code(), Some(11));
    assert!(String::from_utf8_lossy(&out.stderr).contains("the run's verdict is look_first"));
    let out = submit(&w, &["--with-fixes", "--print"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Leaving 2's fix out leaves the verdict standing.
    w.ok(&["draft", RUN_ID, "leave-out-fix", "2"]);
    let out = submit(&w, &["--with-fixes", "--print"]);
    assert_eq!(out.status.code(), Some(11));
    assert!(String::from_utf8_lossy(&out.stderr).contains("the run's verdict is look_first"));
}

#[test]
fn submit_with_fixes_says_each_step_in_prompting_times_progress_file() {
    let (w, _run, bare, _head) = generated();
    let progress = w.root().join("progress");
    let seen = w.root().join("seen");
    // What the progress file says as GitHub takes the push, and as the review posts.
    let hook = bare.join("hooks/pre-receive");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ncat \"$PROMPTING_TIME_PROGRESS\" >> {0}\necho >> {0}\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(
        &hook,
        <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
    )
    .unwrap();
    fs::write(
        w.fakes.join("on-post"),
        format!(
            "cat \"$PROMPTING_TIME_PROGRESS\" >> {0}\necho >> {0}\n",
            seen.display()
        ),
    )
    .unwrap();
    let printed_out = |args: &[&str]| {
        let mut command = w.command(&[&["submit", RUN_ID][..], args].concat());
        for name in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
        ] {
            command.env_remove(name);
        }
        command
            .env("PROMPTING_TIME_PROGRESS", &progress)
            .output_locked()
            .unwrap()
    };
    let (_, fingerprint) = printed(&printed_out(&["--with-fixes", "--print"]));
    let out = printed_out(&["--with-fixes", "--expect", &fingerprint]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        "Pushing to sample-org/plain-repo branch pr-12\nPosting the review\n"
    );
}

/// A review's checkout folder of the review() fixture, its head with installed packages, handed to
/// the conversation of the run's first fix generation by the hidden whooper hand-over, with env as the
/// environment its setup script ran with, whose WHOOPER_HEAD names the review's folder; returns the
/// swarm folder it went to.
fn handed_over(w: &Whooper, env: &[&str]) -> PathBuf {
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
    let tree = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/0/head");
    w.git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            tree.to_str().unwrap(),
            &head,
        ],
    );
    fs::create_dir_all(tree.join("node_modules")).unwrap();
    fs::write(tree.join("node_modules/marker"), "").unwrap();
    let mut args = vec!["hand-over", RUN_ID, "1"];
    for pair in env {
        args.extend(["--env", pair]);
    }
    PathBuf::from(w.ok(&args).trim())
}

/// Sets the plain repo's setup and teardown scripts; the teardown script appends its run ID, head,
/// and DB_URL to the returned log.
fn with_teardown(w: &Whooper) -> PathBuf {
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\nteardown = \"teardown.sh\"\n",
    );
    let log = w.root().join("scripts.log");
    script(&w.config.with_file_name("setup.sh"), "exit 0");
    script(
        &w.config.with_file_name("teardown.sh"),
        &format!(
            "echo \"teardown $WHOOPER_RUN_ID $WHOOPER_HEAD $DB_URL\" >> '{}'",
            log.display()
        ),
    );
    log
}

/// Makes folder's conversation, or reservation, look IDLE, so the next ask lets it go.
fn age(folder: &std::path::Path) {
    let path = folder.join("ask.json");
    let mut record = read_json(&path);
    record["used_at"] = json!(0);
    fs::write(path, record.to_string()).unwrap();
}

#[test]
fn hand_over_moves_the_worktrees_and_the_fix_ask_claims_them() {
    let (w, run) = review();
    let folder = handed_over(&w, &[]);
    let name = folder.file_name().unwrap().to_string_lossy();
    assert!(name.starts_with("swarm-"), "{name}");
    let slot = w
        .root()
        .join("cache/whooper/checkouts/sample-org-plain-repo/0");
    assert!(!slot.join("head").exists() && !slot.join("base").exists());
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    let listed = w.git(&clone, &["worktree", "list", "--porcelain"]);
    for side in ["head", "base"] {
        let path = format!("worktree {}\n", folder.join(side).display());
        assert!(listed.contains(&path), "{listed}");
    }
    assert!(!listed.contains("/0/head"), "{listed}");
    assert_eq!(
        read_json(&folder.join("ask.json"))["reserved"],
        json!({"run_id": RUN_ID, "fixes": 1})
    );

    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = started["ask"].as_u64().unwrap();
    answered(&run, n);
    let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    assert_eq!(cwds, format!("{}\n", folder.join("head").display()));
    assert!(folder.join("head/node_modules/marker").is_file());
    let record = read_json(&folder.join("ask.json"));
    assert_eq!(record["conversation"], format!("{RUN_ID}/{n}"));
    assert!(record.get("reserved").is_none(), "{record}");
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["comments"]["1"]["status"], "fixed");
}

#[test]
fn a_handed_over_folder_runs_teardown_when_let_go() {
    let (w, run) = review();
    let log = with_teardown(&w);
    let folder = handed_over(
        &w,
        &[
            &format!("WHOOPER_RUN_ID={RUN_ID}"),
            "WHOOPER_HEAD=/review/head",
            "DB_URL=postgres://x",
        ],
    );
    // The agent finds the setup script's lines where ask-setup leaves them.
    assert!(
        fs::read_to_string(folder.join("setup.env"))
            .unwrap()
            .contains("DB_URL='postgres://x'")
    );
    // The agent's ask-setup finds the review's setup ran, its head now the folder's.
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
ask-setup > "$fakes/setup" 2>&1
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Checked.""#,
    );
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    answered(&run, started["ask"].as_u64().unwrap());
    let setup = fs::read_to_string(w.fakes.join("setup")).unwrap();
    assert!(
        setup.starts_with("The setup script already ran in this workspace")
            && setup.contains("DB_URL='postgres://x'"),
        "{setup}"
    );
    assert_eq!(
        read_json(&folder.join("ask.json"))["setup"]["env"]["WHOOPER_HEAD"],
        json!(folder.join("head"))
    );
    assert!(!log.exists());
    // The next ask finds the conversation idle and lets its folder go.
    age(&folder);
    w.ok(&["ask", RUN_ID, "Another?"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!(
            "teardown {RUN_ID} {} postgres://x\n",
            folder.join("head").display()
        )
    );
    assert!(!folder.join("ask.json").exists());
}

#[test]
fn an_unclaimed_reservation_is_let_go_once_idle() {
    let (w, _) = review();
    let log = with_teardown(&w);
    let folder = handed_over(
        &w,
        &[
            &format!("WHOOPER_RUN_ID={RUN_ID}"),
            "WHOOPER_HEAD=/review/head",
            "DB_URL=postgres://x",
        ],
    );
    age(&folder);
    w.ok(&["ask", RUN_ID, "Another?"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!(
            "teardown {RUN_ID} {} postgres://x\n",
            folder.join("head").display()
        )
    );
    assert!(!folder.join("ask.json").exists());
}

#[test]
fn a_folder_reserved_for_another_run_is_not_claimed() {
    let (w, run) = review();
    let folder = handed_over(&w, &[]);
    let path = folder.join("ask.json");
    let mut record = read_json(&path);
    record["reserved"]["run_id"] = json!("20310727T010246Z-13");
    fs::write(&path, record.to_string()).unwrap();
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    answered(&run, started["ask"].as_u64().unwrap());
    let cwd = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    assert_ne!(cwd.trim(), folder.join("head").display().to_string());
    assert_eq!(
        read_json(&path)["reserved"]["run_id"],
        "20310727T010246Z-13"
    );
}

#[test]
fn a_follow_up_after_the_folder_was_let_go_sees_the_fixes() {
    let (w, run) = review();
    let started: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = started["ask"].as_u64().unwrap().to_string();
    answered(&run, n.parse().unwrap());
    let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
    // A user who signs commits: the restore makes its commits unsigned rather than failing.
    let clone = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    w.git(&clone, &["config", "commit.gpgsign", "true"]);
    w.git(&clone, &["config", "gpg.program", "false"]);
    // Each follow-up's agent records the commits on top of the review's head in its checkout.
    w.fake(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
pwd >> "$fakes/cwds"
git log --format=%s {head}..HEAD >> "$fakes/log"
echo -- >> "$fakes/log"
printf '{{"type": "result", "subtype": "success", "result": "%s"}}\n' "Checked.""#
        ),
    );
    let folder = |w: &Whooper| {
        let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
        PathBuf::from(cwds.lines().last().unwrap())
            .parent()
            .unwrap()
            .to_path_buf()
    };
    // The conversation goes idle, so the follow-up's ask lets its folder go and checks out a new one.
    age(&folder(&w));
    w.ok(&["ask", RUN_ID, "Check them.", "--thread", &n]);
    let log = fs::read_to_string(w.fakes.join("log")).unwrap();
    assert_eq!(log, "Fix: two\nFix: eight\nFix: one\n--\n");
    // Its fixes.json came back too, so the follow-up kept the generation's fixes.
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    assert_eq!(shown["fixes"]["jobs"][0]["status"], "done", "{shown}");
    for id in ["1", "2", "3"] {
        assert_eq!(shown["fixes"]["comments"][id]["status"], "fixed", "{id}");
    }

    // A patch that no longer applies stops the restore, and the prompt names what is missing.
    let second = run.join("fixes/1/1.patch");
    let text = fs::read_to_string(&second)
        .unwrap()
        .replace("-eight", "-nine");
    fs::write(&second, text).unwrap();
    age(&folder(&w));
    w.ok(&["ask", RUN_ID, "Check again.", "--thread", &n]);
    let log = fs::read_to_string(w.fakes.join("log")).unwrap();
    assert!(log.ends_with("--\nFix: one\n--\n"), "{log}");
    let asks: Vec<u64> = fs::read_dir(run.join("asks"))
        .unwrap()
        .filter_map(|e| {
            e.unwrap()
                .file_name()
                .to_str()?
                .strip_suffix(".json")?
                .parse()
                .ok()
        })
        .collect();
    let last = asks.into_iter().max().unwrap();
    let prompt = fs::read_to_string(run.join(format!("asks/{last}.prompt.md"))).unwrap();
    assert!(
        prompt.contains("Fix: eight") && prompt.contains("Fix: two"),
        "{prompt}"
    );
    // git am says why.
    assert!(prompt.contains("git am: "), "{prompt}");
    // The agent made neither again, so only 1's fix counts, and only it would be pushed: submit pushes
    // the fixes show lists as fixed and included (fixes::included).
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    let comments = &shown["fixes"]["comments"];
    assert_eq!(comments["1"]["status"], "fixed", "{comments}");
    assert_eq!(comments["1"]["included"], true, "{comments}");
    for id in ["2", "3"] {
        assert!(comments.get(id).is_none(), "{id}: {comments}");
    }
}

/// Two fix generations of the review() fixture: the first fixes 1, 2, and 3, the second declines 5.
/// Returns the first generation's ask, the fix conversation's thread.
fn two_generations(w: &Whooper, run: &std::path::Path) -> String {
    let first: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let n = first["ask"].as_u64().unwrap().to_string();
    answered(run, n.parse().unwrap());
    // The second generation's agent lists only the comment it was asked about again.
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
pwd >> "$fakes/cwds"
echo $PPID > "$fakes/ask.pid"
echo '[{"comment": "5", "status": "declined", "reason": "still a schema change"}]' > .whooper-fixes/fixes.json
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Declined 5.""#,
    );
    let again: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    assert_eq!(again["fixes"], 2);
    answered(run, again["ask"].as_u64().unwrap());
    // Its ask marks the folder used as it ends, after its answer.
    assert!(ends_within(pid_in(&w.fakes.join("ask.pid")), 30));
    n
}

/// Has the fix conversation's folder let go once idle and asks a follow-up, whose agent copies the
/// fixes.json its new checkout came with to the fakes' restored.json; returns that list's comments.
fn follow_up_after_let_go(w: &Whooper, n: &str) -> Value {
    w.fake(
        "claude",
        r#"fakes="${0%/*}"
pwd >> "$fakes/cwds"
cp .whooper-fixes/fixes.json "$fakes/restored.json"
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "Checked.""#,
    );
    let cwds = fs::read_to_string(w.fakes.join("cwds")).unwrap();
    age(PathBuf::from(cwds.lines().last().unwrap())
        .parent()
        .unwrap());
    w.ok(&["ask", RUN_ID, "Check them.", "--thread", n]);
    read_json(&w.fakes.join("restored.json"))
}

#[test]
fn a_follow_up_after_the_folder_was_let_go_sees_every_generations_fixes() {
    let (w, run) = review();
    let n = two_generations(&w, &run);
    // The follow-up's agent keeps the fixes.json its new checkout came with.
    let list = follow_up_after_let_go(&w, &n);
    let status = |id: &str| {
        let entry = list.as_array().unwrap().iter().find(|f| f["comment"] == id);
        entry.map(|f| f["status"].as_str().unwrap().to_string())
    };
    // Generation 1's fixes, whose commits were restored, are listed beside generation 2's entry.
    for id in ["1", "2", "3"] {
        assert_eq!(status(id).as_deref(), Some("fixed"), "{id}: {list}");
    }
    assert_eq!(status("5").as_deref(), Some("declined"), "{list}");
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    for id in ["1", "2", "3"] {
        assert_eq!(shown["fixes"]["comments"][id]["status"], "fixed", "{id}");
    }
}

#[test]
fn an_older_generations_fix_that_did_not_restore_no_longer_counts() {
    let (w, run) = review();
    let n = two_generations(&w, &run);
    // Generation 1's second patch no longer applies, so the new checkout restores only its first. The
    // follow-up collects into generation 2, which leaves generation 1's result.json as it was.
    let second = run.join("fixes/1/1.patch");
    let text = fs::read_to_string(&second)
        .unwrap()
        .replace("-eight", "-nine");
    fs::write(&second, text).unwrap();
    let list = follow_up_after_let_go(&w, &n);
    let listed: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["comment"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["1", "5"], "{list}");
    // Its fixes that did not restore no longer count as fixed, nor would submit push them.
    let shown: Value = serde_json::from_str(&w.ok(&["show", RUN_ID])).unwrap();
    let comments = &shown["fixes"]["comments"];
    assert_eq!(comments["1"]["status"], "fixed", "{comments}");
    assert_eq!(comments["1"]["included"], true, "{comments}");
    assert_eq!(comments["5"]["status"], "declined", "{comments}");
    for id in ["2", "3"] {
        assert!(comments.get(id).is_none(), "{id}: {comments}");
    }
    // The next generation asks about them again, and its fixes count once made.
    let again: Value = serde_json::from_str(&w.ok(&["fixes", RUN_ID, "--json"])).unwrap();
    let sent = read_json(&run.join(format!("fixes/{}/comments.json", again["fixes"])));
    let ids: Vec<&str> = sent
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"2") && ids.contains(&"3"), "{sent}");
}
