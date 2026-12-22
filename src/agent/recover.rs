//! Findings a review's agent finished without writing where Whooper reads them, its run directory's
//! findings.json, as one did on 2026-12-22 when it couldn't write that folder: it wrote them in a
//! folder of its own instead, such as `.whooper-run` in the head's checkout, or printed them as its
//! last message. A review's session (session.rs) takes them from there, saying so in the review's
//! log, and only when there are none asks the agent once more, in the same session, to write them
//! (follow_up). Findings it wrote that don't fit the schema, as ones a review on CoreWeave wrote
//! without a finding's kind, it is asked once, in the same session, to fix, with every place they
//! break it (problems, fix_up); the review fails only if they still don't fit. A run without a
//! session, run_once's, can't be asked, and its review fails as before, naming every place: Whooper
//! never drops a finding that doesn't fit, since that would hide what the review found.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

/// Whether run holds a findings.json that isn't empty, as the review's check of the agent's end
/// reads it.
pub(super) fn present(run: &Path) -> bool {
    fs::metadata(run.join("findings.json")).is_ok_and(|m| m.len() > 0)
}

/// Whether value is findings that fit the schema, as the review checks them.
fn fits(value: &Value) -> bool {
    value.is_object()
        && crate::status::findings_schema()
            .is_ok_and(|schema| crate::status::check_findings(value, &schema, "the value").is_ok())
}

/// The findings in text, an agent's last message: the whole text, a fenced block of it, or what
/// runs from its first `{` to its last `}`, whichever first is JSON that fits the schema.
pub(super) fn from_message(text: &str) -> Option<Value> {
    let text = text.trim();
    let mut candidates = vec![text.to_string()];
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        // The fence's language, such as json, ends at its line.
        let body = after.split_once('\n').map_or("", |(_, body)| body);
        let Some(close) = body.find("```") else {
            break;
        };
        candidates.push(body[..close].to_string());
        rest = &body[close + 3..];
    }
    if let (Some(start), Some(end)) = (text.find('{'), text.rfind('}'))
        && start < end
    {
        candidates.push(text[start..=end].to_string());
    }
    candidates
        .iter()
        .filter_map(|c| serde_json::from_str::<Value>(c.trim()).ok())
        .find(fits)
}

/// A findings.json the agent wrote somewhere else on this Mac, a folder of run or `.whooper-run` of
/// the head's checkout, or that checkout itself, since the agent started at since, so never one the
/// PR committed, that fits the schema: where it is, and the findings. Never follows a link.
pub(super) fn stray(
    run: &Path,
    head: Option<&Path>,
    since: SystemTime,
) -> Option<(PathBuf, Value)> {
    let mut places = Vec::new();
    let folders_of = |dir: &Path| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path().join("findings.json"))
            .collect();
        found.sort();
        found
    };
    places.extend(folders_of(run));
    if let Some(head) = head {
        places.push(head.join(".whooper-run/findings.json"));
        places.extend(folders_of(&head.join(".whooper-run")));
        places.push(head.join("findings.json"));
    }
    places.into_iter().find_map(|at| {
        let meta = fs::symlink_metadata(&at).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.modified().ok()? < since {
            return None;
        }
        let value = crate::fsx::read_json(&at)?;
        fits(&value).then_some((at, value))
    })
}

/// Every place the findings.json text breaks the findings schema, in words that start with
/// findings.json, as the review checks it, or that it is not JSON: empty when it fits, and None when
/// the schema can't be read, so Whooper can't tell.
pub(super) fn problems(text: &str) -> Option<Vec<String>> {
    let value = match serde_json::from_str::<Value>(text) {
        Ok(value) => value,
        Err(e) => return Some(vec![format!("findings.json is not JSON: {e}")]),
    };
    let schema = crate::status::findings_schema().ok()?;
    Some(crate::status::findings_problems(
        &value,
        &schema,
        "findings.json",
    ))
}

/// The places problems names, without what the value there is, for the log of a review whose
/// findings come from a provider's sandbox other than through eevee's redaction.
pub(super) fn places(problems: &[String]) -> Vec<String> {
    problems
        .iter()
        .map(|p| {
            let place = p.split(' ').next().unwrap_or_default();
            place.trim_end_matches(':').to_string()
        })
        .collect()
}

/// The message that asks the agent, once, to fix the findings.json it wrote in the run directory
/// `at`, as the agent names it, which breaks the schema at each of problems.
pub(super) fn fix_up(at: &str, problems: &[String]) -> String {
    let list: String = problems.iter().map(|p| format!("\n- {p}")).collect();
    format!(
        "Your findings.json in {at} doesn't fit the findings schema the prompt names, so Whooper can't read your findings. Where it breaks the schema:{list}\n\nFix {at}/findings.json so it fits that schema, keeping every finding you meant to give, with the fields each one needs, then end your turn. Don't review again, and don't drop a finding to make the file fit."
    )
}

/// Writes value as run's findings.json.
pub(super) fn take(run: &Path, value: &Value) -> crate::fsx::Result<()> {
    fs::write(
        run.join("findings.json"),
        serde_json::to_string_pretty(value)?,
    )?;
    Ok(())
}

/// The message that asks the agent, once, to write the findings it finished without, at the run
/// directory `at` as the agent names it.
pub(super) fn follow_up(at: &str) -> String {
    format!(
        "Your review ended without writing findings.json in {at}, where Whooper reads your findings, so the review has none. Write your findings now to {at}/findings.json, as one JSON object that fits the findings schema the prompt names, and write log.md there if you haven't, then end your turn. Don't review again: write what you found. If you can't write that folder, give the findings JSON as your whole last message instead."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings() -> Value {
        serde_json::json!({"status": "reviewed", "skip_reason": "", "findings": [],
            "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}})
    }

    #[test]
    fn findings_come_from_a_last_message_whole_fenced_or_inside_prose() {
        let json = findings().to_string();
        assert_eq!(from_message(&json), Some(findings()));
        let fenced =
            format!("I couldn't write the run folder. Here they are:\n```json\n{json}\n```\nDone.");
        assert_eq!(from_message(&fenced), Some(findings()));
        let prose = format!("Findings: {json} (written nowhere else)");
        assert_eq!(from_message(&prose), Some(findings()));
        assert_eq!(from_message("No findings: I ran out of time."), None);
        // JSON that isn't findings isn't taken.
        assert_eq!(from_message("{\"status\": \"done\"}"), None);
    }

    #[test]
    fn problems_name_every_place_findings_break_the_schema_and_fix_up_lists_them() {
        assert_eq!(problems(&findings().to_string()), Some(vec![]));
        let mut broken = findings();
        broken["findings"] = serde_json::json!([
            {"id": "f1", "path": "a.go", "line": 3, "side": "RIGHT", "title": "t", "draft": "d"},
            {"id": "f2", "path": "b.go", "line": 0, "side": "RIGHT", "title": "t", "draft": "d", "kind": "bug"}
        ]);
        let found = problems(&broken.to_string()).unwrap();
        assert!(
            found.contains(&"findings.json.findings[0] lacks kind".to_string()),
            "{found:?}"
        );
        assert!(
            found.contains(&"findings.json.findings[1].line is below 1".to_string()),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|p| p.starts_with("findings.json.findings[1].kind is \"bug\"")),
            "{found:?}"
        );
        assert_eq!(found.len(), 3, "{found:?}");
        let mut at = places(&found);
        at.sort();
        assert_eq!(
            at,
            [
                "findings.json.findings[0]",
                "findings.json.findings[1].kind",
                "findings.json.findings[1].line"
            ]
        );
        assert!(!places(&found).iter().any(|p| p.contains("bug")));
        let not_json = problems("{\"status\": ").unwrap();
        assert_eq!(not_json.len(), 1);
        assert!(
            not_json[0].starts_with("findings.json is not JSON: "),
            "{not_json:?}"
        );
        let message = fix_up("/whooper/run", &found);
        assert!(
            message.contains("\n- findings.json.findings[0] lacks kind"),
            "{message}"
        );
        assert!(
            message.contains("Fix /whooper/run/findings.json"),
            "{message}"
        );
    }

    #[test]
    fn stray_findings_come_from_a_folder_of_the_run_or_the_heads_whooper_run_never_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (run, head) = (dir.path().join("run"), dir.path().join("head"));
        fs::create_dir_all(head.join(".whooper-run")).unwrap();
        // One the PR committed, there before the agent started, is never taken.
        fs::write(head.join("findings.json"), findings().to_string()).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(head.join("findings.json"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let since = SystemTime::now() - std::time::Duration::from_secs(30);
        let stray = |run: &Path, head: Option<&Path>| stray(run, head, since);
        fs::create_dir_all(run.join("tmp")).unwrap();
        assert!(stray(&run, Some(&head)).is_none());
        // Not findings: left where they are.
        fs::write(run.join("tmp/findings.json"), "{\"status\": 1}").unwrap();
        assert!(stray(&run, Some(&head)).is_none());
        let elsewhere = dir.path().join("elsewhere.json");
        fs::write(&elsewhere, findings().to_string()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, head.join(".whooper-run/findings.json")).unwrap();
        assert!(stray(&run, Some(&head)).is_none());
        fs::remove_file(head.join(".whooper-run/findings.json")).unwrap();
        fs::write(
            head.join(".whooper-run/findings.json"),
            findings().to_string(),
        )
        .unwrap();
        let (at, value) = stray(&run, Some(&head)).unwrap();
        assert_eq!(at, head.join(".whooper-run/findings.json"));
        assert_eq!(value, findings());
        assert!(!present(&run));
        take(&run, &value).unwrap();
        assert!(present(&run));
    }
}
