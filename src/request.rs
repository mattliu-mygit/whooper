//! whooper request: finds the pull requests a request names, such as PR links, `owner/repo#123`, `#123`,
//! or a description the review agent resolves, adds the rest of each one's stack, and with --queue puts
//! the chosen ones on the recheck list for the next round, each with its place in its stack.
//!
//! A stack is a chain of open pull requests in one repo where each one's base branch is the head branch
//! of the one below it, down to a PR whose base is the trunk. A PR body that lists its stack, as ghstack
//! writes ("Stack from ghstack" and a list of #numbers, the top first), links its PRs too when no base
//! branch does, and so does a GitHub stack, GitHub's own list of a stack's PRs, which a request can
//! also link (https://github.com/<owner>/<repo>/stack/<n>). Whooper reads GitHub with the user's gh
//! login, a few batched GraphQL reads and a REST read for each linked stack, and posts nothing.

use eevee_os::signals;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::config::{Whooper, table};
use crate::fsx::{self, Exit, Object, Result, read_object, str_of};
use crate::proc::{self, Ended};
use crate::work::{list_again, record_path, write_record};

/// A gh call that takes longer is stopped, as a sync's is.
const GH_SECONDS: u64 = 60;
/// The most PRs one request reads, so a branch that dozens of PRs target stops the expansion rather
/// than reading the whole repo. A stack longer than this is cut, and the output says so.
const MAX_PRS: usize = 40;
/// The children one read lists for a PR's head branch.
const CHILDREN: usize = 20;

/// The fields every read asks of a pull request. latestReviews, each reviewer's newest review, gives
/// the stack panel the user's own review of each PR of a stack (stack.json, status::github_review).
const FIELDS: &str = "number url title body state isDraft isCrossRepository baseRefName headRefName headRefOid additions deletions changedFiles author { login } repository { nameWithOwner defaultBranchRef { name } } latestReviews(first: 20) { nodes { author { login } state commit { oid } } }";

/// What the reads ask of a PR's GitHub stack: its first MAX_PRS PRs by position, bottom first.
/// GitHub added stacks in 2026; a GitHub whose schema lacks the field fails the whole read, so read
/// drops it then (NO_STACKS).
fn stack_fields() -> String {
    format!(
        " stack {{ number entries(first: {MAX_PRS}) {{ nodes {{ position pullRequest {{ number }} }} }} }}"
    )
}

/// Set once GitHub said PullRequest has no stack field, so the reads stop asking for it.
static NO_STACKS: AtomicBool = AtomicBool::new(false);

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-request: {}", message.into()))
}

/// One pull request a request names: owner/repo and number.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Ref {
    pub repo: String,
    pub pr: i64,
}

impl Ref {
    fn name(&self) -> String {
        format!("{}#{}", self.repo, self.pr)
    }
}

/// The PRs text names, in the order it names them, once each: GitHub PR URLs, `owner/repo#123`, and
/// `#123`, which means default's PR, or is skipped with a note when there is no default.
pub fn parse_refs(text: &str, default: Option<&str>) -> (Vec<Ref>, Vec<String>) {
    let re = Regex::new(
        r"https?://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/pull/(\d{1,9})|([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)#(\d{1,9})\b|(?:^|[^A-Za-z0-9_./#-])#(\d{1,9})\b",
    )
    .unwrap();
    let (mut refs, mut notes) = (Vec::<Ref>::new(), Vec::new());
    for c in re.captures_iter(text) {
        let found = if let (Some(repo), Some(pr)) = (c.get(1).or(c.get(3)), c.get(2).or(c.get(4))) {
            Some((repo.as_str().to_string(), pr.as_str()))
        } else if let Some(pr) = c.get(5) {
            match default {
                Some(repo) => Some((repo.to_string(), pr.as_str())),
                None => {
                    notes.push(format!(
                        "#{} names no repo, and the config has no [repos] table to read it in",
                        pr.as_str()
                    ));
                    None
                }
            }
        } else {
            None
        };
        if let Some((repo, pr)) = found {
            let r = Ref {
                repo,
                pr: pr.parse().unwrap_or(0),
            };
            if r.pr > 0 && !refs.contains(&r) {
                refs.push(r);
            }
        }
    }
    (refs, notes)
}

/// Each reviewer's newest review in a GraphQL latestReviews, as {login, state, commit}: state in
/// lowercase, such as approved, and commit the head it reviewed. A review still pending, which only
/// its author sees, is left out, as details_of leaves it out.
pub fn reviews_of(latest: &Value) -> Vec<Value> {
    latest["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["state"].is_string() && n["state"] != "PENDING")
        .map(|n| {
            json!({
                "login": n["author"]["login"].as_str().unwrap_or("ghost"),
                "state": n["state"].as_str().unwrap_or_default().to_lowercase(),
                "commit": n["commit"]["oid"],
            })
        })
        .collect()
}

/// A pull request as GitHub described it.
#[derive(Clone, Debug)]
struct Pr {
    repo: String,
    number: i64,
    url: String,
    title: String,
    body: String,
    state: String,
    draft: bool,
    fork: bool,
    base_ref: String,
    head_ref: String,
    head_sha: String,
    author: Option<String>,
    trunk: String,
    /// The lines the PR adds and removes and the files it changes, each None when GitHub gave none.
    additions: Option<i64>,
    deletions: Option<i64>,
    changed_files: Option<i64>,
    /// Each reviewer's newest review, as reviews_of reads it.
    reviews: Vec<Value>,
    /// The PRs of the GitHub stack it is in, bottom first, itself among them; empty outside one.
    github_stack: Vec<Ref>,
}

impl Pr {
    fn of(node: &Value) -> Option<Pr> {
        Some(Pr {
            repo: node["repository"]["nameWithOwner"].as_str()?.to_string(),
            number: node["number"].as_i64()?,
            url: node["url"].as_str().unwrap_or_default().to_string(),
            title: node["title"].as_str().unwrap_or_default().to_string(),
            body: node["body"].as_str().unwrap_or_default().to_string(),
            state: node["state"].as_str()?.to_lowercase(),
            draft: node["isDraft"] == true,
            fork: node["isCrossRepository"] == true,
            base_ref: node["baseRefName"].as_str()?.to_string(),
            head_ref: node["headRefName"].as_str()?.to_string(),
            head_sha: node["headRefOid"].as_str()?.to_string(),
            author: node["author"]["login"].as_str().map(String::from),
            trunk: node["repository"]["defaultBranchRef"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            additions: node["additions"].as_i64(),
            deletions: node["deletions"].as_i64(),
            changed_files: node["changedFiles"].as_i64(),
            reviews: reviews_of(&node["latestReviews"]),
            github_stack: github_stack_of(node),
        })
    }

    fn key(&self) -> Ref {
        Ref {
            repo: self.repo.clone(),
            pr: self.number,
        }
    }

    fn open(&self) -> bool {
        self.state == "open"
    }
}

/// The PRs of the GitHub stack a GraphQL PR node is in, bottom first, as stack_fields reads them.
fn github_stack_of(node: &Value) -> Vec<Ref> {
    let Some(repo) = node["repository"]["nameWithOwner"].as_str() else {
        return vec![];
    };
    let mut entries: Vec<(i64, i64)> = node["stack"]["entries"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some((
                e["position"].as_i64()?,
                e["pullRequest"]["number"].as_i64()?,
            ))
        })
        .collect();
    entries.sort();
    entries
        .into_iter()
        .map(|(_, pr)| Ref {
            repo: repo.to_string(),
            pr,
        })
        .collect()
}

/// One lookup of a read: a PR by number, the open PRs whose head is a branch, or those whose base is.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Lookup {
    Number(Ref),
    Head(String, String),
    Base(String, String),
}

fn query(lookups: &[Lookup], stacks: bool) -> String {
    let mut text = String::from("query {\n");
    for (i, lookup) in lookups.iter().enumerate() {
        let repo = match lookup {
            Lookup::Number(r) => &r.repo,
            Lookup::Head(repo, _) | Lookup::Base(repo, _) => repo,
        };
        let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
        let inner = match lookup {
            Lookup::Number(r) => format!("pullRequest(number: {}) {{ ...P }}", r.pr),
            Lookup::Head(_, branch) => format!(
                "pullRequests(headRefName: {}, states: OPEN, first: 5) {{ nodes {{ ...P }} }}",
                json!(branch)
            ),
            Lookup::Base(_, branch) => format!(
                "pullRequests(baseRefName: {}, states: OPEN, first: {CHILDREN}) {{ nodes {{ ...P }} }}",
                json!(branch)
            ),
        };
        text.push_str(&format!(
            "  a{i}: repository(owner: {}, name: {}) {{ {inner} }}\n",
            json!(owner),
            json!(name)
        ));
    }
    text.push_str("}\n");
    text.push_str(&format!(
        "fragment P on PullRequest {{ {FIELDS}{} }}",
        if stacks {
            stack_fields()
        } else {
            String::new()
        }
    ));
    text
}

/// One batched read: GitHub's answer, which may hold errors for some lookups, or why the read failed.
fn read(lookups: &[Lookup]) -> Result<Value> {
    let stacks = !NO_STACKS.load(Ordering::Relaxed);
    let captured = proc::run_captured(
        Command::new("gh").args([
            "api",
            "graphql",
            "-f",
            &format!("query={}", query(lookups, stacks)),
        ]),
        Some(Duration::from_secs(GH_SECONDS)),
    )?;
    proc::check()?;
    // gh prints GitHub's answer even when it exits 1 for errors inside it, such as one PR not found.
    if let Ok(answer) = serde_json::from_str::<Value>(captured.out.trim()) {
        if answer.get("data").is_some_and(Value::is_object) {
            return Ok(answer);
        }
        if stacks && no_stack_field(&answer) {
            NO_STACKS.store(true, Ordering::Relaxed);
            return read(lookups);
        }
    }
    let said = format!("{}{}", captured.err.trim(), captured.out.trim());
    Err(die(match captured.code {
        None => format!("gh api graphql took longer than {GH_SECONDS} seconds"),
        Some(_) if said.is_empty() => "gh api graphql failed".to_string(),
        Some(_) => format!(
            "gh api graphql failed: {}",
            said.lines().next().unwrap_or_default()
        ),
    }))
}

/// Whether GitHub refused a read because PullRequest has no stack field.
fn no_stack_field(answer: &Value) -> bool {
    answer["errors"].as_array().into_iter().flatten().any(|e| {
        e["extensions"]["code"] == "undefinedField" && e["extensions"]["fieldName"] == "stack"
    })
}

/// The GitHub stacks text links, as https://github.com/<owner>/<repo>/stack/<n>: owner/repo and the
/// stack's number, in the order text links them, once each.
pub fn parse_stack_links(text: &str) -> Vec<(String, i64)> {
    let re =
        Regex::new(r"https?://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/stacks?/(\d{1,9})\b")
            .unwrap();
    let mut out: Vec<(String, i64)> = vec![];
    for c in re.captures_iter(text) {
        let link = (c[1].to_string(), c[2].parse().unwrap_or(0));
        if link.1 > 0 && !out.contains(&link) {
            out.push(link);
        }
    }
    out
}

/// The PRs of repo's GitHub stack number, bottom first, from GitHub's stacks REST API with the user's
/// gh login; Ok(Err(note)) when GitHub has no such stack, and Err when the read fails otherwise.
pub fn read_github_stack(repo: &str, number: i64) -> Result<std::result::Result<Vec<Ref>, String>> {
    let captured = proc::run_captured(
        Command::new("gh").args(["api", &format!("repos/{repo}/stacks/{number}")]),
        Some(Duration::from_secs(GH_SECONDS)),
    )?;
    proc::check()?;
    let answer = serde_json::from_str::<Value>(captured.out.trim()).unwrap_or(Value::Null);
    if captured.code == Some(0)
        && let Some(prs) = answer["pull_requests"].as_array()
    {
        return Ok(Ok(prs
            .iter()
            .filter_map(|p| p["number"].as_i64())
            .map(|pr| Ref {
                repo: repo.to_string(),
                pr,
            })
            .collect()));
    }
    let said = format!("{}{}", captured.err.trim(), captured.out.trim());
    if said.contains("HTTP 404") || answer["status"] == "404" {
        return Ok(Err(format!(
            "{repo} stack {number}: GitHub has no such stack"
        )));
    }
    Err(die(match captured.code {
        None => {
            format!("gh api took longer than {GH_SECONDS} seconds reading {repo} stack {number}")
        }
        Some(_) => format!(
            "gh api failed reading {repo} stack {number}: {}",
            said.lines().next().unwrap_or("no output")
        ),
    }))
}

/// The PRs a body lists as its stack, top first as ghstack and Graphite write them: the list items
/// that follow a line naming a stack, each a `#123` of the body's repo or a PR URL.
fn body_stack(body: &str, repo: &str) -> Vec<Ref> {
    // Compiled once: the lists link 400 PRs at a time, and compiling it for each took 20 ms.
    static ITEM: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"^\s*(?:[*-]|\d+\.)\s").unwrap());
    let item = &*ITEM;
    let mut found = vec![];
    let mut in_list = false;
    for line in body.lines() {
        if line.to_lowercase().contains("stack") && !item.is_match(line) {
            in_list = true;
            continue;
        }
        if !in_list {
            continue;
        }
        if item.is_match(line) {
            if let Some(r) = parse_refs(line, Some(repo)).0.into_iter().next() {
                found.push(r);
            }
        } else if !line.trim().is_empty() {
            if !found.is_empty() {
                break;
            }
            in_list = false;
        }
    }
    if found.len() < 2 { vec![] } else { found }
}

/// The PRs pr's body lists as its stack, or none for a PR in a GitHub stack, whose list GitHub keeps:
/// the body of such a PR may list the stack bottom first, with a link to the stack as an item, as
/// example-org/widgets#4607 did on 2026-12-09, which read top first would make each PR the parent of the one
/// below it.
fn body_stack_of(pr: &Pr) -> Vec<Ref> {
    if pr.github_stack.is_empty() {
        body_stack(&pr.body, &pr.repo)
    } else {
        vec![]
    }
}

/// What the expansion found: every PR it read, by ref, in the order it read them, and the notes on what
/// it could not read.
struct Found {
    prs: Vec<Pr>,
    notes: Vec<String>,
    /// The read stopped at MAX_PRS, so a stack may lack PRs past them.
    cut: bool,
}

impl Found {
    fn get(&self, r: &Ref) -> Option<&Pr> {
        self.prs.iter().find(|p| &p.key() == r)
    }
}

/// Reads seeds, then each one's stack: for each open PR, the open PR whose head is its base branch,
/// down to the trunk, the open PRs whose base is its head branch, up to the tip, and the PRs its body
/// lists as its stack, a read for each step of the stack, every lookup of a step in one read.
fn expand(seeds: &[Ref]) -> Result<Found> {
    let mut found = Found {
        prs: vec![],
        notes: vec![],
        cut: false,
    };
    let mut asked: HashSet<Lookup> = HashSet::new();
    let mut next: Vec<Lookup> = seeds.iter().cloned().map(Lookup::Number).collect();
    while !next.is_empty() {
        next.retain(|l| asked.insert(l.clone()));
        if next.is_empty() {
            break;
        }
        let answer = read(&next)?;
        for (i, lookup) in next.iter().enumerate() {
            let alias = format!("a{i}");
            let data = &answer["data"][&alias];
            let nodes: Vec<&Value> = match lookup {
                Lookup::Number(r) => {
                    if data["pullRequest"].is_object() {
                        vec![&data["pullRequest"]]
                    } else {
                        let said: Vec<&str> = answer["errors"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|e| e["path"][0] == alias.as_str())
                            .filter_map(|e| e["message"].as_str())
                            .collect();
                        found.notes.push(if said.is_empty() {
                            format!("{}: GitHub has no such pull request", r.name())
                        } else {
                            format!("{}: {}", r.name(), said.join("; "))
                        });
                        vec![]
                    }
                }
                Lookup::Head(..) | Lookup::Base(..) => data["pullRequests"]["nodes"]
                    .as_array()
                    .map(|n| n.iter().collect())
                    .unwrap_or_default(),
            };
            for pr in nodes.into_iter().filter_map(Pr::of) {
                if found.get(&pr.key()).is_some() {
                    continue;
                }
                if found.prs.len() >= MAX_PRS {
                    found.cut = true;
                    break;
                }
                found.prs.push(pr);
            }
        }
        next = vec![];
        if found.cut {
            break;
        }
        for pr in &found.prs {
            // GitHub's stack names every PR of it in one read, rather than a read for each step.
            for r in body_stack_of(pr)
                .into_iter()
                .chain(pr.github_stack.iter().cloned())
            {
                if found.get(&r).is_none() {
                    next.push(Lookup::Number(r));
                }
            }
            // A fork's branches are not the repo's, and the trunk is no PR's head.
            if !pr.open() || pr.fork {
                continue;
            }
            if pr.base_ref != pr.trunk
                && !found
                    .prs
                    .iter()
                    .any(|p| p.repo == pr.repo && p.head_ref == pr.base_ref && p.open())
            {
                next.push(Lookup::Head(pr.repo.clone(), pr.base_ref.clone()));
            }
            if pr.head_ref != pr.trunk {
                next.push(Lookup::Base(pr.repo.clone(), pr.head_ref.clone()));
            }
        }
    }
    if found.cut {
        found.notes.push(format!(
            "read the first {MAX_PRS} pull requests and stopped; name fewer to see the rest"
        ));
    }
    Ok(found)
}

/// Each PR's parent in its stack: the open PR whose head branch is its base branch, else the PR below
/// it in its GitHub stack, else the PR below it in a stack its own or another PR's body lists. by_branch says the base branch named it, so the
/// parent's head is where this PR's own changes start.
struct Parent {
    of: Ref,
    by_branch: bool,
}

fn parents(found: &Found) -> HashMap<Ref, Parent> {
    let mut out = HashMap::new();
    // The open PRs of each repo and head branch, in found's order, so the lists' 400 PRs take a lookup
    // each rather than a pass over all of them.
    let mut by_head: HashMap<(&str, &str), Vec<&Pr>> = HashMap::new();
    for p in found.prs.iter().filter(|p| !p.fork && p.open()) {
        by_head
            .entry((p.repo.as_str(), p.head_ref.as_str()))
            .or_default()
            .push(p);
    }
    for pr in &found.prs {
        if pr.fork {
            continue;
        }
        if let Some(parent) = by_head
            .get(&(pr.repo.as_str(), pr.base_ref.as_str()))
            .and_then(|heads| heads.iter().find(|p| p.number != pr.number))
        {
            out.insert(
                pr.key(),
                Parent {
                    of: parent.key(),
                    by_branch: true,
                },
            );
        }
    }
    for pr in &found.prs {
        for pair in pr.github_stack.windows(2) {
            let (below, above) = (&pair[0], &pair[1]);
            if let (Some(b), Some(a)) = (found.get(below), found.get(above)) {
                out.entry(above.clone()).or_insert(Parent {
                    of: below.clone(),
                    by_branch: !a.fork && !b.fork && a.base_ref == b.head_ref,
                });
            }
        }
    }
    for pr in &found.prs {
        // Top first, as ghstack writes it: each PR's parent is the one listed after it.
        let listed = body_stack_of(pr);
        for pair in listed.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            if found.get(above).is_some_and(|a| a.github_stack.is_empty())
                && found.get(below).is_some()
            {
                out.entry(above.clone()).or_insert(Parent {
                    of: below.clone(),
                    by_branch: false,
                });
            }
        }
    }
    out
}

/// The stacks, each bottom to top: from each PR without a parent, it and the PRs above it, depth first,
/// children by number. Stacks come in the order the request named their first PR. A PR a loop of body
/// links leaves out is a stack of its own.
fn stacks(found: &Found, parents: &HashMap<Ref, Parent>, seeds: &[Ref]) -> Vec<Vec<Ref>> {
    let mut children: HashMap<Ref, Vec<Ref>> = HashMap::new();
    for pr in &found.prs {
        if let Some(parent) = parents.get(&pr.key()) {
            children
                .entry(parent.of.clone())
                .or_default()
                .push(pr.key());
        }
    }
    for list in children.values_mut() {
        list.sort_by_key(|r| (r.repo.clone(), r.pr));
    }
    fn walk(
        r: &Ref,
        children: &HashMap<Ref, Vec<Ref>>,
        seen: &mut HashSet<Ref>,
        out: &mut Vec<Ref>,
    ) {
        if !seen.insert(r.clone()) {
            return;
        }
        out.push(r.clone());
        for child in children.get(r).into_iter().flatten() {
            walk(child, children, seen, out);
        }
    }
    let mut seen = HashSet::new();
    let mut all = vec![];
    for pr in &found.prs {
        if !parents.contains_key(&pr.key()) {
            let mut stack = vec![];
            walk(&pr.key(), &children, &mut seen, &mut stack);
            all.push(stack);
        }
    }
    for pr in &found.prs {
        if !seen.contains(&pr.key()) {
            let mut stack = vec![];
            walk(&pr.key(), &HashMap::new(), &mut seen, &mut stack);
            all.push(stack);
        }
    }
    let first = |stack: &Vec<Ref>| {
        seeds
            .iter()
            .position(|s| stack.contains(s))
            .unwrap_or(usize::MAX)
    };
    all.sort_by_key(first);
    all
}

/// Each PR of stack, bottom first, as a work item's stack lists it.
fn stack_entries(stack: &[Ref], found: &Found, parents: &HashMap<Ref, Parent>) -> Vec<Value> {
    stack
        .iter()
        .map(|r| {
            let pr = found.get(r).unwrap();
            json!({"repo": pr.repo, "pr": pr.number, "title": pr.title, "author": pr.author,
                   "head_ref": pr.head_ref, "base_ref": pr.base_ref, "head_sha": pr.head_sha,
                   "state": pr.state, "parent": parents.get(r).map(|p| p.of.name()),
                   "additions": pr.additions, "deletions": pr.deletions, "changed_files": pr.changed_files})
        })
        .collect()
}

/// The stack of repo's PR pr as GitHub has it now, bottom first, each PR as a work item's stack lists
/// it, with notes on what the read could not find; no PRs when the PR is in no stack of two or more.
pub fn stack_of(repo: &str, pr: i64) -> Result<(Vec<Value>, Vec<String>)> {
    let seed = Ref {
        repo: repo.to_string(),
        pr,
    };
    let found = expand(std::slice::from_ref(&seed))?;
    let parents = parents(&found);
    let entries = stacks(&found, &parents, std::slice::from_ref(&seed))
        .into_iter()
        .find(|s| s.contains(&seed) && s.len() > 1)
        .map(|s| stack_entries(&s, &found, &parents))
        .unwrap_or_default();
    Ok((entries, found.notes))
}

/// The PRs of stack whose parent is r, as owner/repo#123.
fn children_of(stack: &[Ref], parents: &HashMap<Ref, Parent>, r: &Ref) -> Vec<String> {
    stack
        .iter()
        .filter(|c| parents.get(c).is_some_and(|p| &p.of == r))
        .map(Ref::name)
        .collect()
}

/// One PR of the lists with the branches a sync or a request read for it.
#[derive(Clone)]
pub struct Branches {
    pub repo: String,
    pub pr: i64,
    /// open, merged, or closed.
    pub state: String,
    pub fork: bool,
    pub base_ref: String,
    pub head_ref: String,
}

/// The place of each of prs that is in a stack of two or more among prs alone, linked as a request
/// links them by branch: {id, position, size, parent, children, bottom_base_ref}, as whooper request
/// gives its PRs, bottom first. id is the bottom PR's owner/repo#123, the same for each read of the
/// stack, and bottom_base_ref the branch the bottom PR merges into, such as main. A PR the lists leave
/// out splits its stack in two here, since the lists show only their own PRs.
pub fn list_stacks(prs: &[Branches]) -> HashMap<Ref, Value> {
    let found = Found {
        prs: prs
            .iter()
            .map(|b| Pr {
                repo: b.repo.clone(),
                number: b.pr,
                url: String::new(),
                title: String::new(),
                body: String::new(),
                state: b.state.clone(),
                draft: false,
                fork: b.fork,
                base_ref: b.base_ref.clone(),
                head_ref: b.head_ref.clone(),
                head_sha: String::new(),
                author: None,
                trunk: String::new(),
                additions: None,
                deletions: None,
                changed_files: None,
                reviews: vec![],
                github_stack: vec![],
            })
            .collect(),
        notes: vec![],
        cut: false,
    };
    let parents = parents(&found);
    let mut out = HashMap::new();
    for stack in stacks(&found, &parents, &[]) {
        if stack.len() < 2 {
            continue;
        }
        let bottom = found.get(&stack[0]).unwrap();
        for (at, r) in stack.iter().enumerate() {
            out.insert(
                r.clone(),
                json!({
                    "id": stack[0].name(),
                    "position": at + 1,
                    "size": stack.len(),
                    "parent": parents.get(r).map(|p| p.of.name()),
                    "children": children_of(&stack, &parents, r),
                    "bottom_base_ref": bottom.base_ref,
                }),
            );
        }
    }
    out
}

/// The stacks around one PR as GitHub has them now, read as a request reads them (expand): every PR
/// the read found, which may hold other branches of the stack, and each one's parent.
pub struct Tree {
    found: Found,
    parents: HashMap<Ref, Parent>,
}

/// Reads repo's PR pr and the rest of its stack from GitHub (expand), at most MAX_PRS PRs; Err when a
/// read fails, as when gh cannot reach GitHub.
pub fn tree_of(repo: &str, pr: i64) -> Result<Tree> {
    let found = expand(&[Ref {
        repo: repo.to_string(),
        pr,
    }])?;
    let parents = parents(&found);
    Ok(Tree { found, parents })
}

impl Tree {
    /// Whether the read found repo's PR pr.
    pub fn has(&self, repo: &str, pr: i64) -> bool {
        self.found
            .prs
            .iter()
            .any(|p| p.repo == repo && p.number == pr)
    }

    /// The line of the stack through repo's PR pr, bottom first, as stack.json saves it: the PRs below
    /// it down to the bottom, it, and the PRs built on it, children by number, each {pr, title, state,
    /// draft, base_ref, head_ref, head_sha, reviews}, reviews as reviews_of gives them; a PR on another
    /// branch of the stack, which neither builds on it nor lies under it, is left out. cut says the read
    /// stopped at MAX_PRS, so PRs may be missing.
    pub fn line(&self, repo: &str, pr: i64) -> Value {
        let me = Ref {
            repo: repo.to_string(),
            pr,
        };
        let mut below = vec![];
        let mut seen = HashSet::from([me.clone()]);
        let mut at = &me;
        while let Some(parent) = self.parents.get(at) {
            if !seen.insert(parent.of.clone()) {
                break;
            }
            below.push(parent.of.clone());
            at = &parent.of;
        }
        below.reverse();
        let mut line = below;
        // Depth first from this PR, each PR's children by number, as stacks orders them.
        let mut next = vec![me];
        while let Some(r) = next.pop() {
            line.push(r.clone());
            let mut children: Vec<Ref> = self
                .parents
                .iter()
                .filter(|(child, p)| p.of == r && seen.insert((*child).clone()))
                .map(|(child, _)| child.clone())
                .collect();
            children.sort_by_key(|c| std::cmp::Reverse(c.pr));
            next.extend(children);
        }
        let prs: Vec<Value> = line
            .iter()
            .filter_map(|r| self.found.get(r))
            .map(|p| {
                json!({"pr": p.number, "title": p.title, "state": p.state, "draft": p.draft,
                       "base_ref": p.base_ref, "head_ref": p.head_ref, "head_sha": p.head_sha,
                       "reviews": p.reviews})
            })
            .collect();
        json!({"prs": prs, "cut": self.found.cut})
    }
}

/// Whether a review of the PR at head is done: its record there says done.
fn reviewed_at(state: &Path, pr: &Pr) -> bool {
    let item = work_key(pr);
    read_object(&record_path(state, &item)).is_some_and(|r| str_of(&r, "status") == Some("done"))
}

/// The fields record_path and recheck_path read.
fn work_key(pr: &Pr) -> Object {
    json!({"kind": "first_review", "repo": pr.repo, "pr": pr.number, "head_sha": pr.head_sha})
        .as_object()
        .unwrap()
        .clone()
}

/// The field of a work item whooper request --queue sets: true with --rereview, so a sync reviews the
/// PR again once new commits change its code, as it does every review that came another way, such as
/// a Slack ask, and false without, so the requested review runs once (crate::sync's queue_rereview).
/// A request queued before the field existed has none, and keeps the re-reviews requests had then.
pub const REREVIEW: &str = "rereview";

/// Whether item is a review whooper request queued without --rereview, which new commits don't
/// review again (REREVIEW).
pub fn runs_once(item: &Object) -> bool {
    item.get("source") == Some(&json!("request")) && item.get(REREVIEW) == Some(&json!(false))
}

/// What whooper request prints, and with queue, what it queued. picks names the PRs to queue; without
/// any, it queues each PR it selects by default; rereview asks for re-reviews of them (REREVIEW).
pub fn request(
    whooper: &Whooper,
    text: &str,
    queue: bool,
    picks: &[String],
    rereview: bool,
) -> Result<Value> {
    let repos = table(&whooper.values, "repos");
    let takes = crate::config::Reviewed::of(&whooper.values);
    let default = repos.keys().next().map(String::as_str);
    let (mut seeds, mut notes) = parse_refs(text, default);
    // A linked GitHub stack brings its PRs, bottom first, after the PRs text names itself.
    let links = parse_stack_links(text);
    for (repo, number) in &links {
        match read_github_stack(repo, *number)? {
            Ok(refs) => {
                for r in refs {
                    if !seeds.contains(&r) {
                        seeds.push(r);
                    }
                }
            }
            Err(note) => notes.push(note),
        }
    }
    let resolved_by = if seeds.is_empty() && links.is_empty() {
        if text.trim().is_empty() {
            return Err(die(
                "usage: whooper request <PR links, stack links, owner/repo#123, #123, or a description> [--queue] [--pick <owner/repo#123>]...",
            ));
        }
        let (refs, said) = resolve(whooper, text)?;
        if refs.is_empty() {
            return Err(die(format!(
                "the agent found no pull requests for “{}”{}",
                text.trim(),
                said.map(|s| format!(": {s}")).unwrap_or_default()
            )));
        }
        seeds = refs;
        "agent"
    } else {
        "refs"
    };
    let found = expand(&seeds)?;
    notes.extend(found.notes.iter().cloned());
    if found.prs.is_empty() {
        return Err(die(format!(
            "found no pull requests for “{}”{}",
            text.trim(),
            if notes.is_empty() {
                String::new()
            } else {
                format!(": {}", notes.join("; "))
            }
        )));
    }
    let parents = parents(&found);
    let stacks = stacks(&found, &parents, &seeds);
    let picks: Vec<Ref> = picks
        .iter()
        .flat_map(|p| parse_refs(p, default).0)
        .collect();
    for pick in &picks {
        if found.get(pick).is_none() {
            return Err(die(format!(
                "--pick {} is not among the pull requests the request found",
                pick.name()
            )));
        }
    }
    let state = &whooper.state;
    let mut listed = vec![];
    let mut queued = 0;
    // Each queued review's work item, with its place in listed.
    let mut started: Vec<(usize, Object)> = vec![];
    let mut refused: Vec<String> = vec![];
    for (index, stack) in stacks.iter().enumerate() {
        let entries = stack_entries(stack, &found, &parents);
        for (at, r) in stack.iter().enumerate() {
            let pr = found.get(r).unwrap();
            let parent = parents.get(r);
            let base_sha = parent
                .filter(|p| p.by_branch)
                .and_then(|p| found.get(&p.of))
                .map(|p| p.head_sha.clone());
            let children = children_of(stack, &parents, r);
            let reviewed = reviewed_at(state, pr);
            let mut pr_notes = vec![];
            let mut queueable = true;
            if !pr.open() {
                pr_notes.push(format!("{} on GitHub, so not queued", pr.state));
                queueable = false;
            }
            // A request is the user's own ask, which sets up a repo without a table (Reviewed).
            if !takes.includes(&pr.repo, true) {
                pr_notes.push(format!(
                    "the config has no [repos.\"{}\"] table, so Whooper can't review it",
                    pr.repo
                ));
                queueable = false;
            }
            let item = work_key(pr);
            if crate::intent::parked(state, &pr.repo, pr.number) {
                pr_notes.push("you parked it; unpark it to review it again".into());
                queueable = false;
            }
            let record = read_object(&record_path(state, &item));
            let status = record.as_ref().and_then(|r| str_of(r, "status"));
            if status == Some("running") {
                pr_notes.push("a review of this head is running now".into());
                queueable = false;
            }
            let listed_now = read_object(&crate::work::recheck_path(state, &item));
            let already = status == Some("retry")
                && listed_now.as_ref().is_some_and(|l| {
                    str_of(l, "source") == Some("request")
                        && str_of(l, "head_sha") == Some(&pr.head_sha)
                });
            if already {
                pr_notes.push("already queued".into());
            }
            if reviewed {
                pr_notes.push("reviewed at this head".into());
            }
            if pr.draft {
                pr_notes.push("draft".into());
            }
            let selected = queueable && !reviewed && !already;
            let chosen = if picks.is_empty() {
                selected
            } else {
                picks.contains(r)
            };
            let mut queued_it = Value::Null;
            if queue {
                // A pick it can't queue says why, and the other picks still queue, since the page picks
                // from an earlier read, after which a round may have started one PR's review.
                if chosen && !queueable {
                    refused.push(format!(
                        "{} can't be queued: {}",
                        r.name(),
                        pr_notes.join("; ")
                    ));
                }
                let chosen = chosen && queueable;
                if chosen {
                    let mut work = item.clone();
                    work.insert("base_ref".into(), json!(pr.base_ref));
                    work.insert("source".into(), json!("request"));
                    work.insert(REREVIEW.into(), json!(rereview));
                    work.insert("slack".into(), Value::Null);
                    work.insert(
                        "reason".into(),
                        json!(format!(
                            "{} asked Whooper to review it, with the request “{}”.",
                            whooper.login,
                            text.trim()
                        )),
                    );
                    work.insert("base_sha".into(), json!(base_sha));
                    work.insert(
                        "stack".into(),
                        json!({"position": at + 1, "size": stack.len(), "prs": entries}),
                    );
                    // retry, as whooper rerun writes it: the user asked for this review, so select's
                    // limit on failures does not hold it.
                    write_record(state, &work, "retry")?;
                    list_again(state, &work, &pr.head_sha)?;
                    // A new request brings back a PR the user marked done or removed; a parked one
                    // is not queueable.
                    crate::intent::clear(state, &pr.repo, pr.number)?;
                    queued += 1;
                    started.push((listed.len(), work));
                }
                queued_it = json!(chosen);
            }
            listed.push(json!({
                "repo": pr.repo,
                "pr": pr.number,
                "url": pr.url,
                "title": pr.title,
                "author": pr.author,
                "state": pr.state,
                "draft": pr.draft,
                "base_ref": pr.base_ref,
                "head_ref": pr.head_ref,
                "head_sha": pr.head_sha,
                "additions": pr.additions,
                "deletions": pr.deletions,
                "changed_files": pr.changed_files,
                "stack": {
                    "id": index + 1,
                    "position": at + 1,
                    "size": stack.len(),
                    "parent": parent.map(|p| p.of.name()),
                    "children": children,
                    "base_sha": base_sha,
                },
                "reviewed_at_head": reviewed,
                "queueable": queueable,
                "selected": selected,
                "notes": pr_notes,
                "queued": queued_it,
            }));
        }
    }
    // Nothing queued and a pick refused fails with why; a pick refused beside others queued is in the
    // notes, and its PR says queued false.
    if queued == 0 && !refused.is_empty() {
        return Err(die(refused.join("; ")));
    }
    notes.extend(refused);
    // whooper run starts the queued reviews now; each PR says how its review starts.
    let items: Vec<Object> = started.iter().map(|(_, item)| item.clone()).collect();
    let starts = if items.is_empty() {
        vec![]
    } else {
        crate::round::start_now(state, &items)
    };
    for ((at, _), start) in started.iter().zip(&starts) {
        let (word, ahead) = start_word(*start);
        listed[*at]["start"] = json!(word);
        listed[*at]["ahead"] = json!(ahead);
    }
    let mut out = json!({
        "format": 1,
        "text": text.trim(),
        "resolved_by": resolved_by,
        "prs": listed,
        "notes": notes,
    });
    if queue {
        out["queued"] = json!(queued);
        out["started"] = json!(
            starts
                .iter()
                .filter(|s| **s == crate::round::Start::Started)
                .count()
        );
    }
    Ok(out)
}

/// How a queued review starts, as whooper request prints it: started, waits, with how many reviews
/// come before it in the round's queue, paused, stopped while whooper run is not running, or pending
/// while it is neither started nor in a queue yet.
fn start_word(start: crate::round::Start) -> (&'static str, Option<usize>) {
    use crate::round::Start;
    match start {
        Start::Started => ("started", None),
        Start::Waits(ahead) => ("waits", Some(ahead)),
        Start::Paused => ("paused", None),
        Start::NotRunning => ("stopped", None),
        // A request is no sync's item, so it never waits for its PR to settle (src/settle.rs).
        Start::Pending | Start::Settles(_) => ("pending", None),
    }
}

/// The prompt that asks the agent which PRs text means.
pub(crate) fn resolve_prompt(whooper: &Whooper, text: &str) -> Result<String> {
    let repos: Vec<&str> = table(&whooper.values, "repos")
        .keys()
        .map(String::as_str)
        .collect();
    Ok(format!(
        "You find the GitHub pull requests that a request to Whooper, a review helper, names. The request is from {login}, in their words:\n\n<request>\n{text}\n</request>\n\n{purpose}\n\nThe repos Whooper reviews: {repos}. Read GitHub with gh, which Whooper answers with {login}'s login for the repos it reviews; this run allows only `gh pr list`, `gh pr view`, and `gh search prs`, all of which only read. For example `gh pr list --repo {first} --author <login> --state open --json number,title,author,headRefName,baseRefName` lists someone's open PRs, and `gh search prs --repo {first} <words> --state open --json number,title,author` searches titles and bodies.\n\nWhen the request names a stack, any one PR of the stack is enough: Whooper adds the rest of the stack itself.\n\nAnswer with the pull requests only, one per line, each as owner/repo#number, such as {first}#123, and no other text. When no pull request fits, answer one line: none: and why.\n\n{how_to_write}\n",
        how_to_write = crate::prompt::how_to_write(whooper)?,
        purpose = crate::prompt::purpose(whooper)?,
        login = whooper.login,
        text = text.trim(),
        repos = if repos.is_empty() {
            "none configured".to_string()
        } else {
            repos.join(", ")
        },
        first = repos.first().copied().unwrap_or("owner/repo"),
    ))
}

/// Asks the review agent, with the review model, which PRs text means: a run that may read GitHub with
/// the user's gh login through gh pr list, gh pr view, and gh search prs, and do nothing else. Its
/// files go in <state>/requests/<time>/. Returns the PRs its answer names and, when it names none,
/// its answer's first line.
fn resolve(whooper: &Whooper, text: &str) -> Result<(Vec<Ref>, Option<String>)> {
    let agent = whooper.agent("review");
    if crate::agent::Agent::from_name(&agent).is_none() {
        return Err(die(format!(
            "the config's review agent {agent} is not one Whooper runs"
        )));
    }
    signals::catch();
    let folder = new_folder(&whooper.state.join("requests"))?;
    let prompt = folder.join("prompt.md");
    fs::write(&prompt, resolve_prompt(whooper, text)?)?;
    let answer = folder.join("answer.md");
    let prefix = folder.join("resolve");
    let minutes = whooper.limits.ask;
    let ended = crate::agent::run(
        whooper,
        &agent,
        &crate::agent::Job::Resolve {
            prompt: &prompt,
            answer: &answer,
            prefix: &prefix,
        },
        Duration::from_secs_f64(minutes * 60.0),
        None,
        &[],
    )?;
    let code = match ended {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => {
            return Err(die(format!(
                "the agent passed its {}-minute limit while finding the pull requests; see {}",
                fsx::number(minutes),
                folder.display()
            )));
        }
        Ended::Exited(code) => code,
    };
    let said = fsx::read_text(&answer).unwrap_or_default();
    if code != 0 || said.trim().is_empty() {
        return Err(die(format!(
            "the agent exited {code} without an answer while finding the pull requests; see {}",
            folder.display()
        )));
    }
    let first = said
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(String::from);
    // "none: the only ledger rows PR, #1, is merged" names a PR only to say why none fits.
    if first
        .as_deref()
        .is_some_and(|l| l.to_lowercase().starts_with("none:"))
    {
        return Ok((vec![], first));
    }
    let repos = table(&whooper.values, "repos");
    let (refs, _) = parse_refs(&said, repos.keys().next().map(String::as_str));
    Ok((refs, first))
}

/// A new folder under parent named by the UTC time, with -2, -3, and so on for a second in the same
/// second.
fn new_folder(parent: &Path) -> Result<PathBuf> {
    fs::create_dir_all(parent)?;
    let stamp = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let mut n = 1;
    loop {
        let name = if n == 1 {
            stamp.clone()
        } else {
            format!("{stamp}-{n}")
        };
        let path = parent.join(name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    }
}

/// The lines a review's prompt adds for a PR in a stack: where it sits, its parent and children, and
/// which changes are its own; and for any PR whose base changed since it was queued, how
/// (crate::base_change).
pub fn prompt_lines(item: &Object) -> String {
    // How the base changed since the item was queued, which replaces what the stack says of it.
    let changed = crate::base_change::prompt_line(item);
    let Some(stack) = item.get("stack").and_then(Value::as_object) else {
        return changed.unwrap_or_default();
    };
    let prs: Vec<&Object> = stack
        .get("prs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let me = format!(
        "{}#{}",
        str_of(item, "repo").unwrap_or_default(),
        item["pr"]
    );
    let name = |p: &Object| format!("{}#{}", str_of(p, "repo").unwrap_or_default(), p["pr"]);
    let shown = |p: &Object| {
        format!(
            "{} “{}” by @{} (head {}, base {}, {})",
            name(p),
            str_of(p, "title").unwrap_or_default(),
            str_of(p, "author").unwrap_or("unknown"),
            str_of(p, "head_ref").unwrap_or_default(),
            str_of(p, "base_ref").unwrap_or_default(),
            str_of(p, "state").unwrap_or_default()
        )
    };
    let list: Vec<String> = prs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mark = if name(p) == me { " ← this PR" } else { "" };
            format!("  {}. {}{mark}", i + 1, shown(p))
        })
        .collect();
    let parent = prs
        .iter()
        .find(|p| name(p) == me)
        .and_then(|p| str_of(p, "parent").map(String::from));
    let children: Vec<String> = prs
        .iter()
        .filter(|p| str_of(p, "parent") == Some(&me))
        .map(|p| name(p))
        .collect();
    let mut text = format!(
        "\n- Stack: this PR is {} of {} in a stack of pull requests, bottom (nearest the trunk) to top:\n{}",
        stack.get("position").cloned().unwrap_or(Value::Null),
        stack.get("size").cloned().unwrap_or(Value::Null),
        list.join("\n")
    );
    match (&parent, str_of(item, "base_sha")) {
        _ if changed.is_some() => text.push_str(changed.as_deref().unwrap_or_default()),
        (Some(parent), Some(sha)) => text.push_str(&format!(
            "\n- Its parent is {parent}, and the merge base above is taken from {parent}'s head, {sha}: the diff holds only this PR's own changes. Review those; the parent's changes are its own review's."
        )),
        (Some(parent), None) => text.push_str(&format!(
            "\n- Its parent is {parent}. Review this PR's own changes, not the parent's."
        )),
        (None, _) => text.push_str("\n- It is the bottom of the stack, based on the trunk."),
    }
    if !children.is_empty() {
        text.push_str(&format!(
            "\n- Built on it: {}. A change here that they depend on matters to them too.",
            children.join(", ")
        ));
    }
    text
}

/// How the lists word a queued PR's place in its stack, such as "2 of 4 in stack", or None outside one.
pub fn stack_words(item: &Object) -> Option<String> {
    let stack = item.get("stack")?;
    let (position, size) = (stack["position"].as_i64()?, stack["size"].as_i64()?);
    (size > 1).then(|| format!("{position} of {size} in stack"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(repo: &str, pr: i64) -> Ref {
        Ref {
            repo: repo.into(),
            pr,
        }
    }

    #[test]
    fn refs_are_read_from_urls_full_names_and_numbers_in_order_once() {
        let (refs, notes) = parse_refs(
            "review https://github.com/o/r/pull/12 and x/y#3, then #12 (#40) o/r#12",
            Some("o/r"),
        );
        assert_eq!(refs, vec![r("o/r", 12), r("x/y", 3), r("o/r", 40)]);
        assert!(notes.is_empty());
        let (refs, notes) = parse_refs("#5", None);
        assert!(refs.is_empty());
        assert_eq!(notes.len(), 1);
        assert!(
            parse_refs("the ledger rows stack by jamie", Some("o/r"))
                .0
                .is_empty()
        );
    }

    #[test]
    fn stack_links_are_read_in_order_once_and_name_no_pr() {
        let text = "This stack https://github.com/example-org/widgets/stack/4620 and https://github.com/o/r/stack/7, again https://github.com/example-org/widgets/stack/4620";
        assert_eq!(
            parse_stack_links(text),
            vec![
                ("example-org/widgets".to_string(), 4620),
                ("o/r".to_string(), 7)
            ]
        );
        assert!(parse_refs(text, Some("o/r")).0.is_empty());
        assert!(parse_stack_links("https://github.com/o/r/pull/7 o/r#8").is_empty());
    }

    #[test]
    fn a_nodes_github_stack_is_its_entries_by_position() {
        let node = json!({"repository": {"nameWithOwner": "o/r"}, "stack": {"number": 9, "entries": {"nodes": [
            {"position": 2, "pullRequest": {"number": 5}},
            {"position": 1, "pullRequest": {"number": 8}},
            {"position": 3, "pullRequest": {"number": 4}}]}}});
        assert_eq!(
            github_stack_of(&node),
            vec![r("o/r", 8), r("o/r", 5), r("o/r", 4)]
        );
        assert!(
            github_stack_of(&json!({"repository": {"nameWithOwner": "o/r"}, "stack": null}))
                .is_empty()
        );
        let refused = json!({"errors": [{"message": "Field 'stack' doesn't exist on type 'PullRequest'",
            "extensions": {"code": "undefinedField", "typeName": "PullRequest", "fieldName": "stack"}}]});
        assert!(no_stack_field(&refused));
        assert!(!no_stack_field(
            &json!({"errors": [{"message": "Something else"}]})
        ));
    }

    #[test]
    fn a_body_lists_its_stack_top_first() {
        let body = "Fixes things.\n\nStack from [ghstack](https://github.com/ezyang/ghstack):\n* #13\n* __->__ #12\n* #11\n\nMore text.";
        assert_eq!(
            body_stack(body, "o/r"),
            vec![r("o/r", 13), r("o/r", 12), r("o/r", 11)]
        );
        assert!(body_stack("No stack here.\n* #3", "o/r").len() < 2);
        assert!(body_stack("Plain body #4 and #5", "o/r").is_empty());
    }
}
