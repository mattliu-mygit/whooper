//! Black-box tests of a review's PR details (src/details.rs): wooper details <run-id> reads them with
//! one GraphQL read, saves pr-details.json in the run folder, and prints it; wooper show gives them
//! to the page with the description; a review saves them as it starts. gh is a fake that saves each
//! call's arguments in calls and answers a details read with reply.json and the exit code in code.

use std::fs;
use std::path::PathBuf;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010000Z-12";
const REPO: &str = "example-org/example-repo";

/// The fake gh: a details read, the one query that asks for checksAt, gets reply.json, printed as it
/// is, and exits with code; anything else fails as an unexpected call.
const GH: &str = r#"dir="${0%/*}"
printf '%s\n' "$*" >> "$dir/calls"
for a in "$@"; do case "$a" in query=*checksAt*)
  cat "$dir/reply.json"; exit "$(cat "$dir/code" 2>/dev/null || echo 0)" ;;
esac; done
echo "fake gh: unexpected call: gh $*" >&2; exit 1"#;

/// GitHub's answer for PR 12 with a failed, a pending, a passed, and a skipped check, two labels, a
/// review that approved, a requested team, and the body in Markdown.
fn answer() -> Value {
    json!({"data": {"p0": {"pullRequest": {
        "body": "## Why\n\nRetries **failed** uploads.",
        "labels": {"nodes": [{"name": "backend"}, {"name": "needs-qa"}]},
        "baseRefName": "main",
        "headRefName": "sam/retry",
        "reviewRequests": {"nodes": [{"requestedReviewer": {"__typename": "Team", "combinedSlug": "example-org/storage"}}]},
        "latestReviews": {"nodes": [{"author": {"login": "ana"}, "state": "APPROVED", "commit": {"oid": "b".repeat(40)}}, {"author": {"login": "sam-example"}, "state": "PENDING"}]},
        "checksAt": {"nodes": [{"commit": {"oid": "c".repeat(40), "statusCheckRollup": {"state": "FAILURE", "contexts": {"totalCount": 4, "nodes": [
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
             "detailsUrl": "https://github.com/example-org/example-repo/actions/runs/1", "title": "1 test failed",
             "summary": "TestRetryBackoff: want 5 attempts, got 3", "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}},
            {"__typename": "CheckRun", "name": "lint", "status": "IN_PROGRESS", "conclusion": null,
             "detailsUrl": "https://github.com/example-org/example-repo/actions/runs/2", "title": null, "summary": null,
             "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}},
            {"__typename": "StatusContext", "context": "ci/build", "state": "SUCCESS", "targetUrl": "https://ci.example/3", "description": "Built"},
            {"__typename": "CheckRun", "name": "deploy-preview", "status": "COMPLETED", "conclusion": "SKIPPED",
             "detailsUrl": null, "title": null, "summary": null, "checkSuite": null}
        ]}}}}]}
    }}}})
}

struct Details {
    w: Wooper,
    run: PathBuf,
}

impl Details {
    fn new() -> Details {
        let w = Wooper::new();
        let run = w.finished_run(RUN_ID, REPO, 12, findings(vec![], "look_first"));
        w.fake("gh", GH);
        Details { w, run }
    }

    fn reply(&self, out: &str, code: i32) {
        fs::write(self.w.fakes.join("reply.json"), out).unwrap();
        fs::write(self.w.fakes.join("code"), code.to_string()).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.w.fakes.join("calls")).unwrap_or_default()
    }

    fn show(&self) -> Value {
        serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap()
    }
}

#[test]
fn details_reads_the_pr_once_saves_its_details_in_the_run_folder_and_show_gives_them_to_the_page() {
    let d = Details::new();
    d.reply(&answer().to_string(), 0);
    let printed: Value = serde_json::from_str(&d.w.ok(&["details", RUN_ID])).unwrap();

    // One read-only GraphQL read of the run's PR.
    let calls = d.calls();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.starts_with("api graphql -f query=query { p0: repository(owner: \"example-org\", name: \"example-repo\") { pullRequest(number: 12) {"), "{calls}");
    assert!(!calls.contains("mutation"), "{calls}");

    let saved = read_json(&d.run.join("pr-details.json"));
    assert_eq!(saved, printed);
    assert_eq!(saved["labels"], json!(["backend", "needs-qa"]));
    assert_eq!(saved["base_ref"], "main");
    assert_eq!(saved["head_ref"], "sam/retry");
    assert_eq!(saved["head_sha"], "c".repeat(40));
    // The user's own pending review is no review yet; each review names the head it read.
    assert_eq!(
        saved["reviewers"],
        json!([{"login": "ana", "state": "approved", "commit": "b".repeat(40)}])
    );
    assert_eq!(saved["requested_reviewers"], json!(["example-org/storage"]));
    assert_eq!(saved["checks"]["state"], "failure");
    assert_eq!(saved["checks"]["total"], 4);
    assert_eq!(
        saved["checks"]["items"],
        json!([
            {"name": "test", "workflow": "CI", "state": "failed", "url": "https://github.com/example-org/example-repo/actions/runs/1",
             "summary": "1 test failed\nTestRetryBackoff: want 5 attempts, got 3"},
            {"name": "lint", "workflow": "CI", "state": "pending", "url": "https://github.com/example-org/example-repo/actions/runs/2", "summary": null},
            {"name": "ci/build", "workflow": null, "state": "passed", "url": "https://ci.example/3", "summary": null},
            {"name": "deploy-preview", "workflow": null, "state": "skipped", "url": null, "summary": null}
        ])
    );
    assert!(saved["fetched_at"].is_string());

    // show gives the page the body as the description, once, and the rest as pr_details.
    let shown = d.show();
    assert_eq!(
        shown["description"],
        "## Why\n\nRetries **failed** uploads."
    );
    assert_eq!(shown["pr_details"]["labels"], saved["labels"]);
    assert!(shown["pr_details"].get("body").is_none());
}

#[test]
fn show_takes_the_description_from_github_json_before_any_details_read() {
    let d = Details::new();
    let shown = d.show();
    assert_eq!(shown["description"], Value::Null);
    assert_eq!(shown["pr_details"], Value::Null);
    fs::write(
        d.run.join("github.json"),
        json!({"pr": {"title": "Retry uploads", "author": "sam", "body": "As the review read it."}}).to_string(),
    )
    .unwrap();
    assert_eq!(d.show()["description"], "As the review read it.");
}

#[test]
fn a_failed_read_says_why_and_keeps_the_details_saved_before() {
    let d = Details::new();
    d.reply(&answer().to_string(), 0);
    d.w.ok(&["details", RUN_ID]);
    let before = fs::read_to_string(d.run.join("pr-details.json")).unwrap();

    d.reply(
        &json!({"data": {"p0": null}, "errors": [{"path": ["p0"], "message": "Could not resolve to a PullRequest with the number of 12."}]}).to_string(),
        1,
    );
    let out = d.w.run(&["details", RUN_ID]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        "wooper-details: couldn't read example-org/example-repo#12: Could not resolve to a PullRequest with the number of 12."
    );
    assert_eq!(
        fs::read_to_string(d.run.join("pr-details.json")).unwrap(),
        before
    );

    // A run ID that names no run folder reads nothing.
    let out = d.w.run(&["details", "../x"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(d.calls().lines().count(), 2);
}

/// A review of local work has no PR, so details reads nothing from GitHub rather than asking for
/// PR 0, as the page's read of a local review's missing details once did.
#[test]
fn details_of_local_work_reads_no_pr() {
    let d = Details::new();
    let local = "20310727T010246Z-local";
    let run = d.w.state.join("runs").join(local);
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("run.json"),
        json!({"repo": REPO, "kind": "local", "run_id": local, "local": {"path": "/home/user/work", "branch": "main"}}).to_string(),
    )
    .unwrap();
    let out = d.w.run(&["details", local]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        format!("wooper-details: run {local} reviewed local work, which has no PR to read")
    );
    assert_eq!(d.calls(), "");
}

#[test]
fn a_review_saves_the_prs_details_as_it_starts_and_goes_on_when_the_read_fails() {
    let w = Wooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    w.fake_claude("");
    w.fake("gh", GH);
    fs::write(w.fakes.join("reply.json"), answer().to_string()).unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(
        read_json(&run.join("pr-details.json"))["labels"],
        json!(["backend", "needs-qa"])
    );
    let calls = fs::read_to_string(w.fakes.join("calls")).unwrap();
    assert!(calls.contains("pullRequest(number: 12)"), "{calls}");

    // With the read failing, the review still ends, with no details and why on its error output.
    fs::write(w.fakes.join("code"), "1").unwrap();
    fs::write(w.fakes.join("reply.json"), "").unwrap();
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert!(!run.join("pr-details.json").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("couldn't read the PR's details for the page"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A private attachment's address as bodyHTML gives it, signed for a few minutes, with & as &amp;.
fn attachment(name: &str) -> String {
    format!("https://private-user-images.githubusercontent.com/1/2-{name}.png?jwt=signed&amp;x=1")
}

#[test]
fn details_saves_the_description_github_drew_with_each_image_downloaded_for_the_page() {
    let d = Details::new();
    d.w.fake("curl", FAKE_CURL);
    // A screenshot in a link to itself, a badge, an attachment that is no image, one GitHub lost, one
    // past the size cap, an image not on GitHub, the screenshot again, and 17 more screenshots, so 22
    // of GitHub's images for the 20 Wooper saves.
    let shot = attachment("shot");
    let mut html = format!(
        r#"<p dir="auto">Before:</p><a target="_blank" rel="noopener noreferrer" href="{shot}"><img alt="a > b" src="{shot}" style="max-width: 100%;"></a>
<img src="https://camo.githubusercontent.com/badge" data-canonical-src="https://img.shields.io/badge/ci-passing-green">
<img src="{}"><img src="{}"><img src="{}"><img src="https://example.com/x.png"><img src="{shot}">"#,
        attachment("not-image"),
        attachment("missing"),
        attachment("huge")
    );
    for i in 0..17 {
        html.push_str(&format!(
            r#"<img src="{}">"#,
            attachment(&format!("more{i}"))
        ));
    }
    let mut reply = answer();
    reply["data"]["p0"]["pullRequest"]["bodyHTML"] = json!(html);
    d.reply(&reply.to_string(), 0);
    let printed: Value = serde_json::from_str(&d.w.ok(&["details", RUN_ID])).unwrap();
    assert!(printed.get("body_html").is_none());
    assert!(
        read_json(&d.run.join("pr-details.json"))
            .get("body_html")
            .is_none()
    );
    assert!(d.calls().contains("bodyHTML"), "{}", d.calls());

    // One curl for every download, which reads no ~/.curlrc, takes [ and { as themselves, and follows
    // no address but https, with each address as text.
    let curl = fs::read_to_string(d.w.fakes.join("curl-calls")).unwrap();
    assert_eq!(curl.matches("-q -g ").count(), 1, "{curl}");
    assert!(curl.starts_with("-q -g "), "{curl}");
    assert!(
        curl.contains("--proto =https --proto-redir =https"),
        "{curl}"
    );
    assert!(curl.contains("--max-filesize 5242880"), "{curl}");
    assert!(curl.contains("2-shot.png?jwt=signed&x=1"), "{curl}");
    assert!(!curl.contains("example.com"), "{curl}");
    assert!(!curl.contains("more15"), "{curl}");

    let saved = read_json(&d.run.join("description/description.json"));
    assert_eq!(saved["body"], "## Why\n\nRetries **failed** uploads.");
    let images = saved["images"].as_array().unwrap();
    assert_eq!(images.len(), 23);
    assert_eq!(images[0], json!({"type": "image/png"}));
    assert_eq!(images[1], json!({"type": "image/svg+xml"}));
    assert_eq!(
        images[2],
        json!({"error": "it is not an image (text/html)"})
    );
    assert_eq!(images[3], json!({"error": "GitHub answered HTTP 404"}));
    assert_eq!(images[4], json!({"error": "it is larger than 5 MB"}));
    assert_eq!(images[5], json!({"error": "it is not on GitHub"}));
    assert_eq!(images[20], json!({"type": "image/png"}));
    for late in &images[21..] {
        assert_eq!(
            late,
            &json!({"error": "Wooper saves at most 20 images of a description"})
        );
    }
    let files: Vec<String> = {
        let mut f: Vec<String> = fs::read_dir(d.run.join("description"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        f.sort();
        f
    };
    assert!(
        files.contains(&"1.png".into()) && files.contains(&"2.svg".into()),
        "{files:?}"
    );
    assert!(
        !files
            .iter()
            .any(|f| f.starts_with("3.") || f.starts_with("4.") || f.starts_with("5.")),
        "{files:?}"
    );
    assert_eq!(files.len(), 1 + 2 + 15, "{files:?}");
    assert!(!d.run.read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".description")
    }));

    // The saved HTML names each image, and the link around one, by its place; no signed address stays.
    let saved_html = saved["html"].as_str().unwrap();
    assert!(
        saved_html.contains(r#"href="wooper-image:0"><img alt="a > b" src="wooper-image:0""#),
        "{saved_html}"
    );
    assert!(saved_html.contains(r#"<img src="wooper-image:1" data-canonical-src="https://img.shields.io/badge/ci-passing-green">"#), "{saved_html}");
    assert!(
        saved_html.contains(r#"<img src="wooper-image:5">"#),
        "{saved_html}"
    );
    assert!(!saved_html.contains("jwt="), "{saved_html}");

    // show gives the page the HTML and what became of each image, and --image one saved image.
    let shown = d.show();
    assert_eq!(shown["description_html"], saved["html"]);
    assert_eq!(shown["description_images"], saved["images"]);
    let image: Value = serde_json::from_str(&d.w.ok(&["show", RUN_ID, "--image", "0"])).unwrap();
    assert_eq!(
        image["data_url"],
        "data:image/png;base64,UE5HOmh0dHBzOi8vcHJpdmF0ZS11c2VyLWltYWdlcy5naXRodWJ1c2VyY29udGVudC5jb20vMS8yLXNob3QucG5nP2p3dD1zaWduZWQmeD0x"
    );
    assert_eq!(
        image["path"],
        d.run.join("description/1.png").to_str().unwrap(),
        "the saved file, which the page asks Prompting Time to open in Preview"
    );
    let badge: Value = serde_json::from_str(&d.w.ok(&["show", RUN_ID, "--image", "1"])).unwrap();
    assert_eq!(badge["data_url"], "data:image/svg+xml;base64,PHN2Zy8+");
    for missing in ["2", "5", "99"] {
        let out = d.w.run(&["show", RUN_ID, "--image", missing]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim(),
            format!("wooper-show: the review's description has no saved image {missing}")
        );
    }

    // A description whose body changed since, as github.json's before any details read, gets no HTML.
    let mut details = read_json(&d.run.join("pr-details.json"));
    details["body"] = json!("Edited since.");
    fs::write(d.run.join("pr-details.json"), details.to_string()).unwrap();
    let shown = d.show();
    assert_eq!(shown["description"], "Edited since.");
    assert_eq!(shown["description_html"], Value::Null);
    assert_eq!(shown["description_images"], json!([]));
}

#[test]
fn an_image_download_that_fails_leaves_the_image_out_and_saves_the_rest() {
    let d = Details::new();
    // The fake curl from Wooper::new fails at once and says nothing.
    let mut reply = answer();
    reply["data"]["p0"]["pullRequest"]["bodyHTML"] =
        json!(format!(r#"<p>Look:</p><img src="{}">"#, attachment("shot")));
    d.reply(&reply.to_string(), 0);
    d.w.ok(&["details", RUN_ID]);
    let saved = read_json(&d.run.join("description/description.json"));
    assert_eq!(saved["images"], json!([{"error": "the download failed"}]));
    assert_eq!(saved["html"], r#"<p>Look:</p><img src="wooper-image:0">"#);
    assert_eq!(
        read_json(&d.run.join("pr-details.json"))["labels"],
        json!(["backend", "needs-qa"])
    );
    assert_eq!(d.show()["description_html"], saved["html"]);
}
