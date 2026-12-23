//! Black-box tests of whooper request: the PRs a request names, the rest of their stacks, a description
//! the review agent resolves, and the reviews --queue puts on the recheck list. gh is a fake GitHub that
//! answers each lookup of a batched GraphQL read from the PRs a test gives it; claude is a fake agent.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

const REPO: &str = "example-org/example-repo";

/// A stack of four: 101 on main, 102 on 101's branch, 103 on 102's, 104 on 103's; and 99, merged.
pub fn four(w: &Whooper) {
    fake_github(w);
    github(
        w,
        REPO,
        &[
            open(101, "ledger/rows-1", "main"),
            open(102, "ledger/rows-2", "ledger/rows-1"),
            open(103, "ledger/rows-3", "ledger/rows-2"),
            open(104, "ledger/rows-4", "ledger/rows-3"),
            Pr {
                number: 99,
                head: "old",
                base: "main",
                state: "MERGED",
                body: "",
            },
        ],
    );
}

pub fn request(w: &Whooper, args: &[&str]) -> Value {
    let mut all = vec!["request"];
    all.extend_from_slice(args);
    serde_json::from_str(&w.ok(&all)).unwrap()
}

fn numbers(out: &Value) -> Vec<i64> {
    out["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["pr"].as_i64().unwrap())
        .collect()
}

fn pr_of(out: &Value, number: i64) -> Value {
    out["prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pr"] == number)
        .unwrap()
        .clone()
}

fn reads(w: &Whooper) -> usize {
    fs::read_to_string(w.fakes.join("github/reads.log"))
        .unwrap_or_default()
        .matches("\n---\n")
        .count()
}

#[test]
fn a_url_a_full_ref_and_a_number_each_name_a_pr() {
    let w = Whooper::new();
    fake_github(&w);
    github(&w, REPO, &[open(7, "fix-7", "main")]);
    github(&w, "sample-org/plain-repo", &[open(8, "fix-8", "main")]);
    let out = request(
        &w,
        &[
            "https://github.com/example-org/example-repo/pull/7",
            "and",
            "sample-org/plain-repo#8",
        ],
    );
    assert_eq!(out["resolved_by"], "refs");
    assert_eq!(numbers(&out), [7, 8]);
    let seven = pr_of(&out, 7);
    assert_eq!(seven["repo"], REPO);
    assert_eq!(seven["title"], "Change 7");
    assert_eq!(seven["author"], "alice");
    assert_eq!(seven["state"], "open");
    assert_eq!(seven["head_sha"], head_of(7));
    assert_eq!(
        seven["stack"],
        json!({"id": 1, "position": 1, "size": 1, "parent": null, "children": [], "base_sha": null})
    );
    assert_eq!(pr_of(&out, 8)["stack"]["id"], 2);
    assert_eq!(seven["reviewed_at_head"], false);
    assert_eq!(seven["selected"], true);
    // #7 is a PR of the first repo the config's [repos] names.
    assert_eq!(numbers(&request(&w, &["#7"])), [7]);
    // Nothing is queued without --queue.
    assert!(!w.state.join("rechecks").exists());
}

#[test]
fn any_pr_of_a_stack_brings_the_whole_stack_bottom_to_top() {
    let w = Whooper::new();
    four(&w);
    let out = request(&w, &["#103"]);
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    let second = pr_of(&out, 102);
    assert_eq!(second["stack"]["position"], 2);
    assert_eq!(second["stack"]["size"], 4);
    assert_eq!(second["stack"]["parent"], format!("{REPO}#101"));
    assert_eq!(second["stack"]["children"], json!([format!("{REPO}#103")]));
    // Its own changes start at its parent's head.
    assert_eq!(second["stack"]["base_sha"], head_of(101));
    assert_eq!(pr_of(&out, 101)["stack"]["base_sha"], Value::Null);
    assert_eq!(pr_of(&out, 101)["stack"]["parent"], Value::Null);
    // The top and the bottom give the same stack.
    assert_eq!(numbers(&request(&w, &["#101"])), [101, 102, 103, 104]);
    assert_eq!(numbers(&request(&w, &["#104"])), [101, 102, 103, 104]);
    // One read for the PR, then one for each step of the stack, each step's lookups batched.
    let before = reads(&w);
    request(&w, &["#102"]);
    assert!(reads(&w) - before <= 4, "{} reads", reads(&w) - before);
}

#[test]
fn a_merged_pr_is_listed_but_not_queued() {
    let w = Whooper::new();
    four(&w);
    let out = request(&w, &["#99", "--queue"]);
    let merged = pr_of(&out, 99);
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["queueable"], false);
    assert_eq!(merged["queued"], false);
    assert_eq!(merged["notes"], json!(["merged on GitHub, so not queued"]));
    assert_eq!(out["queued"], 0);
    assert!(
        !w.state
            .join("rechecks/example-org-example-repo-99.json")
            .exists()
    );
    let picked = w.run(&["request", "#99", "--queue", "--pick", "#99"]);
    assert!(!picked.status.success());
    assert!(String::from_utf8_lossy(&picked.stderr).contains("can't be queued: merged on GitHub"));
    assert!(!w.state.join("rechecks").exists());

    // Beside a pick it queues, the pick it can't queue says why, and the command succeeds.
    let both = request(
        &w,
        &["#99 #102", "--queue", "--pick", "#99", "--pick", "#102"],
    );
    assert_eq!(both["queued"], 1);
    assert_eq!(pr_of(&both, 99)["queued"], false);
    assert_eq!(pr_of(&both, 102)["queued"], true);
    assert_eq!(
        both["notes"],
        json!([format!(
            "{REPO}#99 can't be queued: merged on GitHub, so not queued"
        )])
    );
    assert!(
        w.state
            .join("rechecks/example-org-example-repo-102.json")
            .exists()
    );
}

#[test]
fn a_stack_its_bodies_list_is_one_stack_when_no_base_branch_links_it() {
    let w = Whooper::new();
    fake_github(&w);
    let body = "Stack from [ghstack](https://github.com/ezyang/ghstack):\n* #203\n* #202\n* #201\n";
    let pr = |number, head, base| Pr {
        number,
        head,
        base,
        state: "OPEN",
        body,
    };
    github(
        &w,
        REPO,
        &[
            pr(201, "gh/alice/1/head", "gh/alice/1/base"),
            pr(202, "gh/alice/2/head", "gh/alice/2/base"),
            pr(203, "gh/alice/3/head", "gh/alice/3/base"),
        ],
    );
    let out = request(&w, &["#202"]);
    assert_eq!(numbers(&out), [201, 202, 203]);
    let middle = pr_of(&out, 202);
    assert_eq!(middle["stack"]["parent"], format!("{REPO}#201"));
    // ghstack's base branch already holds the parent's changes, so the base stays the branch.
    assert_eq!(middle["stack"]["base_sha"], Value::Null);
}

#[test]
fn a_description_goes_to_the_review_agent_which_may_only_read_prs_with_gh() {
    let w = Whooper::new();
    four(&w);
    let args = w.root().join("claude-args");
    w.fake(
        "claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'\necho '{{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"example-org/example-repo#102\"}}'",
            args.display()
        ),
    );
    let out = request(&w, &["the", "ledger", "rows", "stack", "by", "alice"]);
    assert_eq!(out["resolved_by"], "agent");
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    let said = fs::read_to_string(&args).unwrap();
    assert!(said.contains("the ledger rows stack by alice"));
    assert!(said.contains("--model\nreview-model\n"));
    assert!(said.contains("--setting-sources\nproject\n--strict-mcp-config\n--tools\nBash\n--allowedTools\nBash(gh pr list:*)\nBash(gh pr view:*)\nBash(gh search prs:*)\n--permission-mode\ndontAsk\n"));
    // Its files stay in the state folder.
    let folders = fs::read_dir(w.state.join("requests")).unwrap().count();
    assert_eq!(folders, 1);
    // Text that starts with "-" follows "--", as the page sends it.
    let dashed = request(&w, &["--", "-the ledger rows stack"]);
    assert_eq!(dashed["text"], "-the ledger rows stack");
    assert_eq!(numbers(&dashed), [101, 102, 103, 104]);

    // An answer that names no PR fails with what the agent said.
    w.fake(
        "claude",
        "echo '{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"none: no open PR by bob\"}'",
    );
    let out = w.run(&["request", "bob's", "stack"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        "whooper-request: the agent found no pull requests for “bob's stack”: none: no open PR by bob"
    );
    // A PR that a none answer names, to say why none fits, is not found.
    w.fake(
        "claude",
        "echo '{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"none: the only ledger rows PR, #101, is merged\"}'",
    );
    let out = w.run(&["request", "the", "ledger", "rows", "stack"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        "whooper-request: the agent found no pull requests for “the ledger rows stack”: none: the only ledger rows PR, #101, is merged"
    );
}

#[test]
fn a_devin_lookup_refuses_a_command_its_rules_dont_allow_and_goes_on() {
    let w = Whooper::new();
    four(&w);
    w.set_config("review = \"claude\"", "review = \"devin\"");
    w.fake_devin_print(
        &["gh pr list --search ledger", "ls /usr"],
        "example-org/example-repo#102",
    );
    let out = request(&w, &["the", "ledger", "rows", "stack"]);
    assert_eq!(out["resolved_by"], "agent");
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    let calls = fs::read_to_string(w.fakes.join("calls")).unwrap();
    assert_eq!(
        calls,
        "gh pr list --search ledger: ran\n\
         ls /usr: refused: This run allows only the commands its prompt names, so this call is refused. Skip it and continue.\n"
    );
}

/// A description's lookup run searches GitHub with gh through Whooper, which runs the search with the
/// user's login, in the config's repos, while the run itself holds no login.
#[test]
fn a_descriptions_lookup_searches_prs_through_whooper_with_the_users_login() {
    let w = Whooper::new();
    four(&w);
    let gh = fs::read_to_string(w.fakes.join("gh")).unwrap();
    w.fake(
        "gh",
        &gh.replacen(
            "#!/bin/bash --posix\n",
            "case \"$1 $2\" in 'search prs') printf '%s|%s\\n' \"$GH_TOKEN\" \"$*\" >> \"${0%/*}/searches\"; echo '[{\"number\":102}]'; exit 0;; esac\n",
            1,
        ),
    );
    let found = w.root().join("found");
    w.fake(
        "claude",
        &format!(
            "echo \"$GH_TOKEN\" > '{found}'; gh search prs ledger rows --state open --json number >> '{found}' 2>&1\necho '{{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"example-org/example-repo#102\"}}'",
            found = found.display()
        ),
    );
    let out: Value = serde_json::from_str(&String::from_utf8_lossy(
        &w.command(&["request", "the", "ledger", "rows", "stack"])
            .env("GH_TOKEN", "user-full-token")
            .output_locked()
            .unwrap()
            .stdout,
    ))
    .unwrap();
    assert_eq!(out["resolved_by"], "agent");
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    assert_eq!(
        fs::read_to_string(&found).unwrap(),
        "\n[{\"number\":102}]\n"
    );
    assert_eq!(
        fs::read_to_string(w.fakes.join("searches")).unwrap(),
        "user-full-token|search prs --state=open --json=number --repo=example-org/example-repo --repo=sample-org/plain-repo -- ledger rows\n"
    );
    let folder = fs::read_dir(w.state.join("requests"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = fs::read_to_string(folder.join("resolve.github-reads.jsonl")).unwrap();
    assert!(log.contains("\"result\":\"ok\""), "{log}");
}

#[test]
fn a_description_goes_to_codex_in_its_own_folder_with_the_network_and_none_of_the_users_config() {
    let w = Whooper::new();
    four(&w);
    w.set_config("review = \"claude\"", "review = \"codex\"");
    let args = w.root().join("codex-args");
    w.fake(
        "codex",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'\nprev=\nfor arg in \"$@\"; do [ \"$prev\" = -o ] && echo example-org/example-repo#102 > \"$arg\"; prev=\"$arg\"; done",
            args.display()
        ),
    );
    let out = request(&w, &["the", "ledger", "rows", "stack", "by", "alice"]);
    assert_eq!(out["resolved_by"], "agent");
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    let said = fs::read_to_string(&args).unwrap();
    assert!(
        said.starts_with("exec\n--json\n-c\nmodel_reasoning_effort=\"medium\"\n--ephemeral\n--skip-git-repo-check\n--sandbox\nworkspace-write\n--ignore-user-config\n--ignore-rules\n-c\napproval_policy=\"never\"\n-c\nsandbox_workspace_write.network_access=true\n"),
        "{said}"
    );
    assert!(
        said.contains("Run only gh pr list, gh pr view, and gh search prs"),
        "{said}"
    );
}

#[test]
fn queue_puts_each_chosen_pr_on_the_recheck_list_with_its_place_in_the_stack() {
    let w = Whooper::new();
    four(&w);
    // 101 was reviewed at its head, and the user parked 104.
    let done = w
        .state
        .join("prs/example-org-example-repo-101")
        .join(format!("{}.first_review.json", head_of(101)));
    fs::create_dir_all(done.parent().unwrap()).unwrap();
    fs::write(
        &done,
        r#"{"status": "done", "failures": 0, "started_at": "2031-07-27T01:00:00Z"}"#,
    )
    .unwrap();
    let skipped = w.finished_run(
        "20310727T010000Z-104",
        REPO,
        104,
        findings(vec![], "look_first"),
    );
    park(&skipped);

    let preview = request(&w, &["#102"]);
    let first = pr_of(&preview, 101);
    assert_eq!(first["reviewed_at_head"], true);
    assert_eq!(
        (first["queueable"].clone(), first["selected"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(first["notes"], json!(["reviewed at this head"]));
    assert_eq!(pr_of(&preview, 104)["queueable"], false);
    assert_eq!(
        pr_of(&preview, 104)["notes"],
        json!(["you parked it; unpark it to review it again"])
    );

    let out = request(&w, &["#102", "--queue"]);
    assert_eq!(out["queued"], 2);
    let queued: Vec<i64> = out["prs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["queued"] == true)
        .map(|p| p["pr"].as_i64().unwrap())
        .collect();
    assert_eq!(queued, [102, 103]);
    let item = read_json(&w.state.join("rechecks/example-org-example-repo-102.json"));
    assert_eq!(item["source"], "request");
    assert_eq!(item["head_sha"], head_of(102));
    assert_eq!(item["base_ref"], "ledger/rows-1");
    assert_eq!(item["base_sha"], head_of(101));
    assert_eq!(item["stack"]["position"], 2);
    assert_eq!(item["stack"]["size"], 4);
    let stacked: Vec<i64> = item["stack"]["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["pr"].as_i64().unwrap())
        .collect();
    assert_eq!(stacked, [101, 102, 103, 104]);
    assert!(item["reason"].as_str().unwrap().contains("“#102”"));
    let record = read_json(
        &w.state
            .join("prs/example-org-example-repo-102")
            .join(format!("{}.first_review.json", head_of(102))),
    );
    assert_eq!(record["status"], "retry");
    assert!(
        !w.state
            .join("rechecks/example-org-example-repo-101.json")
            .exists()
    );
    assert!(
        !w.state
            .join("rechecks/example-org-example-repo-104.json")
            .exists()
    );

    // The lists show the queued PRs that have no review yet, with their place in the stack; 104 is
    // not queued and 101's done review is no request.
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let requests = listed["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["pr"], 102);
    assert_eq!(requests[0]["title"], "Change 102");
    assert_eq!(requests[0]["author"], "alice");
    assert_eq!(requests[0]["stack_words"], "2 of 4 in stack");
    assert_eq!(requests[0]["runs_now"], false);
    // Each with its PR's size as GitHub gave it to the request.
    assert_eq!(
        (
            requests[0]["additions"].clone(),
            requests[0]["deletions"].clone(),
            requests[0]["changed_files"].clone()
        ),
        (json!(102), json!(2), json!(3))
    );
    // Their place among the PRs the lists show, before any sync: 102, 103, and 104's parked review,
    // from the stack the request read, as the page groups them; 101 has no review in the lists.
    assert_eq!(requests[0]["stack"]["position"], 1);
    assert_eq!(requests[0]["stack"]["size"], 3);
    assert_eq!(requests[0]["stack"]["id"], format!("{REPO}#102"));
    let skipped = listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pr"] == 104)
        .unwrap();
    assert_eq!(skipped["stack"]["position"], 3);
    assert_eq!(skipped["stack"]["parent"], format!("{REPO}#103"));

    // A pick queues the reviewed one too: the user asked for it.
    let out = request(
        &w,
        &["#102", "--queue", "--pick", "example-org/example-repo#101"],
    );
    assert_eq!(out["queued"], 1);
    assert!(
        w.state
            .join("rechecks/example-org-example-repo-101.json")
            .exists()
    );

    // select lets the queued reviews through, with their stack.
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(
        w.state.join("poll/20310727T020000Z.json"),
        r#"{"items": []}"#,
    )
    .unwrap();
    let selected: Vec<Value> = w
        .ok(&["select"])
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut prs: Vec<i64> = selected.iter().map(|i| i["pr"].as_i64().unwrap()).collect();
    prs.sort();
    assert_eq!(prs, [101, 102, 103]);
    assert!(selected.iter().all(|i| i["stack"]["size"] == 4));
}

#[test]
fn queue_asks_for_re_reviews_only_with_rereview() {
    let w = Whooper::new();
    four(&w);
    request(&w, &["#101", "--queue", "--pick", "#101"]);
    let item = read_json(&w.state.join("rechecks/example-org-example-repo-101.json"));
    assert_eq!(item["rereview"], false, "{item}");
    request(&w, &["#102", "--queue", "--rereview", "--pick", "#102"]);
    let item = read_json(&w.state.join("rechecks/example-org-example-repo-102.json"));
    assert_eq!(item["rereview"], true, "{item}");
}

#[test]
fn a_poll_item_for_a_queued_pr_keeps_its_stack() {
    let w = Whooper::new();
    four(&w);
    request(&w, &["#102", "--queue"]);
    // The poll lists 102 at the same head, as while a GitHub review request for it stands.
    let mut polled = work_item(REPO, 102, &head_of(102));
    polled["base_ref"] = json!("ledger/rows-1");
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(
        w.state.join("poll/20310727T020000Z.json"),
        json!({"items": [polled]}).to_string(),
    )
    .unwrap();
    let selected: Vec<Value> = w
        .ok(&["select"])
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let item = selected.iter().find(|i| i["pr"] == 102).unwrap();
    assert_eq!(item["source"], "github_request");
    assert_eq!(item["stack"]["position"], 2);
    assert_eq!(item["base_sha"], head_of(101));
}

/// A local origin for sample-org/plain-repo with a stack of two: PR 21 on main changes base.txt, PR 22
/// on 21's branch adds child.txt. 21's branch is then deleted, as after it merged, and only GitHub's
/// refs/pull/21/head keeps its head. Returns the work item of 22 from whooper request --queue and 21's
/// head.
/// PRs 21 and 22 of sample-org/plain-repo, 22 on 21's branch, in a local origin, its clone, and the
/// fake GitHub; returns the origin and 21's head.
fn stacked_github(w: &Whooper) -> (PathBuf, String) {
    let origin = w.root().join("origin");
    fs::create_dir_all(&origin).unwrap();
    w.git(&origin, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(origin.join("base.txt"), "one\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "base"]);
    w.git(&origin, &["checkout", "--quiet", "-b", "stack-1"]);
    fs::write(origin.join("base.txt"), "one\nparent\n").unwrap();
    w.git(&origin, &["commit", "--quiet", "-am", "the parent"]);
    let parent = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "-b", "stack-2"]);
    fs::write(origin.join("child.txt"), "child\n").unwrap();
    w.git(&origin, &["add", "."]);
    w.git(&origin, &["commit", "--quiet", "-m", "the child"]);
    let child = w.git(&origin, &["rev-parse", "HEAD"]);
    w.git(&origin, &["checkout", "--quiet", "main"]);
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
    fake_github(w);
    let dir = w.fakes.join("github");
    for (number, head, base, sha) in [
        (21, "stack-1", "main", &parent),
        (22, "stack-2", "stack-1", &child),
    ] {
        github(w, "sample-org/plain-repo", &[open(number, head, base)]);
        let path = dir.join(format!("pr/sample-org-plain-repo-{number}.json"));
        let mut node = read_json(&path);
        node["headRefOid"] = json!(sha);
        fs::write(&path, node.to_string()).unwrap();
    }
    (origin, parent)
}

fn stacked_origin(w: &Whooper) -> (PathBuf, String) {
    let (origin, parent) = stacked_github(w);
    request(
        w,
        &[
            "sample-org/plain-repo#22",
            "--queue",
            "--pick",
            "sample-org/plain-repo#22",
        ],
    );
    w.git(&origin, &["update-ref", "refs/pull/21/head", &parent]);
    w.git(&origin, &["branch", "-D", "stack-1"]);
    let item = w.root().join("item.json");
    fs::copy(
        w.state.join("rechecks/sample-org-plain-repo-22.json"),
        &item,
    )
    .unwrap();
    (item, parent)
}

#[test]
fn a_queued_pr_in_a_stack_is_reviewed_against_its_parents_head_with_the_stack_in_its_prompt() {
    let w = Whooper::new();
    let (item, parent) = stacked_origin(&w);
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    // The parent's branch is gone, yet the review reads its head, and the diff is the child's alone.
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["merge_base"], parent);
    let patch = fs::read_to_string(run.join("diff.patch")).unwrap();
    assert!(patch.contains("+child"), "{patch}");
    assert!(!patch.contains("parent"), "{patch}");
    let prompt = fs::read_to_string(run.join("prompt.md")).unwrap();
    assert!(
        prompt.contains("- Stack: this PR is 2 of 2 in a stack of pull requests"),
        "{prompt}"
    );
    assert!(prompt.contains("  2. sample-org/plain-repo#22 “Change 22” by @alice (head stack-2, base stack-1, open) ← this PR"));
    assert!(prompt.contains(&format!(
        "- Its parent is sample-org/plain-repo#21, and the merge base above is taken from sample-org/plain-repo#21's head, {parent}"
    )));
}

#[test]
fn a_queued_pr_with_an_earlier_review_shows_queued_with_its_place_on_that_reviews_row() {
    let w = Whooper::new();
    four(&w);
    // A review from before the request.
    w.finished_run(
        "20200727T010000Z-103",
        REPO,
        103,
        findings(vec![], "look_first"),
    );
    request(&w, &["#103", "--queue"]);
    let listed: Value = serde_json::from_str(&w.ok(&["reviews"])).unwrap();
    let review = listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pr"] == 103)
        .unwrap()
        .clone();
    assert_eq!(review["rerun_requested"], true);
    assert_eq!(review["item"]["group"], "reviewing");
    assert!(
        review["item"]["detail"]
            .as_str()
            .unwrap()
            .ends_with("Review queued · Whooper isn't running · 3 of 4 in stack"),
        "{}",
        review["item"]["detail"]
    );
    // It is that review's row, not a request row of its own.
    let requests: Vec<i64> = listed["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["pr"].as_i64().unwrap())
        .collect();
    assert_eq!(requests, [101, 102, 104]);
}

#[test]
fn queue_asks_whooper_run_to_start_the_reviews_now_outside_the_hours_too() {
    let w = Whooper::new();
    stacked_github(&w);
    crate::run_now::outside_hours(&w);
    w.fake_claude("echo '# log' > \"$WHOOPER_RUN/log.md\";");
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the next round", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("outside the [schedule] hours")
    });
    let out = request(
        &w,
        &[
            "sample-org/plain-repo#22",
            "--queue",
            "--pick",
            "sample-org/plain-repo#22",
        ],
    );
    assert_eq!(
        (&out["queued"], &out["started"]),
        (&json!(1), &json!(1)),
        "{out}\n{}",
        fs::read_to_string(&log).unwrap()
    );
    let pr = pr_of(&out, 22);
    assert_eq!(
        (&pr["start"], &pr["queued"]),
        (&json!("started"), &json!(true))
    );
    assert_eq!(pr_of(&out, 21)["start"], Value::Null);
    let record = w.state.join(format!(
        "prs/sample-org-plain-repo-22/{}.first_review.json",
        pr["head_sha"].as_str().unwrap()
    ));
    wait_for("the review to end", || {
        record.exists() && read_json(&record)["status"] == "done"
    });
    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("--- review sample-org/plain-repo#22 "),
        "{text}"
    );
    assert!(!text.contains(" poll\n"), "{text}");
}

/// GitHub stack 300 of four, 201 on main up to 204, each on the branch of the one below, whose bodies
/// list the stack bottom first with a link to the stack as an item, as example-org/widgets's stacks do.
fn github_four(w: &Whooper) {
    fake_github(w);
    let body = format!(
        "## Stack\n\n- [Open stack #300](https://github.com/{REPO}/stack/300)\n\n0. main\n1. #201\n2. #202\n3. #203\n4. #204\n\n## Summary\n\nThings."
    );
    let pr = |number, head, base| Pr {
        number,
        head,
        base,
        state: "OPEN",
        body: &body,
    };
    github(
        w,
        REPO,
        &[
            pr(201, "gs/1", "main"),
            pr(202, "gs/2", "gs/1"),
            pr(203, "gs/3", "gs/2"),
            pr(204, "gs/4", "gs/3"),
        ],
    );
    github_stack(w, REPO, 300, &[201, 202, 203, 204]);
}

#[test]
fn a_stack_link_lists_the_github_stacks_prs_bottom_to_top_and_queues_them() {
    let w = Whooper::new();
    github_four(&w);
    let link = format!("https://github.com/{REPO}/stack/300");
    let out = request(&w, &["This", "stack", &link]);
    assert_eq!(out["resolved_by"], "refs");
    assert_eq!(numbers(&out), [201, 202, 203, 204]);
    assert_eq!(out["notes"], json!([]));
    assert_eq!(
        fs::read_to_string(w.fakes.join("github/stack-reads.log")).unwrap(),
        format!("repos/{REPO}/stacks/300\n")
    );
    let places: Vec<Value> = out["prs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            json!([
                p["stack"]["position"],
                p["stack"]["size"],
                p["stack"]["parent"],
                p["stack"]["children"]
            ])
        })
        .collect();
    let r = |n: i64| format!("{REPO}#{n}");
    assert_eq!(
        places,
        [
            json!([1, 4, null, [r(202)]]),
            json!([2, 4, r(201), [r(203)]]),
            json!([3, 4, r(202), [r(204)]]),
            json!([4, 4, r(203), []]),
        ]
    );
    assert_eq!(pr_of(&out, 203)["stack"]["base_sha"], head_of(202));

    let out = request(&w, &[&link, "--queue"]);
    assert_eq!(out["queued"], 4);
    let item = read_json(&w.state.join("rechecks/example-org-example-repo-203.json"));
    assert_eq!(item["source"], "request");
    assert_eq!(item["base_sha"], head_of(202));
    assert_eq!(item["stack"]["position"], 3);
    assert_eq!(item["stack"]["size"], 4);
}

#[test]
fn a_link_to_a_stack_github_does_not_have_fails_with_why() {
    let w = Whooper::new();
    github_four(&w);
    let link = format!("https://github.com/{REPO}/stack/999");
    let out = w.run(&["request", &link]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        format!(
            "whooper-request: found no pull requests for “{link}”: {REPO} stack 999: GitHub has no such stack"
        )
    );
    // Beside a PR the request names, it is a note.
    let out = request(&w, &[&link, "#202"]);
    assert_eq!(numbers(&out), [201, 202, 203, 204]);
    assert_eq!(
        out["notes"],
        json!([format!("{REPO} stack 999: GitHub has no such stack")])
    );
}

/// A PR of a GitHub stack brings the stack GitHub lists, every PR of it in one read, each with its
/// parent by branch, and not the bottom-first list its body holds, which read top first made each PR
/// the parent of the one below it.
#[test]
fn a_pr_of_a_github_stack_brings_the_stack_github_lists() {
    let w = Whooper::new();
    github_four(&w);
    let out = request(&w, &["#203"]);
    assert_eq!(numbers(&out), [201, 202, 203, 204]);
    assert_eq!(out["notes"], json!([]));
    assert_eq!(pr_of(&out, 201)["stack"]["parent"], Value::Null);
    assert_eq!(pr_of(&out, 202)["stack"]["parent"], format!("{REPO}#201"));
    assert_eq!(pr_of(&out, 204)["stack"]["position"], 4);
    // 203; the rest of its GitHub stack, with its branches' neighbors; the stack's children.
    assert_eq!(reads(&w), 3);
}

/// An agent's shell may be the user's zsh, whose startup files put the folder of the real gh, which
/// holds no login there, ahead of Whooper's gh on PATH, as Devin's shell did on 2026-12-09: the lookup
/// still reads through Whooper.
#[test]
fn a_descriptions_lookup_reads_through_whooper_when_the_users_zsh_startup_files_put_the_real_gh_first()
 {
    if !std::path::Path::new("/bin/zsh").exists() {
        eprintln!("no /bin/zsh; skipped");
        return;
    }
    let w = Whooper::new();
    four(&w);
    let gh = fs::read_to_string(w.fakes.join("gh")).unwrap();
    w.fake(
        "gh",
        &gh.replacen(
            "#!/bin/bash --posix\n",
            "case \"$1 $2\" in 'search prs') echo '[{\"number\":102}]'; exit 0;; esac\n",
            1,
        ),
    );
    let real = w.root().join("real-gh");
    script(
        &real.join("gh"),
        "echo 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4",
    );
    for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        fs::write(
            w.home.join(name),
            format!("export PATH='{}':$PATH\n", real.display()),
        )
        .unwrap();
    }
    let found = w.root().join("found");
    w.fake(
        "claude",
        &format!(
            "{{ echo \"reader=${{WHOOPER_GITHUB_READER:+set}}\"; echo \"first=$(command -v gh)\"; /bin/zsh -l -i -c 'gh search prs ledger rows --state open --json number' 2>&1; echo \"login=$(/bin/zsh -l -c 'command -v gh')\"; echo \"plain=$(/bin/zsh -c 'command -v gh')\"; }} > '{found}' 2>&1\necho '{{\"type\": \"result\", \"subtype\": \"success\", \"result\": \"example-org/example-repo#102\"}}'",
            found = found.display()
        ),
    );
    let ran = w
        .command(&["request", "the", "ledger", "rows", "stack"])
        .env_remove("ZDOTDIR")
        .env_remove("WHOOPER_USER_ZDOTDIR")
        .output_locked()
        .unwrap();
    let out: Value = serde_json::from_slice(&ran.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&ran.stderr)));
    assert_eq!(out["resolved_by"], "agent");
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    let said = fs::read_to_string(&found).unwrap();
    let shim = w.state.join("agent-github/bin/gh");
    assert!(said.contains("reader=set\n"), "{said}");
    assert!(
        said.contains(&format!("first={}\n", shim.display())),
        "{said}"
    );
    assert!(said.contains("[{\"number\":102}]"), "{said}");
    assert!(
        said.contains(&format!("login={}\n", shim.display())),
        "{said}"
    );
    assert!(
        said.contains(&format!("plain={}\n", shim.display())),
        "{said}"
    );
    assert!(!said.contains("gh auth login"), "{said}");
    let folder = fs::read_dir(w.state.join("requests"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = fs::read_to_string(folder.join("resolve.github-reads.jsonl")).unwrap();
    assert!(log.contains("\"result\":\"ok\""), "{log}");
}

/// A GitHub whose schema has no stack field refuses a read that asks for it; the reads then stop asking.
#[test]
fn a_github_without_stacks_is_read_without_them() {
    let w = Whooper::new();
    four(&w);
    let gh = fs::read_to_string(w.fakes.join("gh")).unwrap();
    w.fake(
        "gh",
        &gh.replacen(
            "#!/bin/bash --posix\n",
            "case \"$*\" in *'stack {'*) echo refused >> \"${0%/*}/refusals\"; echo '{\"errors\":[{\"message\":\"Field '\"'\"'stack'\"'\"' doesn'\"'\"'t exist on type '\"'\"'PullRequest'\"'\"'\",\"extensions\":{\"code\":\"undefinedField\",\"typeName\":\"PullRequest\",\"fieldName\":\"stack\"}}]}'; exit 1;; esac\n",
            1,
        ),
    );
    let out = request(&w, &["#103"]);
    assert_eq!(numbers(&out), [101, 102, 103, 104]);
    assert_eq!(
        fs::read_to_string(w.fakes.join("refusals")).unwrap(),
        "refused\n"
    );
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[test]
fn a_queued_review_is_asked_at_its_first_request_and_its_run_says_how_long_it_waited() {
    let w = Whooper::new();
    four(&w);
    let before = now();
    request(&w, &["#101", "--queue", "--pick", "#101"]);
    let listed = w.state.join("rechecks/example-org-example-repo-101.json");
    let asked = read_json(&listed)["asked_at"].as_i64().unwrap();
    assert!((before..=now()).contains(&asked), "{asked}");

    // Asking again for a review that still waits keeps the first ask's time.
    let mut item = read_json(&listed);
    item["asked_at"] = json!(before - 300);
    fs::write(&listed, item.to_string()).unwrap();
    let out = request(&w, &["#101", "--queue", "--pick", "#101"]);
    assert_eq!(out["queued"], 1);
    assert_eq!(read_json(&listed)["asked_at"], before - 300);
}

#[test]
fn a_review_records_its_ask_and_its_wait_in_run_json_and_its_listed_item_waits_no_more() {
    let w = Whooper::new();
    let (item, _) = stacked_origin(&w);
    let asked = now() - 100;
    let mut work = read_json(&item);
    work["asked_at"] = json!(asked);
    fs::write(&item, work.to_string()).unwrap();
    let listed = w.state.join("rechecks/sample-org-plain-repo-22.json");
    fs::write(&listed, work.to_string()).unwrap();
    // The agent copies the listed item as the review runs.
    let during = w.root().join("listed-during.json");
    w.fake_claude(&format!(
        "cp '{}' '{}'; echo '# log' > \"$WHOOPER_RUN/log.md\";",
        listed.display(),
        during.display()
    ));
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let ran = read_json(&run.join("run.json"));
    assert_eq!(ran["asked_at"], asked);
    let waited = ran["wait_seconds"].as_i64().unwrap();
    assert!((100..200).contains(&waited), "{waited}");
    // A review of it started, so asking again is a new ask.
    let during = read_json(&during);
    assert_eq!(during["head_sha"], work["head_sha"]);
    assert_eq!(during.get("asked_at"), None, "{during}");
}
