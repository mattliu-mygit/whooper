//! The gh calls Whooper makes, with the user's own GitHub login.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::fsx::Result;
use eevee_os::spawn::Spawn;

/// The head commit of repo's pull request pr now.
pub fn head(repo: &str, pr: &str) -> Result<String> {
    let path = format!("repos/{repo}/pulls/{pr}");
    let out = Command::new("gh")
        .args(["api", &path, "--jq", ".head.sha"])
        .output_locked()?;
    if !out.status.success() {
        // gh's own words, such as an HTTP 401, which a batch of reruns reports per run.
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let code = out.status.code().unwrap_or(1);
        return Err(crate::fsx::Exit::new(
            code,
            if said.is_empty() {
                format!("gh api {path} failed with exit {code}")
            } else {
                said
            },
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Where whooper submit --with-fixes pushes to repo's pull request pr, read now: {sha, branch, repo,
/// maintainer_can_modify, base, author}, its head commit and branch, the repository that holds the
/// branch (null when GitHub no longer has it, as for a deleted fork), whether the author lets
/// maintainers push to a fork's branch, the base branch, and the author's login, which submit checks
/// an approval against before it pushes; or gh's words when the read fails.
pub fn pr_push_target(repo: &str, pr: &str) -> Result<Value> {
    let path = format!("repos/{repo}/pulls/{pr}");
    let jq = "{sha: .head.sha, branch: .head.ref, repo: .head.repo.full_name, maintainer_can_modify: .maintainer_can_modify, base: .base.ref, author: .user.login}";
    send(&["api", &path, "--jq", jq], None)
        .map_err(|said| crate::fsx::Exit::new(1, said.trim().to_string()))
}

/// Whether the rules GitHub applies to repo's branch require approval of the most recent push by
/// someone other than its pusher (a ruleset's pull_request rule with require_last_push_approval), so
/// an approval from the user who pushed last does not count; None when gh could not read the rules.
/// Branch protection set the classic way is not among them, and reading it needs admin rights, so
/// that requirement goes unseen. The first 100 rules only, more than a branch has in practice.
pub fn last_push_approval(repo: &str, branch: &str) -> Option<bool> {
    let path = format!("repos/{repo}/rules/branches/{branch}?per_page=100");
    let jq =
        r#"any(.[]; .type == "pull_request" and .parameters.require_last_push_approval == true)"#;
    send(&["api", &path, "--jq", jq], None).ok()?.as_bool()
}

/// Whether GitHub has the user or team that path names, `users/<login>` or
/// `orgs/<org>/teams/<slug>`, read with one GET. GitHub answers 404 when there is none, Ok(false).
/// Any other failure is Err with gh's words, and so is a team's 404 when the login's token lacks
/// the read:org scope, since GitHub hides an org's teams from such a token.
pub fn exists(path: &str) -> std::result::Result<bool, String> {
    let out = Command::new("gh")
        .args(["api", "-i", path])
        .stdin(Stdio::null())
        .output_locked()
        .map_err(|e| format!("cannot run gh: {e}"))?;
    if out.status.success() {
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !said.contains("(HTTP 404)") {
        let code = out.status.code().unwrap_or(1);
        return Err(match said.lines().next() {
            Some(line) => line.to_string(),
            None => format!("gh api {path} failed with exit {code}"),
        });
    }
    // -i prints the response's headers first. A classic token names its scopes there; a fine-grained
    // token sends no such header, and GitHub's 404 then means what it says.
    let headers = String::from_utf8_lossy(&out.stdout);
    let scopes = headers
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.eq_ignore_ascii_case("x-oauth-scopes")
                .then(|| value.to_string())
        });
    if path.starts_with("orgs/")
        && let Some(scopes) = scopes
        && !scopes
            .split(',')
            .any(|s| matches!(s.trim(), "read:org" | "write:org" | "admin:org"))
    {
        return Err(
            "the gh login's token lacks the read:org scope, so GitHub hides teams from it".into(),
        );
    }
    Ok(false)
}

/// Posts request as a review of repo's pull request pr, and returns GitHub's response, or gh's error
/// output and output when it fails.
pub fn post_review(repo: &str, pr: &str, request: &Value) -> std::result::Result<Value, String> {
    post(&format!("repos/{repo}/pulls/{pr}/reviews"), request)
}

/// Creates request, without its event, as a pending review of repo's pull request pr, which only the
/// user sees until it is submitted or deleted, so GitHub checks its comments and message without
/// posting them; GitHub's response, whose id names the review, or why it failed, as post says. GitHub
/// keeps one pending review per user and PR, so it refuses while the user has one open.
pub fn create_pending_review(
    repo: &str,
    pr: &str,
    request: &Value,
) -> std::result::Result<Value, String> {
    let mut draft = request.clone();
    if let Some(d) = draft.as_object_mut() {
        d.remove("event");
    }
    post(&format!("repos/{repo}/pulls/{pr}/reviews"), &draft)
}

/// Deletes pending review review_id of repo's pull request pr; GitHub's response, or why it failed, as
/// post says.
pub fn delete_pending_review(
    repo: &str,
    pr: &str,
    review_id: i64,
) -> std::result::Result<Value, String> {
    let endpoint = format!("repos/{repo}/pulls/{pr}/reviews/{review_id}");
    send(&["api", "--method", "DELETE", &endpoint], None)
}

/// Posts body as a reply in the thread of review comment comment_id of repo's pull request pr, with
/// GitHub's replies endpoint, and returns GitHub's response, or gh's error output and output when it
/// fails.
pub fn post_reply(
    repo: &str,
    pr: &str,
    comment_id: i64,
    body: &str,
) -> std::result::Result<Value, String> {
    post(
        &format!("repos/{repo}/pulls/{pr}/comments/{comment_id}/replies"),
        &serde_json::json!({"body": body}),
    )
}

/// Resolves the review thread whose GraphQL node ID is thread, with GitHub's resolveReviewThread
/// mutation; Ok once GitHub says it is resolved, or gh's error output and output when it fails.
pub fn resolve_thread(thread: &str) -> std::result::Result<(), String> {
    let query = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { thread { isResolved } } }";
    let answer = send(
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("id={thread}"),
        ],
        None,
    )?;
    match answer["data"]["resolveReviewThread"]["thread"]["isResolved"] == true {
        true => Ok(()),
        false => Err(format!("GitHub answered {answer}")),
    }
}

/// Posts body as a comment in the conversation of repo's PR pr, as a reply to a review's message,
/// which has no thread; GitHub's response, or why it failed, as post says.
pub fn post_issue_comment(repo: &str, pr: &str, body: &str) -> std::result::Result<Value, String> {
    post(
        &format!("repos/{repo}/issues/{pr}/comments"),
        &serde_json::json!({"body": body}),
    )
}

/// Reads review review_id of repo's pull request pr from GitHub now: GitHub's review, with its body
/// and state, or gh's error output and output when it fails, which says (HTTP 404) when GitHub has
/// no such review.
pub fn review(repo: &str, pr: &str, review_id: i64) -> std::result::Result<Value, String> {
    send(
        &[
            "api",
            &format!("repos/{repo}/pulls/{pr}/reviews/{review_id}"),
        ],
        None,
    )
}

/// Replaces the message of submitted review review_id of repo's pull request pr with body, with
/// GitHub's update-a-review endpoint; GitHub's response, or why it failed, as post says.
pub fn update_review_body(
    repo: &str,
    pr: &str,
    review_id: i64,
    body: &str,
) -> std::result::Result<Value, String> {
    let endpoint = format!("repos/{repo}/pulls/{pr}/reviews/{review_id}");
    send(
        &["api", "--method", "PUT", &endpoint],
        Some(&serde_json::json!({"body": body})),
    )
}

/// Dismisses review review_id of repo's pull request pr with message, which GitHub requires, with
/// GitHub's dismiss-a-review endpoint; GitHub's response, or why it failed, as post says. On a
/// protected branch GitHub lets only admins and the people the branch's rules name dismiss a review,
/// and refuses anyone else (HTTP 403 or 422).
pub fn dismiss_review(
    repo: &str,
    pr: &str,
    review_id: i64,
    message: &str,
) -> std::result::Result<Value, String> {
    let endpoint = format!("repos/{repo}/pulls/{pr}/reviews/{review_id}/dismissals");
    send(
        &["api", "--method", "PUT", &endpoint],
        Some(&serde_json::json!({"message": message, "event": "DISMISS"})),
    )
}

/// POSTs input to GitHub's REST endpoint with gh api, and returns GitHub's response, or gh's error
/// output and output when it fails.
fn post(endpoint: &str, input: &Value) -> std::result::Result<Value, String> {
    send(&["api", "--method", "POST", endpoint], Some(input))
}

/// Runs gh with args, and with --input of a file holding input when there is one, and returns the JSON
/// it printed, or gh's error output and output when it fails.
fn send(args: &[&str], input: Option<&Value>) -> std::result::Result<Value, String> {
    let mut command = Command::new("gh");
    command.args(args);
    // The file lives until gh ends.
    let mut file = None;
    if let Some(input) = input {
        let mut f = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        f.write_all(serde_json::to_string_pretty(input).unwrap().as_bytes())
            .map_err(|e| e.to_string())?;
        command.arg("--input").arg(f.path());
        file = Some(f);
    }
    let out = command
        .stdin(Stdio::null())
        .output_locked()
        .map_err(|e| e.to_string())?;
    drop(file);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    if !out.status.success() {
        return Err(format!("{stderr}{stdout}"));
    }
    serde_json::from_str(&stdout).map_err(|_| format!("{stderr}{stdout}"))
}

/// How many URLs one query of pull_requests asks about. GitHub refuses a query that could return more
/// than 500,000 nodes, and queries/pr.graphql's lists of 100 reviews and 100 threads of 100 comments
/// come to about 10,400 a pull request, so 25 come to about 260,000.
const PRS_A_QUERY: usize = 25;

/// What GitHub said about one URL pull_requests asked about: the pull request, with the fields
/// queries/pr.graphql reads; None when the URL names no pull request; or why the lookup failed.
pub type Lookup = std::result::Result<Option<Value>, String>;

/// Each URL's pull request (Lookup), in the order of urls, read PRS_A_QUERY URLs to a gh call, each
/// URL as one aliased resource of the query, so a round's fetch of 20 PRs starts gh once rather than
/// 20 times. A lookup that failed in a query that answered fails alone, as gh's answer says it did;
/// a query gh could not run, or that GitHub refused whole, fails each of its URLs with gh's words.
pub fn pull_requests(urls: &[&str]) -> Result<Vec<Lookup>> {
    let fields = std::fs::read_to_string(crate::config::root().join("queries").join("pr.graphql"))?;
    let mut found = Vec::with_capacity(urls.len());
    for chunk in urls.chunks(PRS_A_QUERY) {
        let mut query = String::from("query(");
        query.push_str(
            &(0..chunk.len())
                .map(|i| format!("$u{i}: URI!"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        query.push_str(") {\n");
        for i in 0..chunk.len() {
            query.push_str(&format!(
                "  p{i}: resource(url: $u{i}) {{ ...PullRequestFields }}\n"
            ));
        }
        query.push_str("}\n");
        query.push_str(&fields);
        let mut command = Command::new("gh");
        command.args(["api", "graphql", "-f", &format!("query={query}")]);
        for (i, url) in chunk.iter().enumerate() {
            command.args(["-f", &format!("u{i}={url}")]);
        }
        let out = command.stdin(Stdio::null()).output_locked()?;
        crate::proc::check()?;
        // gh prints GitHub's answer even when it exits 1 for an error inside it, such as one lookup.
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        let Some(data) = answer.get("data").and_then(Value::as_object) else {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let why = if said.is_empty() {
                format!(
                    "gh api graphql failed with exit {}",
                    out.status.code().unwrap_or(1)
                )
            } else {
                said
            };
            found.extend(chunk.iter().map(|_| Err(why.clone())));
            continue;
        };
        for i in 0..chunk.len() {
            let alias = format!("p{i}");
            let error = answer["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|e| e["path"][0] == alias.as_str());
            found.push(match error {
                Some(e) => Err(e["message"]
                    .as_str()
                    .unwrap_or("GitHub failed the lookup")
                    .to_string()),
                None => Ok(data
                    .get(&alias)
                    .filter(|pr| pr.get("url").is_some_and(|u| !u.is_null()))
                    .cloned()),
            });
        }
    }
    Ok(found)
}
