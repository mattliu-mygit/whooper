//! Black-box tests of a review's stack (src/stack.rs), which the walkthrough's stack map draws: a
//! review saves stack.json, the PRs below its PR down to the trunk and those built on it, and names it
//! in the prompt; whooper show gives it to the page; a sync reads it again for each review in a stack,
//! one read per stack, and reads it once for a review that saved none; a read stops at 40 PRs; and
//! whooper reviews takes each listed stack's positions, size, and PRs from the stacks saved. gh is
//! common.rs's fake_github.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;
use serde_json::{Value, json};

const REPO: &str = "example-org/example-repo";

/// Each PR of the stack saved in run, by number, bottom first.
fn saved(run: &Path) -> Vec<i64> {
    read_json(&run.join("stack.json"))["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["pr"].as_i64().unwrap())
        .collect()
}

/// The lookups by number fake_github answered, as "a<i>:<n>" for a request's read of PR n.
fn number_lookups(w: &Whooper) -> Vec<i64> {
    let log = fs::read_to_string(w.fakes.join("github/reads.log")).unwrap_or_default();
    let re = regex::Regex::new(
        r"(?m)^  a[0-9]+: repository\([^)]*\) \{ pullRequest\(number: ([0-9]+)\)",
    )
    .unwrap();
    re.captures_iter(&log)
        .map(|c| c[1].parse().unwrap())
        .collect()
}

#[test]
fn a_review_saves_its_whole_stack_names_it_in_the_prompt_and_show_gives_it_to_the_page() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    fake_github(&w);
    // 10 on main, 11 on 10, 12 (the review's) on 11, 13 on 12, 14 on 13; 20 is on 11 beside 12, so
    // it neither builds on 12 nor lies under it; 9 merged.
    github(
        &w,
        "sample-org/plain-repo",
        &[
            open(10, "s/10", "main"),
            open(11, "s/11", "s/10"),
            open(12, "pr-12", "s/11"),
            open(13, "s/13", "pr-12"),
            open(14, "s/14", "s/13"),
            open(20, "s/20", "s/11"),
            Pr {
                number: 9,
                head: "s/9",
                base: "main",
                state: "MERGED",
                body: "",
            },
        ],
    );
    // The user approved 13; their review still pending on 12 is no review yet.
    let reviewed = |pr: i64, state: &str| {
        let path = w
            .fakes
            .join(format!("github/pr/sample-org-plain-repo-{pr}.json"));
        let mut node = read_json(&path);
        node["latestReviews"] = json!({"nodes": [{"author": {"login": "sam-example"}, "state": state,
                                                  "commit": {"oid": head_of(pr)}}]});
        fs::write(&path, node.to_string()).unwrap();
    };
    reviewed(12, "PENDING");
    reviewed(13, "APPROVED");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(saved(&run), vec![10, 11, 12, 13, 14]);
    let stack = read_json(&run.join("stack.json"));
    assert_eq!(
        stack["prs"][2],
        json!({"pr": 12, "title": "Change 12", "state": "open", "draft": false,
               "base_ref": "s/11", "head_ref": "pr-12", "head_sha": head_of(12), "reviews": []})
    );
    assert_eq!(
        stack["prs"][3]["reviews"],
        json!([{"login": "sam-example", "state": "approved", "commit": head_of(13)}])
    );
    assert_eq!(stack["cut"], false);
    assert!(stack["fetched_at"].is_string());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains(&format!(
            "- stack.json: {}, the 5 pull requests of this PR's stack, bottom first",
            run.join("stack.json").display()
        )),
        "{prompt}"
    );
    // The stack section lists every PR with its head, and the 2 PRs built on 12 are where a finding
    // that something is missing must look first. Their heads are not in the test's origin, so the
    // review couldn't fetch them, and the prompt says ask-read pr fetches each.
    for line in [
        format!(
            "3. #12 “Change 12”, head `{}`, open ← this PR",
            &head_of(12)[..12]
        ),
        "search the 2 later PRs in the stack (#13 and #14) for it. When one of them adds it,".into(),
        "\"None of the 2 later PRs in the stack (#13 and #14) add it.\" Don't list every PR number;".into(),
        "which may lack the heads above: Whooper could not fetch them".into(),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }
    assert!(String::from_utf8_lossy(&out.stderr).contains(
        "whooper-review: couldn't fetch the heads of the stack's other PRs, so the run fetches each it reads with ask-read pr"
    ));
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let shown: Value = serde_json::from_str(&w.ok(&["show", run_id])).unwrap();
    assert_eq!(shown["stack"]["prs"], stack["prs"]);

    // A PR alone saves a stack of one, which the prompt doesn't name; a read that fails saves none
    // and says why, and the review goes on.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    github(&w, "sample-org/plain-repo", &[open(12, "pr-12", "main")]);
    let out = w.run(&["review", item.to_str().unwrap()]);
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(saved(&run), vec![12]);
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(!prompt.contains("stack.json:"));
    assert!(!prompt.contains("## The stack") && !prompt.contains("ask-read"));
    w.fake("gh", "echo 'HTTP 502' >&2; exit 1");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(out.status.success());
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert!(!run.join("stack.json").exists());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("couldn't read the PR's stack for the page, so the run has no stack.json: sample-org/plain-repo#12: gh api graphql failed: HTTP 502"),
        "{err}"
    );
    let shown: Value =
        serde_json::from_str(&w.ok(&["show", run.file_name().unwrap().to_str().unwrap()])).unwrap();
    assert_eq!(shown["stack"], Value::Null);
}

fn run_id(pr: i64) -> String {
    format!("20310727T010000Z-{pr}")
}

/// Has each PR file in fake_github give the head every finished_run reviewed, so a sync finds no new
/// commits.
fn reviewed_heads(w: &Whooper) {
    for entry in fs::read_dir(w.fakes.join("github/pr")).unwrap() {
        let path = entry.unwrap().path();
        let mut pr = read_json(&path);
        pr["headRefOid"] = json!("a".repeat(40));
        fs::write(&path, pr.to_string()).unwrap();
    }
}

#[test]
fn a_sync_reads_again_each_stack_its_reviews_are_in_once_and_a_lone_pr_once() {
    let w = Whooper::new();
    let runs: Vec<PathBuf> = [11, 12, 30]
        .iter()
        .map(|&pr| w.finished_run(&run_id(pr), REPO, pr, findings(vec![], "look_first")))
        .collect();
    fake_github(&w);
    // 11 <- 12 <- 13 by branch, with 11 and 12 reviewed; 30 alone on main.
    let prs = vec![
        open(11, "s/11", "main"),
        open(12, "s/12", "s/11"),
        open(13, "s/13", "s/12"),
        open(30, "s/30", "main"),
    ];
    github(&w, REPO, &prs);
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[0]), vec![11, 12, 13]);
    assert_eq!(saved(&runs[1]), vec![11, 12, 13]);
    // One read of the stack, from 11, found 12 too; 30, in no stack the lists show, is read once
    // since its review saved no stack, and saves a stack of one.
    assert_eq!(number_lookups(&w), vec![11, 30]);
    assert_eq!(saved(&runs[2]), vec![30]);

    // 14 lands on 13, and the next sync finds it.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    fake_github(&w);
    let mut more = prs;
    more.push(open(14, "s/14", "s/13"));
    github(&w, REPO, &more);
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[1]), vec![11, 12, 13, 14]);
    // 30's stack of one is not read again.
    assert_eq!(number_lookups(&w), vec![11]);

    // 11 merged and 12 now sits on main: 12 is in no stack the lists show, but its saved stack has
    // more than one PR, so the sync reads it again.
    fs::remove_dir_all(w.fakes.join("github")).unwrap();
    fake_github(&w);
    github(
        &w,
        REPO,
        &[
            Pr {
                number: 11,
                head: "s/11",
                base: "main",
                state: "MERGED",
                body: "",
            },
            open(12, "s/12", "main"),
            open(13, "s/13", "s/12"),
            open(30, "s/30", "main"),
        ],
    );
    reviewed_heads(&w);
    w.ok(&["sync"]);
    assert_eq!(saved(&runs[1]), vec![12, 13]);
    assert_eq!(
        saved(&runs[0]),
        vec![11, 12, 13, 14],
        "a merged PR's review keeps its stack"
    );
}

#[test]
fn a_stack_read_stops_at_40_prs_and_says_so() {
    let w = Whooper::new();
    let run = w.finished_run(&run_id(120), REPO, 120, findings(vec![], "look_first"));
    fake_github(&w);
    // A chain of 60, 101 on main up to 160, with the reviewed 120 in it.
    let heads: Vec<String> = (101..=160).map(|n| format!("s/{n}")).collect();
    let prs: Vec<Pr> = (101..=160)
        .map(|n| {
            let i = (n - 101) as usize;
            open(n, &heads[i], if i == 0 { "main" } else { &heads[i - 1] })
        })
        .collect();
    github(&w, REPO, &prs);
    reviewed_heads(&w);
    // A saved stack of two makes the sync read it again.
    fs::write(
        run.join("stack.json"),
        json!({"prs": [{"pr": 119}, {"pr": 120}], "cut": false}).to_string(),
    )
    .unwrap();
    w.ok(&["sync"]);
    let stack = read_json(&run.join("stack.json"));
    assert_eq!(stack["cut"], true);
    let found = saved(&run);
    assert!(found.len() <= 40 && found.contains(&120), "{found:?}");
    let at = found.iter().position(|&n| n == 120).unwrap();
    assert!(found.windows(2).all(|p| p[1] == p[0] + 1), "{found:?}");
    assert!(at > 0 && at < found.len() - 1, "{found:?}");
}

#[test]
fn a_sync_reads_the_stacks_of_reviews_that_saved_none_once_a_stack_and_at_most_10_reads() {
    let w = Whooper::new();
    // 60 <- 61 <- 62 by branch with 60 and 62 reviewed, which the lists can't link without 61; and
    // twelve reviewed PRs alone on main, 70 to 81. No review saved a stack.
    let alone: Vec<i64> = (70..82).collect();
    let runs: Vec<(i64, PathBuf)> = [60, 62]
        .iter()
        .chain(&alone)
        .map(|&pr| {
            let run = w.finished_run(&run_id(pr), REPO, pr, findings(vec![], "look_first"));
            (pr, run)
        })
        .collect();
    fake_github(&w);
    let heads: Vec<String> = alone.iter().map(|n| format!("s/{n}")).collect();
    let mut prs = vec![
        open(60, "s/60", "main"),
        open(61, "s/61", "s/60"),
        open(62, "s/62", "s/61"),
    ];
    prs.extend(alone.iter().zip(&heads).map(|(&n, h)| open(n, h, "main")));
    github(&w, REPO, &prs);
    reviewed_heads(&w);
    let has_stack = || -> Vec<i64> {
        runs.iter()
            .filter(|(_, run)| run.join("stack.json").exists())
            .map(|(pr, _)| *pr)
            .collect()
    };
    let reads = |lookups: &[i64]| {
        lookups
            .iter()
            .filter(|n| [60, 62].contains(*n) || alone.contains(n))
            .count()
    };
    w.ok(&["sync"]);
    // Ten reads: one for 60's stack, which saves 62's too, and nine PRs alone.
    let lookups = number_lookups(&w);
    assert_eq!(reads(&lookups), 10, "{lookups:?}");
    assert!(!lookups.contains(&62), "{lookups:?}");
    let first = has_stack();
    assert_eq!(first.len(), 2 + 9, "{first:?}");
    assert_eq!(saved(&runs[1].1), vec![60, 61, 62]);
    // The next sync reads the stack of 60 again, since it saved three, and the last three alone.
    fs::remove_file(w.fakes.join("github/reads.log")).unwrap();
    w.ok(&["sync"]);
    let lookups = number_lookups(&w);
    assert_eq!(reads(&lookups), 1 + 3, "{lookups:?}");
    assert_eq!(has_stack().len(), runs.len());
    // Then only 60's.
    fs::remove_file(w.fakes.join("github/reads.log")).unwrap();
    w.ok(&["sync"]);
    assert_eq!(reads(&number_lookups(&w)), 1);
}

#[test]
fn the_lists_take_positions_size_and_prs_from_a_saved_stack_with_prs_they_leave_out() {
    let w = Whooper::new();
    // 10 <- 11 <- ... <- 15 by branch; 11, 13, and 15 reviewed, 15 then removed to Past reviews; only
    // 13's review saved the stack, and no sync read any branches.
    for pr in [11, 13, 15] {
        w.finished_run(&run_id(pr), REPO, pr, findings(vec![], "look_first"));
    }
    let entry = |pr: i64| {
        json!({"pr": pr, "title": format!("Change {pr}"), "state": "open", "draft": pr == 14,
               "base_ref": if pr == 10 { "main".to_string() } else { format!("s/{}", pr - 1) },
               "head_ref": format!("s/{pr}")})
    };
    let run13 = w.state.join("runs").join(run_id(13));
    let stack = json!({"prs": (10..16).map(entry).collect::<Vec<_>>(), "cut": false,
                       "fetched_at": "2031-07-27T01:30:00Z"});
    fs::write(run13.join("stack.json"), stack.to_string()).unwrap();
    w.ok(&["remove", &run_id(15)]);
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let past: Value = serde_json::from_str(&w.ok(&["reviews", "--past"])).unwrap();
    let place = |list: &Value, pr: i64| {
        let r = list["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["pr"] == pr)
            .unwrap();
        let s = &r["stack"];
        (s["id"].clone(), s["position"].clone(), s["size"].clone())
    };
    let id = json!(format!("{REPO}#10"));
    assert_eq!(place(&listed, 11), (id.clone(), json!(2), json!(6)));
    assert_eq!(place(&listed, 13), (id.clone(), json!(4), json!(6)));
    assert_eq!(
        place(&past, 15),
        (id.clone(), json!(6), json!(6)),
        "Past reviews too"
    );
    // Each list gives the newest review of each stack PR its rows leave out, with the list that
    // holds it: Reviews', 15's in Past reviews, and Past reviews', 11's and 13's in Reviews.
    let held = |list: &Value| -> Vec<(i64, Value)> {
        list["stack_reviews"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["pr"].as_i64().unwrap(), r["list"].clone()))
            .collect()
    };
    assert_eq!(held(&listed), [(15, json!("past"))]);
    assert_eq!(
        held(&past),
        [(11, json!("reviews")), (13, json!("reviews"))]
    );
    let prs = |list: &str| -> Vec<(i64, Value, Value)> {
        let listed = if list == "past" { &past } else { &listed };
        listed["stacks"][list][format!("{REPO}#10")]["prs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["pr"].as_i64().unwrap(),
                    p["title"].clone(),
                    p["draft"].clone(),
                )
            })
            .collect()
    };
    let want: Vec<(i64, Value, Value)> = (10..16)
        .map(|pr| (pr, json!(format!("Change {pr}")), json!(pr == 14)))
        .collect();
    assert_eq!(prs("reviews"), want);
    assert_eq!(prs("past"), want);
    assert_eq!(
        listed["stacks"]["reviews"][format!("{REPO}#10")]["cut"],
        false
    );
    assert_eq!(
        listed["stacks"]["reviews"][format!("{REPO}#10")]["prs"][0]["repo"],
        REPO
    );
    // whooper status gives each PR's newest review the same place.
    let status = w.status();
    let thirteen = status["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pr"] == 13)
        .unwrap();
    assert_eq!(thirteen["stack"]["position"], 4);

    // A newer read that found 12 merged, so 13 sits on main, wins over the older one; 11 alone is
    // in no stack.
    let mut later = stack.clone();
    later["prs"] = json!([
        {"pr": 13, "title": "Change 13", "state": "open", "draft": false, "base_ref": "main", "head_ref": "s/13"},
        entry(14),
        entry(15)
    ]);
    later["fetched_at"] = json!("2031-07-27T02:30:00Z");
    later["cut"] = json!(true);
    let run11 = w.state.join("runs").join(run_id(11));
    fs::write(run11.join("stack.json"), later.to_string()).unwrap();
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let stack_of = |pr: i64| {
        listed["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["pr"] == pr)
            .unwrap()["stack"]
            .clone()
    };
    assert_eq!(stack_of(13)["id"], format!("{REPO}#13"));
    assert_eq!(
        (
            stack_of(13)["position"].clone(),
            stack_of(13)["size"].clone()
        ),
        (json!(1), json!(3))
    );
    assert_eq!(
        listed["stacks"]["reviews"][format!("{REPO}#13")]["cut"],
        true
    );

    // Without a saved stack, the lists know no branches and show no stacks, as before.
    fs::remove_file(run11.join("stack.json")).unwrap();
    fs::remove_file(run13.join("stack.json")).unwrap();
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    assert!(
        listed["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["stack"].is_null())
    );
    assert_eq!(listed["stacks"], json!({"reviews": {}}));
}

/// Makes branch in the test's origin from from, with files written, and returns its commit; GitHub's
/// refs/pull/<pr>/head names it too, as ask-read pr fetches it.
fn branch(w: &Whooper, from: &str, branch: &str, pr: i64, files: &[(&str, &str)]) -> String {
    let origin = w.root().join("origin");
    w.git(&origin, &["checkout", "--quiet", "-b", branch, from]);
    for (name, text) in files {
        fs::write(origin.join(name), text).unwrap();
    }
    w.git(&origin, &["add", "--all"]);
    w.git(&origin, &["commit", "--quiet", "-m", branch]);
    let sha = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
    w.git(
        &origin,
        &["update-ref", &format!("refs/pull/{pr}/head"), &sha],
    );
    sha
}

/// Gives fake_github's PR pr of sample-org/plain-repo the head sha.
fn set_head(w: &Whooper, pr: i64, sha: &str) {
    let path = w
        .fakes
        .join(format!("github/pr/sample-org-plain-repo-{pr}.json"));
    let mut node = read_json(&path);
    node["headRefOid"] = json!(sha);
    fs::write(&path, node.to_string()).unwrap();
}

/// Lines of sh for a fake review agent that notes where ask-read is on its PATH, reads a file of PR
/// 13's head with ask-read git, which needs no checkout, checks PR 13 out with ask-read pr, and reads
/// GitHub with ask-read github, each into a file of fakes named by its agent.
fn read_the_stack(agent: &str, head_13: &str) -> String {
    format!(
        "f=\"${{0%/*}}\"; command -v ask-read > \"$f/{agent}-path\"; ask-read git sample-org/plain-repo show {head_13}:routes.txt > \"$f/{agent}-show\" 2>&1; ask-read pr sample-org/plain-repo 13 > \"$f/{agent}-pr\" 2>&1; ask-read github repos/sample-org/plain-repo > /dev/null 2>&1;"
    )
}

#[test]
fn a_review_in_a_stack_reads_its_other_prs_with_ask_read_on_any_ai_and_its_prompt_lists_them() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    let origin = w.root().join("origin");
    let head_12 = w.git(&origin, &["rev-parse", "pr-12"]);
    let head_13 = branch(&w, "pr-12", "s/13", 13, &[("routes.txt", "studio\n")]);
    fake_github(&w);
    github(
        &w,
        "sample-org/plain-repo",
        &[open(12, "pr-12", "main"), open(13, "s/13", "pr-12")],
    );
    set_head(&w, 12, &head_12);
    set_head(&w, 13, &head_13);
    let whooper = fs::canonicalize(env!("CARGO_BIN_EXE_whooper")).unwrap();
    let trees = w.root().join("cache/whooper/ask-trees");
    let checked_out = |agent: &str| {
        let printed = fs::read_to_string(w.fakes.join(format!("{agent}-pr"))).unwrap();
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines[0], head_13, "{printed}");
        assert!(lines[1].starts_with(trees.to_str().unwrap()), "{printed}");
        assert_eq!(
            fs::read_to_string(Path::new(lines[1]).join("routes.txt")).unwrap(),
            "studio\n"
        );
        // ask-read git read PR 13's head, which the review fetched before its agent started.
        assert_eq!(
            fs::read_to_string(w.fakes.join(format!("{agent}-show"))).unwrap(),
            "studio\n"
        );
        // ask-read is the review's own script, not a fake.
        let path = fs::read_to_string(w.fakes.join(format!("{agent}-path"))).unwrap();
        assert!(path.trim_end().ends_with("/bin/ask-read"), "{path}");
        assert!(!path.starts_with(w.fakes.to_str().unwrap()), "{path}");
    };

    // Claude: ask-read allowed by name, the checkouts readable, and Slack denied.
    w.fake_claude(&format!(
        "{} printf '%s\\n' \"$@\" > \"${{0%/*}}/claude-args\";",
        read_the_stack("claude", &head_13)
    ));
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(
        read_json(&run.join("stack.json"))["prs"][1]["head_sha"],
        head_13
    );
    checked_out("claude");
    let args = fs::read_to_string(w.fakes.join("claude-args")).unwrap();
    // The run folder, the merge base's worktree, the checkouts, and the skills, as eevee passes
    // them: one --add-dir with each.
    assert!(
        args.contains(&format!(
            "\n--add-dir\n{}\n{}\n{}\n{}\n--allowedTools\nBash(ask-read *)\nBash({} ask-read *)\n--disallowedTools\nmcp__claude_ai_Slack__*\n",
            run.display(),
            w.root()
                .join("cache/whooper/checkouts/sample-org-plain-repo/0/base")
                .display(),
            trees.display(),
            w.home.join(".claude/skills").display(),
            whooper.display()
        )),
        "{args}"
    );
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    for line in [
        "## The stack".to_string(),
        "This PR is 1 of 2 in a stack".into(),
        format!("1. #12 “Change 12”, head `{}`, open ← this PR", &head_12[..12]),
        format!("2. #13 “Change 13”, head `{}`, open\n", &head_13[..12]),
        "in Whooper's clone of the repo, which holds each head above.".into(),
        format!("`ask-read git sample-org/plain-repo diff --stat {} <later head>`", &head_12[..12]),
        "search the later PR in the stack (#13) for it".into(),
        "put it in `dropped`, with a reason that names that PR and file, such as \"#13 adds it in `src/routes.py`\"".into(),
        "\"The later PR in the stack (#13) doesn't add it.\"".into(),
        "When #13 adds it, don't return the finding".into(),
        "Read and search that folder with\n  Read, and `grep -rn` in Bash.".into(),
        "In `log.md`, list each PR of the stack you searched".into(),
    ] {
        assert!(prompt.contains(&line), "{line}\n---\n{prompt}");
    }

    // Devin: the same script on its PATH, and ask-read allowed in its config, with Slack still denied.
    w.set_config("review = \"claude\"", "review = \"devin\"");
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(w.fakes.join("findings.json"), findings.to_string()).unwrap();
    w.fake_devin_acp(&read_the_stack("devin", &head_13));
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    checked_out("devin");
    let config = read_json(&w.fakes.join("config.json"));
    assert!(
        config["permissions"]["allow"]
            .as_array()
            .unwrap()
            .contains(&json!("Exec(ask-read)")),
        "{config}"
    );
    assert!(
        config["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&json!("mcp__slack__*")),
        "{config}"
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(prompt.contains("Run each as its own exec call"), "{prompt}");

    // Codex: the same script on its PATH, in the workspace-write sandbox with the network on, which
    // may write in the run directory, the merge base's worktree, the checkouts, the Go build cache, and
    // the clone's .git.
    w.set_config("review = \"devin\"", "review = \"codex\"");
    w.fake(
        "codex",
        &format!(
            r#"f="${{0%/*}}"
printf '%s\n' "$@" > "$f/codex-args"
cat > "$f/codex-stdin"
{}
cp "$f/findings.json" "$WHOOPER_RUN/findings.json"
echo '{{"type":"thread.started","thread_id":"t"}}'
echo '{{"type":"turn.completed","usage":{{"input_tokens":10,"output_tokens":2}}}}'"#,
            read_the_stack("codex", &head_13)
        ),
    );
    let out = w.run(&["review", item.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("whooper-review: 10 input and 2 output tokens in 0 minutes, 0 commands"),
        "{stderr}"
    );
    checked_out("codex");
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let args: Vec<String> = fs::read_to_string(w.fakes.join("codex-args"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let added: Vec<&str> = args
        .windows(2)
        .filter(|pair| pair[0] == "--add-dir")
        .map(|pair| pair[1].as_str())
        .collect();
    let cache = w.root().join("cache/whooper");
    assert_eq!(added.len(), 5, "{args:?}");
    assert_eq!(added[0], run.to_str().unwrap());
    assert!(added[1].ends_with("/base"), "{args:?}");
    assert_eq!(added[2], trees.to_str().unwrap());
    assert_eq!(added[3], cache.join("go-build").to_str().unwrap());
    assert_eq!(
        fs::canonicalize(added[4]).unwrap(),
        fs::canonicalize(cache.join("repos/sample-org-plain-repo/.git")).unwrap()
    );
    for (i, arg) in [
        "exec",
        "--json",
        "-c",
        "model_reasoning_effort=\"medium\"",
        "--ephemeral",
        "--sandbox",
        "workspace-write",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        "sandbox_workspace_write.network_access=true",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(args[i], *arg, "{args:?}");
    }
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    // The prompt goes on stdin, and the run starts in the head's worktree (-C).
    let text = fs::read_to_string(w.fakes.join("codex-args")).unwrap();
    assert!(text.ends_with("\n-\n"), "{text}");
    assert_eq!(
        fs::read_to_string(w.fakes.join("codex-stdin")).unwrap(),
        prompt
    );
    assert!(
        prompt.contains("Run each as its own shell call"),
        "{prompt}"
    );
}

#[test]
fn the_lists_give_each_stack_pr_the_users_github_review_and_the_newest_review_of_one_they_leave_out()
 {
    let w = Whooper::new();
    // 10 <- 11 <- ... <- 14 by branch. 13 was reviewed in the span; 11 a week before, approved with
    // whooper submit, then removed; 14 before the span too, approved, then the approval dismissed; 10
    // and 12 never reviewed by Whooper, though the user approved 12 on GitHub.
    let (a, c, d) = ("a".repeat(40), "c".repeat(40), "d".repeat(40));
    let old = |pr: i64| format!("20310720T010000Z-{pr}");
    let run11 = w.finished_run(&old(11), REPO, 11, findings(vec![], "safe"));
    let run13 = w.finished_run(&run_id(13), REPO, 13, findings(vec![], "look_first"));
    let run14 = w.finished_run(&old(14), REPO, 14, findings(vec![], "safe"));
    let approve = json!({"status": "posted",
                         "request": {"event": "APPROVE", "body": "", "comments": [], "commit_id": a},
                         "response": {"state": "APPROVED", "commit_id": a, "submitted_at": "2031-07-20T02:00:00Z"}});
    for run in [&run11, &run14] {
        fs::write(run.join("submit.json"), approve.to_string()).unwrap();
    }
    w.ok(&["remove", &old(11)]);
    let mine = |state: &str, commit: &str| json!({"login": "sam-example", "state": state, "commit": commit});
    let entry = |pr: i64, head: &str, reviews: Value| {
        json!({"pr": pr, "title": format!("Change {pr}"), "state": "open", "draft": false,
               "base_ref": if pr == 10 { "main".to_string() } else { format!("s/{}", pr - 1) },
               "head_ref": format!("s/{pr}"), "head_sha": head, "reviews": reviews})
    };
    let stack = json!({"prs": [
        entry(10, &c, json!([])),
        // 11's head moved after the approval.
        entry(11, &d, json!([mine("approved", &a)])),
        entry(12, &c, json!([mine("approved", &c), {"login": "ana", "state": "changes_requested", "commit": c}])),
        entry(13, &a, json!([])),
        entry(14, &a, json!([mine("dismissed", &a)])),
    ], "cut": false, "fetched_at": "2031-07-27T01:30:00Z"});
    fs::write(run13.join("stack.json"), stack.to_string()).unwrap();
    // The user commented on 13 since that read, as the newer pr-details.json says.
    let details = json!({"fetched_at": "2031-07-27T02:00:00Z", "head_sha": a,
                         "reviewers": [{"login": "sam-example", "state": "commented", "commit": a}]});
    fs::write(run13.join("pr-details.json"), details.to_string()).unwrap();
    // The last sync counted 11's 2 commits since the approval's head.
    fs::create_dir_all(w.state.join("sync")).unwrap();
    let last = json!({"ended_at": "2031-07-27T01:00:00Z", "prs": [
        {"repo": REPO, "pr": 11, "run_id": old(11), "state": "open", "head_sha": d, "reviewed_head": a, "new_commits": 2}]});
    fs::write(w.state.join("sync/last.json"), last.to_string()).unwrap();

    let listed: Value = serde_json::from_str(&w.ok(&["reviews", "--since", "2031-07-25"])).unwrap();
    let pr_numbers = |list: &Value| -> Vec<i64> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|r| r["pr"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(pr_numbers(&listed["reviews"]), [13]);
    // The span leaves out 11 and 14, so the stack's PRs keep their newest reviews, removed or not.
    let mut outside: Vec<(i64, Value, Value)> = listed["stack_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["pr"].as_i64().unwrap(),
                r["run_id"].clone(),
                r["removed_by_user"].clone(),
            )
        })
        .collect();
    outside.sort_by_key(|(pr, _, _)| *pr);
    assert_eq!(
        outside,
        [
            (11, json!(old(11)), json!(true)),
            (14, json!(old(14)), json!(false))
        ]
    );
    let github = |pr: i64| {
        listed["stacks"]["reviews"][format!("{REPO}#10")]["prs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["pr"] == pr)
            .unwrap()["github"]
            .clone()
    };
    assert_eq!(github(10), Value::Null, "no review of the user's");
    assert_eq!(
        github(11),
        json!({"state": "approved", "commit": a, "head_moved": true, "new_commits": 2})
    );
    assert_eq!(
        github(12),
        json!({"state": "approved", "commit": c, "head_moved": false, "new_commits": null}),
        "approved on GitHub without a Whooper review"
    );
    assert_eq!(
        github(13),
        json!({"state": "commented", "commit": a, "head_moved": false, "new_commits": null}),
        "the newer read wins"
    );
    assert_eq!(github(14), Value::Null, "the approval was dismissed since");

    // Both are before the span, so no list holds them.
    let lists: Vec<&Value> = listed["stack_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["list"])
        .collect();
    assert_eq!(lists, [&Value::Null, &Value::Null]);

    // In all time Reviews holds every review but 11's, which Past reviews holds; the page of Past
    // reviews gives its stack, with the reviews in Reviews.
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let left: Vec<(i64, Value)> = listed["stack_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["pr"].as_i64().unwrap(), r["list"].clone()))
        .collect();
    assert_eq!(left, [(11, json!("past"))]);
    let past: Value = serde_json::from_str(&w.ok(&["reviews", "--past"])).unwrap();
    assert_eq!(
        past["stacks"]["past"][format!("{REPO}#10")]["prs"][1]["github"]["state"],
        "approved"
    );
    let mut left: Vec<(i64, Value)> = past["stack_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["pr"].as_i64().unwrap(), r["list"].clone()))
        .collect();
    left.sort_by_key(|(pr, _)| *pr);
    assert_eq!(left, [(13, json!("reviews")), (14, json!("reviews"))]);
}
