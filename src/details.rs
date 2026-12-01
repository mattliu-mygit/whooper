//! A review's PR details, which the review page's PR tab shows: the PR's description, labels, base
//! and head branches, reviewers and requested reviewers, and the CI checks on its head commit, saved
//! as pr-details.json in the run folder, with the description as GitHub draws it in description/. whooper review saves them as it fetches the PR's
//! conversation, whooper sync again for each newest review in the reads it already makes, and
//! whooper details <run-id> when the page's Refresh asks. Each reads GitHub with the user's gh login
//! and posts nothing.
//!
//!   whooper details <run-id>

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::description::Images;
use crate::fsx::{self, Result, read_object, str_of};

/// The file in a run folder that holds the PR's details.
pub const FILE: &str = "pr-details.json";

/// The fields of a GraphQL pullRequest that details_of reads, which whooper sync asks for beside its
/// own. Each list is one page: a PR with more than 100 checks has a count of them but only the first
/// 100, and the page links the rest on GitHub.
pub const FIELDS: &str = "body bodyHTML labels(first: 50) { nodes { name } } baseRefName headRefName reviewRequests(first: 50) { nodes { requestedReviewer { __typename ... on User { login } ... on Bot { login } ... on Mannequin { login } ... on Team { combinedSlug } } } } latestReviews(first: 50) { nodes { author { login } state } } checksAt: commits(last: 1) { nodes { commit { oid statusCheckRollup { state contexts(first: 100) { totalCount nodes { __typename ... on CheckRun { name status conclusion detailsUrl title summary checkSuite { workflowRun { workflow { name } } } } ... on StatusContext { context state targetUrl description } } } } } } }";

/// A gh call that takes longer is stopped, so a hung network never holds a review or the page's
/// Refresh for long.
const GH_SECONDS: u64 = 60;

/// The longest summary a failed check keeps, in characters; GitHub allows 65,535.
const SUMMARY_CHARS: usize = 2000;

/// A check run's state in the page's words, from its conclusion once it completed, as GitHub names
/// conclusions in capitals: pending until then.
fn run_state(conclusion: Option<&str>) -> &'static str {
    match conclusion {
        Some("SUCCESS") => "passed",
        Some("SKIPPED" | "NEUTRAL" | "STALE") => "skipped",
        Some(_) => "failed",
        None => "pending",
    }
}

/// A commit status's state in the page's words; EXPECTED and PENDING are pending.
fn status_state(state: Option<&str>) -> &'static str {
    match state {
        Some("SUCCESS") => "passed",
        Some("ERROR" | "FAILURE") => "failed",
        _ => "pending",
    }
}

/// One check of a statusCheckRollup's contexts, a check run or a commit status, as the page lists it.
fn check_of(node: &Value) -> Value {
    let text = |key: &str| node[key].as_str().map(str::trim).filter(|t| !t.is_empty());
    if node["__typename"] == "StatusContext" {
        let state = status_state(text("state"));
        return json!({
            "name": text("context"), "workflow": null, "state": state, "url": text("targetUrl"),
            "summary": if state == "failed" { json!(text("description")) } else { Value::Null },
        });
    }
    let conclusion = text("conclusion");
    let completed = text("status") == Some("COMPLETED");
    let state = run_state(conclusion.filter(|_| completed));
    // A failed run says how it failed when that is not a plain failure, such as cancelled or timed out.
    let how = conclusion
        .filter(|c| *c != "FAILURE")
        .map(|c| c.to_lowercase().replace('_', " "));
    let summary: Vec<String> = [
        how,
        text("title").map(String::from),
        text("summary").map(String::from),
    ]
    .into_iter()
    .flatten()
    .collect();
    let summary = summary.join("\n");
    json!({
        "name": text("name"),
        "workflow": node["checkSuite"]["workflowRun"]["workflow"]["name"].as_str(),
        "state": state,
        "url": text("detailsUrl"),
        "summary": if state == "failed" && !summary.is_empty() {
            json!(summary.chars().take(SUMMARY_CHARS).collect::<String>())
        } else {
            Value::Null
        },
    })
}

/// The details a GraphQL pullRequest with FIELDS gives, as pr-details.json holds them, read now.
pub fn details_of(pr: &Value) -> Value {
    let nodes = |list: &Value| list["nodes"].as_array().cloned().unwrap_or_default();
    let names = |list: &Value, key: &str| -> Vec<Value> {
        nodes(list)
            .iter()
            .filter_map(|n| n[key].as_str().map(|s| json!(s)))
            .collect()
    };
    let requested: Vec<Value> = nodes(&pr["reviewRequests"])
        .iter()
        .filter_map(|n| {
            let who = &n["requestedReviewer"];
            who["login"]
                .as_str()
                .or(who["combinedSlug"].as_str())
                .map(|s| json!(s))
        })
        .collect();
    // The user's own review in progress is no review yet.
    let reviewers: Vec<Value> = nodes(&pr["latestReviews"])
        .iter()
        .filter(|n| n["state"] != "PENDING")
        .map(|n| {
            json!({
                "login": n["author"]["login"].as_str().unwrap_or("ghost"),
                "state": n["state"].as_str().unwrap_or_default().to_lowercase(),
            })
        })
        .collect();
    let commit = &pr["checksAt"]["nodes"][0]["commit"];
    let rollup = &commit["statusCheckRollup"];
    let checks: Vec<Value> = nodes(&rollup["contexts"]).iter().map(check_of).collect();
    json!({
        "fetched_at": fsx::iso(&fsx::now()),
        "head_sha": commit["oid"],
        "body": pr["body"],
        "body_html": pr["bodyHTML"],
        "labels": names(&pr["labels"], "name"),
        "base_ref": pr["baseRefName"],
        "head_ref": pr["headRefName"],
        "reviewers": reviewers,
        "requested_reviewers": requested,
        "checks": {
            "state": rollup["state"].as_str().map(str::to_lowercase),
            "total": rollup["contexts"]["totalCount"].as_u64().unwrap_or(checks.len() as u64),
            "items": checks,
        },
    })
}

/// Saves details in the run folder: the description GitHub drew, body_html, with its images, as
/// src/description.rs saves it, and the rest as pr-details.json, which details then holds.
pub fn save(run: &Path, details: &mut Value, images: Images) -> Result<()> {
    let html = details
        .as_object_mut()
        .and_then(|d| d.remove("body_html"))
        .unwrap_or(Value::Null);
    fsx::write_file(&run.join(FILE), &(fsx::pretty(details) + "\n"), false)?;
    crate::description::save(
        run,
        &details["body"],
        html.as_str().unwrap_or_default(),
        images,
    )
}

/// The details of repo's PR number pr, read now with one GraphQL read, or why the read failed.
pub fn fetch(repo: &str, pr: i64) -> Result<std::result::Result<Value, String>> {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let query = format!(
        "query {{ p0: repository(owner: {}, name: {}) {{ pullRequest(number: {pr}) {{ {FIELDS} }} }} }}",
        json!(owner),
        json!(name),
    );
    let captured = crate::proc::run_captured(
        Command::new("gh").args(["api", "graphql", "-f", &format!("query={query}")]),
        Some(Duration::from_secs(GH_SECONDS)),
    )?;
    crate::proc::check()?;
    let answer = serde_json::from_str::<Value>(captured.out.trim()).unwrap_or(Value::Null);
    let pr_found = &answer["data"]["p0"]["pullRequest"];
    if pr_found.is_object() {
        return Ok(Ok(details_of(pr_found)));
    }
    let said: Vec<&str> = answer["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["message"].as_str())
        .collect();
    Ok(Err(match captured.code {
        None => format!("gh api graphql took longer than {GH_SECONDS} seconds"),
        _ if !said.is_empty() => said.join("; "),
        _ if !captured.err.trim().is_empty() => captured
            .err
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .to_string(),
        _ => "GitHub returned no such pull request".into(),
    }))
}

/// whooper details <run-id>: reads the details of the run's PR now, saves them in the run folder, and
/// prints them; fails, keeping the details saved before, when the read fails.
pub fn command(state: &Path, run_id: &str) -> Result<()> {
    let run = crate::status::run_dir(state, run_id, "whooper-details")?;
    let item = read_object(&run.join("run.json")).unwrap_or_default();
    let Some(repo) = str_of(&item, "repo") else {
        crate::fail!(
            "whooper-details: run {run_id} names no repo, as it stopped before it wrote run.json"
        );
    };
    let pr = item
        .get("pr")
        .and_then(Value::as_i64)
        .or_else(|| crate::status::parse_run_id(run_id).map(|(_, pr)| pr))
        .unwrap_or_default();
    match fetch(repo, pr)? {
        Ok(mut details) => {
            save(&run, &mut details, Images::Download)?;
            println!("{}", fsx::pretty(&details));
            Ok(())
        }
        Err(why) => crate::fail!("whooper-details: couldn't read {repo}#{pr}: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_runs_state_follows_its_conclusion_once_it_completes() {
        let run = |status: &str, conclusion: Value| {
            check_of(
                &json!({"__typename": "CheckRun", "name": "test", "status": status,
                "conclusion": conclusion, "title": "2 tests failed", "summary": "TestRetry"}),
            )
        };
        assert_eq!(run("COMPLETED", json!("SUCCESS"))["state"], "passed");
        assert_eq!(run("COMPLETED", json!("SKIPPED"))["state"], "skipped");
        assert_eq!(run("IN_PROGRESS", Value::Null)["state"], "pending");
        let failed = run("COMPLETED", json!("FAILURE"));
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["summary"], "2 tests failed\nTestRetry");
        let timed_out = run("COMPLETED", json!("TIMED_OUT"));
        assert_eq!(timed_out["state"], "failed");
        assert_eq!(timed_out["summary"], "timed out\n2 tests failed\nTestRetry");
        assert_eq!(run("COMPLETED", json!("SUCCESS"))["summary"], Value::Null);
    }

    #[test]
    fn a_commit_status_says_its_description_only_when_it_failed() {
        let status = |state: &str| {
            check_of(
                &json!({"__typename": "StatusContext", "context": "ci/build", "state": state,
                "targetUrl": "https://ci.example/1", "description": "Build broke"}),
            )
        };
        assert_eq!(status("ERROR")["state"], "failed");
        assert_eq!(status("ERROR")["summary"], "Build broke");
        assert_eq!(status("PENDING")["state"], "pending");
        assert_eq!(status("SUCCESS")["state"], "passed");
        assert_eq!(status("SUCCESS")["summary"], Value::Null);
    }
}
