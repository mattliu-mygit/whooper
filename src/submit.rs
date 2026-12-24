//! The user's drafts for a review, and whooper-submit, the only command that writes to GitHub.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use prompting_time_plugin::confirm;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fail;
use crate::follow_up::{is_message, named};
use crate::fsx::{self, Exit, Object, Result, read_object, str_of};
use crate::push::Pushed;
use crate::status::{findings_schema, run_dir, running_runs};
use crate::{gh, work};

/// whooper-submit's exit codes for the refusals Prompting Time handles each its own way; a request that
/// changed after its confirmation exits with the contract's CHANGED_EXIT.
pub const NEW_COMMITS_EXIT: i32 = 10;
pub const NOT_SAFE_EXIT: i32 = 11;
pub const MENTIONS_EXIT: i32 = 12;
pub use prompting_time_plugin::confirm::CHANGED_EXIT;
pub const OUTSIDE_DIFF_EXIT: i32 = 14;
/// The file in the run folder that holds the review a submit's --print showed.
const REQUEST_FILE: &str = "submit-request.json";
/// Each comment whooper-submit posts from a finding, from an answer in an Ask conversation (added
/// with whooper draft add --from-chat), or from a place to look's suggested comment (--from-place), starts with this
/// line and a blank line: an AI wrote the comment, and the user read it and chose to post it, edited or
/// not. A comment the user wrote, added with whooper draft add and neither flag, posts without it.
const VETTED: &str = "AI comment (vetted)";
/// The message of an approval the user left without one, when it includes comments.
const PRE_APPROVAL: &str = "Pre-approving to unblock";
pub const DRAFT_USAGE: &str = "usage: whooper draft <run-id> [include <id> | leave-out <id> | include-fix <id> | leave-out-fix <id> | text <id> <text> | add <path> <LEFT|RIGHT> <line> <text> [--from-chat <chat-id> | --from-place <place-id>] | remove <id> | dismiss <place-id> | approve | comment | message <text>]";

/// The @-handles in text that GitHub may turn into mentions, such as @alice or the team
/// @example-org/reviewers. A handle preceded by a word character, a dot, an @, or a slash, as in an
/// email address or a path, is none, and so is one in code: an inline code span, such as
/// `@example-org/components`, or a fenced or indented code block, which GitHub never reads for mentions.
/// Whether the user or team exists, which decides whether GitHub notifies anyone, is for
/// handle_exists.
pub fn mentions(text: &str) -> Vec<String> {
    static HANDLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^\w.@/])(@[A-Za-z0-9][A-Za-z0-9-]*(?:/[A-Za-z0-9_-]+)?)").unwrap()
    });
    let prose = without_code_spans(&without_code_blocks(text));
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(m) = HANDLE.captures_at(&prose, at) {
        let handle = m.get(1).unwrap();
        found.push(handle.as_str().to_string());
        at = handle.end();
    }
    found
}

/// text with each line of a fenced or indented code block made empty, as CommonMark reads blocks. A
/// line indented 4 spaces under a list item is the item's text, not code, so after a list item no
/// indented line counts as code until an unindented line that is not an item follows a blank line.
/// Blockquotes and HTML blocks are read as prose, so a handle in them still counts: the safe side.
fn without_code_blocks(text: &str) -> String {
    static LIST_ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[-+*]|\d{1,9}[.)])(?:\s|$)").unwrap());
    let mut lines = Vec::new();
    // The open fence's character and length, if a fence is open.
    let mut fence: Option<(char, usize)> = None;
    let (mut after_blank, mut in_indented, mut in_list) = (true, false, false);
    for line in text.split('\n') {
        let indent = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum::<usize>();
        let rest = line.trim_start();
        let blank = rest.is_empty();
        if let Some((c, n)) = fence {
            if rest.trim_end().len() >= n && rest.trim_end().chars().all(|r| r == c) {
                fence = None;
            }
            lines.push("");
            continue;
        }
        if indent <= 3 || in_list {
            let c = rest.chars().next().unwrap_or(' ');
            let n = rest.chars().take_while(|r| *r == c).count();
            if (c == '`' || c == '~') && n >= 3 && !(c == '`' && rest[n..].contains('`')) {
                fence = Some((c, n));
                (after_blank, in_indented) = (false, false);
                lines.push("");
                continue;
            }
        }
        if !blank && indent >= 4 && !in_list && (after_blank || in_indented) {
            in_indented = true;
            lines.push("");
            continue;
        }
        if !blank {
            if LIST_ITEM.is_match(rest) {
                in_list = true;
            } else if indent == 0 && after_blank {
                in_list = false;
            }
            in_indented = false;
        }
        after_blank = blank;
        lines.push(line);
    }
    lines.join("\n")
}

/// text with each inline code span, such as `@example-org/components` or ``a ` b``, replaced by a space.
/// A run of n backticks opens a span that the next run of exactly n backticks in its paragraph
/// closes; without one the backticks are text, and so is an escaped backtick, \`.
fn without_code_spans(text: &str) -> String {
    let bytes = text.as_bytes();
    let run = |i: usize| bytes[i..].iter().take_while(|b| **b == b'`').count();
    let mut prose = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => i += 2,
            b'`' => {
                let n = run(i);
                let mut j = i + n;
                let mut close = None;
                while j < bytes.len() {
                    if bytes[j] == b'\n'
                        && text[j + 1..].split('\n').next().unwrap().trim().is_empty()
                    {
                        break;
                    }
                    if bytes[j] == b'`' {
                        let m = run(j);
                        if m == n {
                            close = Some(j + m);
                            break;
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                }
                match close {
                    Some(end) => {
                        prose.push_str(&text[copied..i]);
                        prose.push(' ');
                        (copied, i) = (end, end);
                    }
                    None => i += n,
                }
            }
            _ => i += 1,
        }
    }
    prose.push_str(&text[copied..]);
    prose
}

/// What gh read about a handle: whether its user or team exists, or why it could not tell.
type Known = std::result::Result<bool, String>;

/// Whether GitHub would notify anyone for handle, as gh reads it: a user for @login, a team of the
/// org for @org/slug; Err with why when gh could not tell.
fn lookup(handle: &str) -> Known {
    let name = handle.trim_start_matches('@');
    match name.split_once('/') {
        Some((org, team)) => gh::exists(&format!("orgs/{org}/teams/{team}")),
        None => gh::exists(&format!("users/{name}")),
    }
}

/// lookup of handle, kept in known for the rest of the submit, so a handle written twice, or read
/// ahead by look_up_all, is read once.
fn handle_exists(handle: &str, known: &mut HashMap<String, Known>) -> Known {
    known
        .entry(handle.to_string())
        .or_insert_with(|| lookup(handle))
        .clone()
}

/// How many handles look_up_all reads from GitHub at once.
const LOOKUPS_AT_ONCE: usize = 8;

/// lookup of each handle that texts mention, read LOOKUPS_AT_ONCE at a time, each by its own gh
/// call, since each takes most of a second.
fn look_up_all<'a>(texts: impl Iterator<Item = &'a str>) -> HashMap<String, Known> {
    let mut handles: Vec<String> = texts.flat_map(mentions).collect();
    handles.sort();
    handles.dedup();
    let mut known = HashMap::new();
    for batch in handles.chunks(LOOKUPS_AT_ONCE) {
        std::thread::scope(|scope| {
            let reads: Vec<_> = batch
                .iter()
                .map(|h| scope.spawn(move || (h.clone(), lookup(h))))
                .collect();
            // A read whose thread panicked is left out, and read again where it counts.
            known.extend(reads.into_iter().filter_map(|r| r.join().ok()));
        });
    }
    known
}

/// The findings.json of the review in run, for whooper-<command>, draft or submit, which read its
/// fields without checking each one. Refuses a review that did not finish, which left no findings.json
/// or one that does not fit the schema.
pub fn read_valid_findings(run: &Path, command: &str) -> Result<Value> {
    let Ok(bytes) = fs::read(run.join("findings.json")) else {
        fail!(
            "whooper-{command}: {} has no findings.json, so its review did not finish",
            run.display()
        )
    };
    let unfit = |e: String| {
        Exit::new(
            1,
            format!(
                "whooper-{command}: {} has a findings.json that does not fit schemas/findings.json, so its review did not finish: {e}",
                run.display()
            ),
        )
    };
    let result: Value = serde_json::from_slice(&bytes).map_err(|e| unfit(e.to_string()))?;
    crate::status::check_findings(&result, &findings_schema()?, "findings.json").map_err(unfit)?;
    Ok(result)
}

/// The candidate comments the review left out, from findings.json's dropped list (result), that
/// Whooper keeps, each as the run wrote it, and one problem for each other, as the page lists it:
/// what Whooper did, the kind of item, where the run wrote it, as dropped[2], its title, and why, in
/// words that follow "Whooper couldn't read 1 left-out comment: ". A candidate is skipped when it
/// does not fit the schema's item for the list, or when an earlier finding or candidate has its ID.
/// None of this fails the run: a review without the list, from before Whooper read it, has no
/// candidates and no problems.
pub fn dropped_comments(result: &Value) -> (Vec<Value>, Vec<Value>) {
    let problem = |at: String, title: Option<&str>, reason: String| {
        let item = "left-out comment";
        json!({"action": "couldn't read", "item": item, "at": at, "title": title, "reason": reason})
    };
    let list = match result.get("dropped") {
        None => return (vec![], vec![]),
        Some(Value::Array(list)) => list,
        Some(_) => {
            let reason = "dropped is not a list".to_string();
            return (vec![], vec![problem("dropped".into(), None, reason)]);
        }
    };
    let item = match findings_schema() {
        Ok(schema) => schema["properties"]["dropped"]["items"].clone(),
        Err(e) => {
            let reason = format!("schemas/findings.json cannot be read: {}", e.message);
            return (vec![], vec![problem("dropped".into(), None, reason)]);
        }
    };
    let mut ids: Vec<&str> = result["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["id"].as_str())
        .collect();
    let (mut kept, mut problems) = (vec![], vec![]);
    for (i, d) in list.iter().enumerate() {
        let at = format!("dropped[{i}]");
        let checked = crate::schema::check(d, &item, &at).and_then(|()| {
            let id = d["id"].as_str().unwrap_or_default();
            if ids.contains(&id) {
                return Err(format!(
                    "its ID {id} is taken by an earlier finding or comment"
                ));
            }
            ids.push(id);
            Ok(())
        });
        match checked {
            Ok(()) => kept.push(d.clone()),
            Err(reason) => problems.push(problem(at, d["title"].as_str(), reason)),
        }
    }
    (kept, problems)
}

/// The replies a follow-up drafted in the threads of the user's posted comments, of any round, from
/// findings.json's thread_replies (result), that Whooper keeps, each as a draft with its ID,
/// reply-<item> such as reply-r1-c2, the item it answers with that comment's GitHub ID, link, path, and
/// line from the run's follow-up.json (crate::follow_up::items), a title, and its body; and one problem
/// for each other, as dropped_comments says them. A reply is skipped when it does not fit the schema's
/// item, names no item of follow-up.json, names a comment without a GitHub ID to reply to, or names one
/// an earlier reply named. A reply to a review message (follow_up::is_message), such as reply-r2-m,
/// has no thread, path, or line: it posts as a comment in the PR's conversation, opened with quote, the
/// message it answers. After them come the retractions Whooper drafts itself, retract-<item> such as
/// retract-r1-c2, of kind retraction, "Retracting this: " and the evidence, one for each comment with a
/// GitHub ID and no reply above that the follow-up's overview, or for a settled one an earlier
/// follow-up's, says was wrong itself (follow_up::retracted), with its thread's node ID, thread_id,
/// which whooper submit resolves.
pub fn thread_replies(run: &Path, result: &Value) -> (Vec<Value>, Vec<Value>) {
    let problem = |at: String, reason: String| json!({"action": "couldn't read", "item": "thread reply", "at": at, "title": null, "reason": reason});
    let (mut kept, mut problems) = (Vec::<Value>::new(), vec![]);
    let list: &[Value] = match result.get("thread_replies") {
        None => &[],
        Some(Value::Array(list)) => list,
        Some(_) => {
            let reason = "thread_replies is not a list".to_string();
            problems.push(problem("thread_replies".into(), reason));
            &[]
        }
    };
    let item = match findings_schema() {
        Ok(schema) => schema["properties"]["thread_replies"]["items"].clone(),
        Err(e) => {
            let reason = format!("schemas/findings.json cannot be read: {}", e.message);
            return (vec![], vec![problem("thread_replies".into(), reason)]);
        }
    };
    let saved = crate::follow_up::read(run).unwrap_or_default();
    let posted = crate::follow_up::items(&saved);
    for (i, r) in list.iter().enumerate() {
        let at = format!("thread_replies[{i}]");
        let comment = r["comment"].as_str().unwrap_or_default();
        let checked = crate::schema::check(r, &item, &at).and_then(|()| {
            let c = posted.iter().find(|c| c["id"] == comment);
            let c = match c {
                None if is_message(comment) => {
                    return Err(format!("the follow-up checks no review message {comment}"));
                }
                None => return Err(format!("the follow-up has no comment {comment}")),
                Some(c) => c,
            };
            if !is_message(comment) && c["github_id"].is_null() {
                return Err(format!(
                    "Whooper couldn't find {comment} on GitHub to reply to"
                ));
            }
            if kept.iter().any(|k| k["comment"] == comment) {
                return Err(format!("an earlier reply answers {comment} too"));
            }
            Ok(c.clone())
        });
        match checked {
            Ok(c) if is_message(comment) => kept.push(json!({
                "id": format!("reply-{comment}"), "comment": comment, "github_id": null,
                "url": c["url"], "path": null, "line": null, "side": null, "kind": "thread_reply",
                "title": format!("a comment on the PR that answers {}", named(comment)), "body": r["body"],
                "quote": c["body"],
            })),
            Ok(c) => kept.push(json!({
                "id": format!("reply-{comment}"), "comment": comment, "github_id": c["github_id"],
                "url": c["url"], "path": c["path"], "line": c["line"], "side": "RIGHT", "kind": "thread_reply",
                "title": format!("a reply in the thread of {}", named(comment)), "body": r["body"],
            })),
            Err(reason) => problems.push(problem(at, reason)),
        }
    }
    for (c, evidence) in crate::follow_up::retracted(run) {
        let comment = c["id"].as_str().unwrap_or_default();
        if c["github_id"].is_null() || kept.iter().any(|k| k["comment"] == comment) {
            continue;
        }
        kept.push(json!({
            "id": format!("retract-{comment}"), "comment": comment, "github_id": c["github_id"],
            "thread_id": c["thread_id"], "url": c["url"], "path": c["path"], "line": c["line"], "side": "RIGHT",
            "kind": "retraction", "title": format!("a retraction of {}", named(comment)),
            "body": format!("Retracting this: {evidence}"),
        }));
    }
    (kept, problems)
}

/// The thread replies (thread_replies) the user has not discarded.
fn kept_replies(run: &Path, result: &Value, drafts: &Value) -> Vec<Value> {
    thread_replies(run, result)
        .0
        .into_iter()
        .filter(|r| !discarded(drafts, r))
        .collect()
}

/// The user's choices for a review run, from drafts.json: the review's event, APPROVE or COMMENT, its
/// message, and per finding ID whether its comment is included and its edited text. Until the user
/// changes anything, every finding on a line of the diff starts included, and the review starts as an
/// approval when run_concerns finds nothing against the run, else as a comment. A finding the drafts
/// don't name is left out; the page says why: its line is outside the diff, where GitHub takes no
/// comment. A candidate the review left out (dropped_comments) starts left out too, and the page says
/// the review left it out, and why. The drafts carried in from the PR's previous review (carried.json)
/// start as the user's added comments, each included or left out as the user had it there, or left out
/// by Whooper when the review says it is fixed or its line is gone. A follow-up's replies in the user's
/// threads (thread_replies) start included, but a retraction the user left out or discarded in the PR's
/// earlier review, unsubmitted, which drafted it too, starts so again.
pub fn read_drafts(run: &Path) -> Result<Value> {
    match fsx::read_json(&run.join("drafts.json")) {
        Some(drafts) => Ok(drafts),
        None => first_drafts(run),
    }
}

/// The drafts a review run starts with, before the user changes anything (read_drafts).
pub fn first_drafts(run: &Path) -> Result<Value> {
    let result: Value = serde_json::from_slice(&fs::read(run.join("findings.json"))?)?;
    let mut drafts = starting_choices(run, &result);
    drafts["event"] = json!(if concerns(run, &result, &drafts, &[]).is_empty() {
        "APPROVE"
    } else {
        "COMMENT"
    });
    Ok(drafts)
}

/// first_drafts but for the event, which run_concerns reads them for: each finding on a line of the
/// diff included, and the comments carried.json carried in, each with its choice, but one Whooper left
/// out, which the drafts don't name, as they don't name a candidate the review left out.
fn starting_choices(run: &Path, result: &Value) -> Value {
    let files =
        crate::diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
    let mut choices: Object = result["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| crate::diff::finding_in_diff(&files, f))
        .map(|f| {
            (
                f["id"].as_str().unwrap_or_default().to_string(),
                json!({"included": true}),
            )
        })
        .collect();
    // A reply the review drafted in a thread of the user's starts included, as a finding does, but a
    // retraction the PR's earlier review drafted too, which the user left out or discarded there and
    // didn't submit, starts so again, as carried.json carries a draft's choice.
    let replies = thread_replies(run, result).0;
    let earlier = if replies.iter().any(|r| r["kind"] == "retraction") {
        crate::carried::earlier_of(run).and_then(|e| read_drafts(&e).ok())
    } else {
        None
    }
    .unwrap_or_default();
    let mut gone = vec![];
    for r in replies {
        let id = r["id"].as_str().unwrap_or_default().to_string();
        let retraction = r["kind"] == "retraction";
        if retraction && discarded(&earlier, &r) {
            gone.push(r["id"].clone());
            continue;
        }
        let left_out = retraction && earlier["findings"][&id]["included"] == false;
        choices.insert(id, json!({"included": !left_out}));
    }
    let mut comments = vec![];
    for mut c in crate::carried::comments(run) {
        let included = c.as_object_mut().and_then(|c| c.remove("included"));
        if let Some(Value::Bool(included)) = included {
            let id = c["id"].as_str().unwrap_or_default().to_string();
            choices.insert(id, json!({"included": included}));
        }
        comments.push(c);
    }
    let mut drafts = json!({"event": "COMMENT", "message": "", "findings": choices});
    if !comments.is_empty() {
        drafts["comments"] = json!(comments);
    }
    if !gone.is_empty() {
        drafts["discarded"] = json!(gone);
    }
    drafts
}

/// Each draft comment of a review under drafts, by ID, in the order whooper-submit posts them
/// (review_comments): where it goes, as path:line, whether drafts include it, and its text, the user's
/// edit or else the finding's draft, the candidate's body, or the added comment's text, without the
/// label whooper-submit adds to a text that opens with none, and that label, such as nit or question.
/// result is the review's findings.json; a candidate the user discarded is not among them.
pub fn draft_comments(result: &Value, drafts: &Value) -> Object {
    let dropped = dropped_comments(result).0;
    let findings = result["findings"].as_array().into_iter().flatten();
    findings
        .chain(dropped.iter().filter(|d| !discarded(drafts, d)))
        .chain(added_comments(drafts))
        .filter_map(|f| {
            let id = f["id"].as_str()?;
            let choice = &drafts["findings"][id];
            let text = choice["text"]
                .as_str()
                .or(f["draft"].as_str())
                .or(f["body"].as_str())
                .or(f["text"].as_str())
                .unwrap_or_default();
            let label = label_of(text).unwrap_or_else(|| kind_label(&f["kind"]).into());
            let comment = json!({"at": spot(f), "included": choice["included"] == true, "text": text, "label": label});
            Some((id.to_string(), comment))
        })
        .collect()
}

/// What argues against approving the PR: a review that failed, with failure.txt's reason; a review
/// the run skipped; a verdict other than approve_once_ci_passes; each finding that is not a nit; and
/// each candidate the review left out, each reply a follow-up drafted in the user's threads but a
/// retraction, and each comment carried in from a finding or candidate of the PR's previous review,
/// that the user included, whose comment, as it would post, is not a nit; a thread reply with no
/// label posts as an issue. A comment that stays left out never posts, so it argues for nothing. It
/// reads drafts.json itself, not read_drafts, whose first drafts call this; without the file, the
/// drafts are the starting choices.
pub fn run_concerns(run: &Path, result: &Value) -> Vec<String> {
    let drafts =
        fsx::read_json(&run.join("drafts.json")).unwrap_or_else(|| starting_choices(run, result));
    concerns(run, result, &drafts, &[])
}

/// run_concerns with the drafts given, but for the comments in addressed, whose fixes whooper submit
/// --with-fixes pushes.
fn concerns(run: &Path, result: &Value, drafts: &Value, addressed: &[String]) -> Vec<String> {
    let mut concerns = Vec::new();
    if let Some(text) = fsx::read_text(&run.join("failure.txt")) {
        // Its first line is the reason; any lines after it are the output of the step that failed.
        concerns.push(format!(
            "the review failed: {}",
            text.trim().lines().next().unwrap_or_default()
        ));
    }
    let approval = &result["approval"];
    if result["status"] == "skipped" {
        concerns.push(format!(
            "the review was skipped: {}",
            result["skip_reason"].as_str().unwrap_or_default()
        ));
    }
    let fixed = |f: &Value| addressed.iter().any(|id| f["id"] == id.as_str());
    let findings = || result["findings"].as_array().into_iter().flatten();
    // A verdict that rests on findings the push fixes, every one but nits, no longer holds.
    let all_fixed = findings().any(|f| f["kind"] != "nit")
        && findings().filter(|f| f["kind"] != "nit").all(fixed);
    if approval["verdict"] != "approve_once_ci_passes" && !all_fixed {
        concerns.push(format!(
            "the run's verdict is {}: {}",
            approval["verdict"].as_str().unwrap_or_default(),
            approval["reason"].as_str().unwrap_or_default()
        ));
    }
    for f in findings() {
        if f["kind"] != "nit" && !fixed(f) {
            concerns.push(format!(
                "finding {} is a {}: {} ({}:{})",
                f["id"].as_str().unwrap_or_default(),
                f["kind"].as_str().unwrap_or_default(),
                f["title"].as_str().unwrap_or_default(),
                f["path"].as_str().unwrap_or_default(),
                f["line"]
            ));
        }
    }
    let dropped = dropped_comments(result).0;
    let replies = kept_replies(run, result, drafts);
    let carried = added_comments(drafts).filter(|c| c["origin"] == "finding");
    for (what, d) in dropped
        .iter()
        .map(|d| ("left-out comment", d))
        .chain(
            replies
                .iter()
                .filter(|r| r["kind"] != "retraction")
                .map(|r| ("thread reply", r)),
        )
        .chain(carried.map(|c| ("carried comment", c)))
    {
        let id = d["id"].as_str().unwrap_or_default();
        let choice = &drafts["findings"][id];
        if choice["included"] != true || fixed(d) {
            continue;
        }
        let text = choice["text"]
            .as_str()
            .or(d["body"].as_str())
            .or(d["text"].as_str())
            .unwrap_or_default();
        let label = label_of(text).unwrap_or_else(|| kind_label(&d["kind"]).into());
        if label != "nit" {
            concerns.push(format!(
                "{what} {id}, which you included, is a {label}: {} ({})",
                d["title"].as_str().unwrap_or_default(),
                spot(d)
            ));
        }
    }
    concerns
}

/// The Conventional Comments label a finding of kind posts with when its text opens with none, a reply
/// in a thread of the user's (kind thread_reply), which says a fix or answer doesn't hold: issue, and a
/// candidate the review left out, which has no kind: suggestion.
fn kind_label(kind: &Value) -> &'static str {
    match kind.as_str() {
        Some("caller_visible_bug" | "ci_failure") => "issue",
        Some("nit") => "nit",
        Some("question") => "question",
        Some("evidence") => "evidence",
        Some("thread_reply") => "issue",
        _ => "suggestion",
    }
}

/// text, trimmed, opened with kind_label's label when it opens with none.
pub fn labeled(text: &str, kind: &Value) -> String {
    let text = text.trim();
    match label_of(text) {
        Some(_) => text.to_string(),
        None => format!("**{}:** {text}", kind_label(kind)),
    }
}

/// Where a comment goes, as path:line, the path alone for a left-out candidate on no line, or the PR's
/// conversation for the reply to the review message, which has no path.
fn spot(f: &Value) -> String {
    let Some(path) = f["path"].as_str() else {
        return "the PR's conversation".into();
    };
    match f["line"].as_i64() {
        Some(line) => format!("{path}:{line}"),
        None => path.to_string(),
    }
}

/// The Conventional Comments label that opens a comment's text, such as **question:** or
/// **nit (non-blocking):**, lowercased, with nitpick read as nit; None when it opens with none.
fn label_of(text: &str) -> Option<String> {
    let label = LABEL.captures(text.trim())?[1].to_lowercase();
    Some(if label == "nitpick" {
        "nit".into()
    } else {
        label
    })
}

/// A Conventional Comments label at the start of a comment: **question:**, **nit (non-blocking):**.
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\*\*([A-Za-z]+)(?: \([^)]*\))?:\*\*").unwrap());

/// whooper-draft: prints a run's drafts, or makes one change to them and prints the result.
pub fn draft(state: &Path, args: &[String]) -> Result<()> {
    let Some(run_id) = args.first() else {
        fail!("{DRAFT_USAGE}")
    };
    let run = run_dir(state, run_id, "whooper-draft")?;
    if !run.join("run.json").exists() {
        fail!(
            "whooper-draft: no run {run_id} in {}",
            run.parent().unwrap().display()
        );
    }
    read_valid_findings(&run, "draft")?;
    let drafts = if args.len() > 1 {
        change_drafts(&run, &args[1], &args[2..])?
    } else {
        read_drafts(&run)?
    };
    println!("{}", fsx::pretty(&drafts));
    Ok(())
}

/// Makes one change to a run's drafts and saves them under the run folder's lock, since the page,
/// Whooper's agent, and a terminal can each change one run's drafts at the same moment. After the
/// review is submitted a change would not reach GitHub, so it refuses.
fn change_drafts(run: &Path, change: &str, args: &[String]) -> Result<Value> {
    // add's --from-chat <chat-id> or --from-place <place-id> may stand anywhere after add.
    let mut args = args.to_vec();
    let mut from = None;
    for flag in ["--from-chat", "--from-place"] {
        if change == "add"
            && let Some(at) = args.iter().position(|a| a == flag)
        {
            if at + 1 >= args.len() || from.is_some() {
                fail!("{DRAFT_USAGE}");
            }
            from = Some((flag, args.remove(at + 1)));
            args.remove(at);
        }
    }
    let args = &args[..];
    let takes = match change {
        "include" | "leave-out" | "include-fix" | "leave-out-fix" | "message" | "remove"
        | "dismiss" => 1,
        "text" => 2,
        "add" => 4,
        "approve" | "comment" => 0,
        _ => usize::MAX,
    };
    if takes != args.len() {
        fail!("{DRAFT_USAGE}");
    }
    if run.join("submit.json").exists() {
        fail!(
            "whooper-draft: {} was already submitted; see its submit.json",
            run.display()
        );
    }
    if change == "text" && args[1].trim().is_empty() {
        fail!("whooper-draft: the text is empty; to drop the comment, leave the finding out");
    }
    let _lock = crate::lock::folder(run)?;
    let mut drafts = read_drafts(run)?;
    let findings: Value = serde_json::from_slice(&fs::read(run.join("findings.json"))?)?;
    let dropped: Vec<Value> = dropped_comments(&findings)
        .0
        .into_iter()
        .filter(|d| !discarded(&drafts, d))
        .collect();
    let replies = kept_replies(run, &findings, &drafts);
    let mut ids: Vec<String> = findings["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(&dropped)
        .chain(&replies)
        .chain(added_comments(&drafts))
        .filter_map(|f| f["id"].as_str().map(String::from))
        .collect();
    match change {
        "add" => {
            let origin = match &from {
                Some(("--from-chat", chat)) => Origin::Chat(chat_id(run, chat)?),
                Some((_, place)) => Origin::Place(suggesting_place(run, place)?),
                None => Origin::User,
            };
            let id = add_comment(run, &mut drafts, &ids, args, origin)?;
            ids.push(id);
        }
        "remove" if dropped.iter().chain(&replies).any(|d| d["id"] == args[0]) => {
            discard_dropped(&mut drafts, &args[0])
        }
        "remove" => remove_comment(&mut drafts, &findings, &args[0])?,
        "dismiss" => {
            let place = suggesting_place(run, &args[0])?;
            match drafts["dismissed"].as_array_mut() {
                Some(dismissed) if dismissed.contains(&json!(place)) => {}
                Some(dismissed) => dismissed.push(json!(place)),
                None => drafts["dismissed"] = json!([place]),
            }
        }
        "include" | "leave-out" | "include-fix" | "leave-out-fix" | "text" => {
            if !ids.contains(&args[0]) {
                let listed = if ids.is_empty() {
                    "none".to_string()
                } else {
                    ids.join(", ")
                };
                fail!(
                    "whooper-draft: the run has no finding {}; its findings are {listed}",
                    args[0]
                );
            }
            let choices = drafts["findings"]
                .as_object_mut()
                .expect("drafts hold findings");
            let choice = choices
                .entry(args[0].clone())
                .or_insert_with(|| json!({"included": false}));
            if change == "text" {
                choice["text"] = json!(args[1]);
            } else if let Some(fix) = change.strip_suffix("-fix") {
                // Whether submit --with-fixes pushes the comment's fix (src/fixes.rs).
                choice["fix_included"] = json!(fix == "include");
            } else {
                choice["included"] = json!(change == "include");
            }
        }
        "message" => drafts["message"] = json!(args[0]),
        _ => drafts["event"] = json!(change.to_uppercase()),
    }
    eevee_os::fs::write_atomic(
        &run.join("drafts.json"),
        fsx::pretty(&drafts).as_bytes(),
        0o600,
    )?;
    Ok(drafts)
}

/// The comments the user added on lines of the diff, from a selection in the review or an answer to an
/// ask, each with its ID, path, line, side, and text, in the order added.
fn added_comments(drafts: &Value) -> impl Iterator<Item = &Value> {
    drafts["comments"].as_array().into_iter().flatten()
}

/// Whether the user discarded d, a candidate the review left out, with whooper draft remove.
pub fn discarded(drafts: &Value, d: &Value) -> bool {
    drafts["discarded"]
        .as_array()
        .is_some_and(|ids| ids.contains(&d["id"]))
}

/// Discards the candidate id the review left out, or a reply it drafted in a thread of the user's:
/// drafts lists it under discarded, which the page no longer shows and which never posts, and forgets
/// its choice and edited text.
fn discard_dropped(drafts: &mut Value, id: &str) {
    match drafts["discarded"].as_array_mut() {
        Some(ids) => ids.push(json!(id)),
        None => drafts["discarded"] = json!([id]),
    }
    if let Some(choices) = drafts["findings"].as_object_mut() {
        choices.remove(id);
    }
}

/// Who wrote an added comment: the user; an agent in an Ask conversation's chat (src/ask_chat.rs),
/// which the user added with whooper draft add --from-chat <chat-id>; or the review's agent as the
/// suggested comment of the place to look with this ID, which the user added with --from-place.
enum Origin {
    User,
    Chat(String),
    Place(String),
}

/// The chat given names when it is one of the run's Ask conversations; refuses any other.
fn chat_id(run: &Path, given: &str) -> Result<String> {
    if !crate::ask_chat::chats_of(run)
        .iter()
        .any(|chat| chat.as_str() == given)
    {
        fail!(
            "whooper-draft: the run has no Ask conversation {given}; --from-chat takes the id of one of its chats"
        );
    }
    Ok(given.to_string())
}

/// The ID given names when it is a place to look of the run's overview, as Whooper keeps it, with a
/// suggested comment; refuses any other.
fn suggesting_place(run: &Path, given: &str) -> Result<String> {
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    let suggests = match crate::diff::read_overview(run, &patch) {
        crate::diff::Overview::Kept { overview, .. } => overview["places"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["id"] == given && p.get("suggested_comment").is_some()),
        _ => false,
    };
    if !suggests {
        fail!("whooper-draft: the run's overview has no place {given} with a suggested comment");
    }
    Ok(given.to_string())
}

/// Deletes the added comment id from drafts. Refuses one of Whooper's findings, which the user leaves
/// out instead, and an ID no added comment has.
fn remove_comment(drafts: &mut Value, findings: &Value, id: &str) -> Result<()> {
    let finding = findings["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|f| f["id"] == id);
    if finding {
        fail!(
            "whooper-draft: {id} is Whooper's finding, which stays in the review's record; leave it out with whooper draft <run-id> leave-out {id}"
        );
    }
    let Some(at) = added_comments(drafts).position(|c| c["id"] == id) else {
        fail!("whooper-draft: the run has no added comment {id}");
    };
    drafts["comments"]
        .as_array_mut()
        .expect("drafts hold added comments")
        .remove(at);
    if let Some(choices) = drafts["findings"].as_object_mut() {
        choices.remove(id);
    }
    Ok(())
}

/// Adds a comment on line args[2] of path args[0], side args[1], with text args[3], to drafts as
/// you-<k>, the first such ID no finding or added comment has, included, with its origin, "user",
/// "ask" and the chat's id, or "place" and the place's ID, and returns its ID. Refuses a line
/// outside the PR's diff, where GitHub takes no comment.
fn add_comment(
    run: &Path,
    drafts: &mut Value,
    ids: &[String],
    args: &[String],
    origin: Origin,
) -> Result<String> {
    let (path, side, text) = (&args[0], args[1].as_str(), &args[3]);
    let line: i64 = match args[2].parse() {
        Ok(n) if n > 0 => n,
        _ => fail!("whooper-draft: the line is {}, not a line number", args[2]),
    };
    if side != "LEFT" && side != "RIGHT" {
        fail!("whooper-draft: the side is {side}, not LEFT (a deleted line) or RIGHT");
    }
    if text.trim().is_empty() {
        fail!("whooper-draft: the comment's text is empty");
    }
    let files =
        crate::diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
    if !crate::diff::in_diff(&files, path, side, line) {
        fail!(
            "whooper-draft: {path}:{line} ({side}) is outside the PR's diff, where GitHub takes no comment; make the point in the review's message"
        );
    }
    let id = (1..)
        .map(|k| format!("you-{k}"))
        .find(|id| !ids.contains(id))
        .expect("an unused ID");
    let mut comment = json!({"id": id, "path": path, "line": line, "side": side, "text": text});
    match origin {
        Origin::User => comment["origin"] = json!("user"),
        Origin::Chat(id) => {
            comment["origin"] = json!("ask");
            comment["chat"] = json!(id);
        }
        Origin::Place(id) => {
            comment["origin"] = json!("place");
            comment["place"] = json!(id);
        }
    }
    match drafts["comments"].as_array_mut() {
        Some(comments) => comments.push(comment),
        None => drafts["comments"] = json!([comment]),
    }
    drafts["findings"][&id] = json!({"included": true});
    Ok(id)
}

/// The comments whooper-submit posts, as (finding, body) pairs in findings.json's order, then the
/// candidates the review left out (dropped_comments) in theirs, then the comments the user added, or
/// carried in from the PR's previous review, in the order added: one for each the drafts include. A
/// finding's or candidate's body is VETTED, a blank line, and the user's text or else the finding's
/// draft or the candidate's body, opened with its Conventional Comments label, or else a finding's
/// kind's, or **suggestion:** for a candidate (labeled). An added comment posts as written, with VETTED
/// and a blank line first when it came from an answer to an ask or a place's suggested comment, and
/// with no marker when the user wrote it, which is what one without an origin is. A comment carried in
/// from a finding or candidate of the previous review (origin finding) posts as that finding would.
fn review_comments(result: &Value, drafts: &Value) -> Vec<(Value, String)> {
    let mut comments = Vec::new();
    let dropped = dropped_comments(result).0;
    let findings = result["findings"].as_array().into_iter().flatten();
    for f in findings.chain(&dropped) {
        let choice = &drafts["findings"][f["id"].as_str().unwrap_or_default()];
        if choice["included"] != true {
            continue;
        }
        let text = choice["text"]
            .as_str()
            .or(f["draft"].as_str())
            .or(f["body"].as_str())
            .unwrap_or_default();
        comments.push((
            f.clone(),
            format!("{VETTED}\n\n{}", labeled(text, &f["kind"])),
        ));
    }
    for c in added_comments(drafts) {
        let choice = &drafts["findings"][c["id"].as_str().unwrap_or_default()];
        if choice["included"] != true {
            continue;
        }
        let text = choice["text"]
            .as_str()
            .or(c["text"].as_str())
            .unwrap_or_default()
            .trim();
        let mut placed = c.clone();
        match c["origin"].as_str() {
            Some("finding") => {
                if placed["title"].is_null() {
                    placed["title"] = json!("a comment from your previous review");
                }
                comments.push((placed, format!("{VETTED}\n\n{}", labeled(text, &c["kind"]))));
            }
            Some(origin @ ("ask" | "place")) => {
                placed["title"] = json!(if origin == "place" {
                    "a suggested comment you added"
                } else {
                    "an answer you added"
                });
                comments.push((placed, format!("{VETTED}\n\n{text}")));
            }
            _ => {
                placed["title"] = json!("your comment");
                comments.push((placed, text.to_string()));
            }
        }
    }
    comments
}

/// What a reply (reply_posts) answers, as whooper-submit's messages name it, such as "your round 1
/// comment c2" or "your round 2 review message" (follow_up::named).
fn answers(reply: &Value) -> String {
    named(reply["comment"].as_str().unwrap_or_default())
}

/// The replies whooper-submit posts in the threads of the user's posted comments, as (reply, body)
/// pairs in findings.json's order: each thread reply (thread_replies) the drafts include and the user
/// did not discard, its body VETTED, a blank line, and the user's text or else the review's, opened
/// with its Conventional Comments label, or **issue:** (labeled), but a retraction, which says
/// "Retracting this" as it is. The reply to the review message quotes the message after VETTED, since a
/// comment in the PR's conversation has no thread to show what it answers.
fn reply_posts(run: &Path, result: &Value, drafts: &Value) -> Vec<(Value, String)> {
    kept_replies(run, result, drafts)
        .into_iter()
        .filter_map(|r| {
            let choice = &drafts["findings"][r["id"].as_str().unwrap_or_default()];
            if choice["included"] != true {
                return None;
            }
            let text = choice["text"]
                .as_str()
                .or(r["body"].as_str())
                .unwrap_or_default();
            let text = match r["kind"] == "retraction" {
                true => text.trim().to_string(),
                false => labeled(text, &r["kind"]),
            };
            let body = match r["quote"].as_str() {
                Some(quote) => format!("{VETTED}\n\n{}\n\n{text}", crate::prompt::quoted(quote)),
                None => format!("{VETTED}\n\n{text}"),
            };
            Some((r, body))
        })
        .collect()
}

fn refuse(code: i32, message: String) -> Exit {
    Exit::new(code, message)
}

/// Runs --expect through prompting_time_plugin's confirm, so every confirmed command refuses it as
/// the crate does: in a process an agent started, in one whose parent isn't Prompting Time (an
/// agent or a person running it from a shell), and, with CHANGED_EXIT and `changed` as the
/// message, when `text`, the request built again now, isn't the one whose fingerprint is `expect`.
/// The request file `name` in `folder` holds what --print showed; the crate removes it on a match,
/// and a caller that keeps a copy writes it again.
pub(crate) fn expected(
    folder: &Path,
    name: &str,
    text: &str,
    expect: &str,
    command: &str,
    changed: impl FnOnce() -> String,
) -> Result<()> {
    let mode = confirm::Mode::Expect(expect.to_string());
    match confirm::confirm(&mode, text, folder, Path::new(name), &mut std::io::sink()) {
        Ok(_) => Ok(()),
        Err(confirm::Refusal::Changed) => Err(refuse(CHANGED_EXIT, changed())),
        Err(refusal) => Err(refuse(1, format!("{command}: {refusal}"))),
    }
}

/// The review whooper-submit would post from run, after the checks that need nothing from GitHub. It
/// refuses a review a live whooper-review still runs, a run whose review was submitted or is posting,
/// a review that did not finish, and, with OUTSIDE_DIFF_EXIT, one that includes a comment on a line
/// outside the PR's diff, where GitHub takes no comment, judged from the run's diff.patch.
/// A review's findings, drafts, the comments it would post, and the replies it would post in threads.
type ToSubmit = (Value, Value, Vec<(Value, String)>, Vec<(Value, String)>);

fn review_to_submit(state: &Path, run: &Path) -> Result<ToSubmit> {
    if running_runs(state).contains_key(&fsx::name_of(run)) {
        fail!("whooper-submit: the review is still running; submit it once it ends");
    }
    if run.join("submit.json").exists() {
        let Some(submit) = read_object(&run.join("submit.json")) else {
            fail!(
                "whooper-submit: {} has a submit.json that cannot be read, so its review may be on GitHub; check the PR, then delete submit.json to submit again",
                run.display()
            )
        };
        if str_of(&submit, "status") == Some("posting")
            && submit.get("fixes").is_some_and(|f| !f["head"].is_null())
        {
            let run_id = fsx::name_of(run);
            fail!(
                "whooper-submit: a submit of {run_id} pushed the fixes and then failed to post the review; post it with bin/whooper submit {run_id} --post-only, or post it on GitHub by hand and record that with bin/whooper submit {run_id} --posted-by-hand; submitting again would push the fixes twice"
            );
        }
        if str_of(&submit, "status") == Some("posting") {
            fail!(
                "whooper-submit: another submit of {} is posting or did not finish, so its review may be on GitHub; check the PR, then delete submit.json to submit again",
                run.display()
            );
        }
        fail!(
            "whooper-submit: {} was already submitted; see its submit.json",
            run.display()
        );
    }
    let result = read_valid_findings(run, "submit")?;
    let drafts = read_drafts(run)?;
    let comments = review_comments(&result, &drafts);
    let replies = reply_posts(run, &result, &drafts);
    let files =
        crate::diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
    let outside: Vec<&Value> = comments
        .iter()
        .map(|(f, _)| f)
        .filter(|f| !crate::diff::finding_in_diff(&files, f))
        .collect();
    if !outside.is_empty() {
        let listed: String = outside
            .iter()
            .map(|f| {
                format!(
                    "  finding {}: {} ({})\n",
                    f["id"].as_str().unwrap_or_default(),
                    f["title"].as_str().unwrap_or_default(),
                    spot(f)
                )
            })
            .collect();
        return Err(refuse(
            OUTSIDE_DIFF_EXIT,
            format!(
                "whooper-submit: nothing posted: these included comments are on lines outside the PR's diff, where GitHub takes no comment, so it would refuse the whole review:\n{listed}Leave them out with bin/whooper draft, or make their point in the review's message."
            ),
        ));
    }
    Ok((result, drafts, comments, replies))
}

/// comments, moved to their lines at the head a no-op rebase carried the review to, each on the same
/// line of the same hunk there; as they are for a review that was not carried. Refuses, with
/// OUTSIDE_DIFF_EXIT, a comment whose line it cannot find there.
fn on_carried_head(run: &Path, comments: Vec<(Value, String)>) -> Result<Vec<(Value, String)>> {
    let placed: Vec<Value> = comments.iter().map(|(f, _)| f.clone()).collect();
    let Some(lines) = crate::rebase::lines_at_head(run, &placed) else {
        return Ok(comments);
    };
    let mut lost = String::new();
    let mut moved = Vec::new();
    for (mut f, body) in comments {
        match lines.get(f["id"].as_str().unwrap_or_default()) {
            Some(Value::Object(at)) => f["line"] = at["line"].clone(),
            _ => lost.push_str(&format!(
                "  finding {}: {} ({}:{})\n",
                f["id"].as_str().unwrap_or_default(),
                f["title"].as_str().unwrap_or_default(),
                f["path"].as_str().unwrap_or_default(),
                f["line"]
            )),
        }
        moved.push((f, body));
    }
    if !lost.is_empty() {
        return Err(refuse(
            OUTSIDE_DIFF_EXIT,
            format!(
                "whooper-submit: nothing posted: the review carries forward to the PR's rebased head, and these included comments have no line there:\n{lost}Leave them out with bin/whooper draft, or make their point in the review's message."
            ),
        ));
    }
    Ok(moved)
}

/// Whether login, the login Whooper posts as ([user] github_login), wrote the run's PR, as its
/// github.json says. GitHub refuses an approval of one's own PR, so the page offers only Comment on
/// one, and whooper-submit refuses to approve it.
pub fn own_pr(run: &Path, login: &str) -> bool {
    !login.is_empty() && crate::status::title_and_author(run).1 == login
}

/// The flags whooper-submit takes.
pub struct SubmitFlags {
    pub print: bool,
    pub allow_mentions: bool,
    pub approve_anyway: bool,
    pub expect: Option<String>,
    /// Push the included fixes to the PR's branch first (src/push.rs).
    pub with_fixes: bool,
}

/// The folder of run run_id, and its run.json, which names the PR; refuses a run it cannot find or
/// whose run.json it cannot read.
fn open_run(state: &Path, run_id: &str) -> Result<(PathBuf, Object)> {
    let given = run_dir(state, run_id, "whooper-submit")?;
    let run = fs::canonicalize(&given).unwrap_or(given.clone());
    if !run.join("run.json").exists() {
        fail!(
            "whooper-submit: no run {run_id} in {}",
            state.join("runs").display()
        );
    }
    let Some(item) = read_object(&run.join("run.json"))
        .filter(|i| i.contains_key("repo") && i.contains_key("pr"))
    else {
        fail!(
            "whooper-submit: cannot read {}",
            given.join("run.json").display()
        )
    };
    Ok((run, item))
}

/// whooper-submit: checks the review, reads the PR's head, refuses with the exit codes Prompting Time
/// tells apart, writes submit-request.json, and unless --print, claims submit.json saying posting,
/// posts the request with gh, and marks submit.json posted with GitHub's response. With --with-fixes it
/// pushes the included fixes first (src/push.rs) and posts at the head they make, or, when GitHub
/// refuses the push, posts each fix with its comment. login is the login it posts as, [user]
/// github_login.
pub fn submit(state: &Path, run_id: &str, login: &str, flags: &SubmitFlags) -> Result<()> {
    let (run, item) = open_run(state, run_id)?;
    let (repo, pr) = (
        str_of(&item, "repo").unwrap_or_default().to_string(),
        item["pr"].to_string(),
    );
    let (_, first_drafts, first_comments, first_replies) = review_to_submit(state, &run)?;
    // GitHub's answers the checks below need, read at once since each takes most of a second: the
    // PR's head, which with fixes one read gives with where its branch is, on a thread of its own,
    // and each handle the texts mention, unless --allow-mentions posts them either way.
    let read = {
        let (repo, pr, with_fixes) = (repo.clone(), pr.clone(), flags.with_fixes);
        std::thread::spawn(move || -> Result<(String, Option<Value>)> {
            if with_fixes {
                let target = gh::pr_push_target(&repo, &pr)?;
                let sha = target["sha"].as_str().unwrap_or_default().to_string();
                Ok((sha, Some(target)))
            } else {
                Ok((gh::head(&repo, &pr)?, None))
            }
        })
    };
    let mut known = if flags.allow_mentions {
        HashMap::new()
    } else {
        look_up_all(
            first_comments
                .iter()
                .chain(&first_replies)
                .map(|(_, body)| body.as_str())
                .chain(first_drafts["message"].as_str()),
        )
    };
    let (head_now, target) = read
        .join()
        .unwrap_or_else(|_| fail!("whooper-submit: reading the PR's head from GitHub failed"))?;
    // Checked again after the reads, which another submit may have claimed the run during.
    let (result, drafts, comments, replies) = review_to_submit(state, &run)?;
    let comments = on_carried_head(&run, comments)?;
    // A review a no-op rebase carried forward posts on the head it carried to.
    let head = crate::rebase::applies_to(&run, &item).unwrap_or_default();
    let head = head.as_str();
    // The refusal for new commits on the PR since head, the head they make now.
    let new_commits = |head_now: &str, nothing: &str| -> Result<Exit> {
        let mut at_head = item.clone();
        at_head.insert("head_sha".into(), json!(head));
        work::mark_new_commits(state, &at_head, head_now)?;
        let next = if crate::request::runs_once(&item) {
            "It was requested to run once, so ask again with whooper request for a review of them."
        } else {
            "Whooper reviews them in its next round; bin/whooper check runs that round now."
        };
        Ok(refuse(
            NEW_COMMITS_EXIT,
            format!(
                "whooper-submit: {nothing}: the PR has new commits since the review (head {}, now {}). {next}",
                &head[..head.len().min(12)],
                &head_now[..head_now.len().min(12)]
            ),
        ))
    };
    if head_now != head {
        return Err(new_commits(&head_now, "nothing posted")?);
    }
    // The fixes it pushes, and the comments they address, which post no thread once pushed.
    let fixes = if flags.with_fixes {
        crate::fixes::included(&run)?
    } else {
        vec![]
    };
    if flags.with_fixes && fixes.is_empty() {
        fail!(
            "whooper-submit: nothing pushed or posted: --with-fixes, but the drafts include no fix; generate fixes with bin/whooper fixes <run-id>, or include one with bin/whooper draft <run-id> include-fix <id>"
        );
    }
    let addressed: Vec<String> = fixes.iter().map(|f| f.comment.clone()).collect();
    let (fixed, kept): (Vec<_>, Vec<_>) = comments
        .iter()
        .partition(|(f, _)| addressed.iter().any(|id| f["id"] == id.as_str()));
    let event = drafts["event"].as_str().unwrap_or("COMMENT");
    // GitHub refuses it (422 "Can not approve your own pull request"), which with --with-fixes would
    // come only after the push. github.json has no author when the review couldn't read the PR, so
    // --with-fixes also takes the author from the push target, which it read from GitHub anyway.
    let author_now = target.as_ref().and_then(|t| t["author"].as_str());
    if event == "APPROVE" && (own_pr(&run, login) || !login.is_empty() && author_now == Some(login))
    {
        fail!(
            "whooper-submit: nothing pushed or posted: GitHub doesn't let you approve your own pull request, and {login} wrote this one. Post the review as a comment instead: choose Comment on the review's page, or run bin/whooper draft {run_id} comment."
        );
    }
    let mut message = drafts["message"].as_str().unwrap_or_default().to_string();
    // A comment with no line comment, no fix, and no message posts no review, only its thread replies.
    let posts_review = !comments.is_empty() || event != "COMMENT" || !message.trim().is_empty();
    if !posts_review && replies.is_empty() {
        fail!(
            "whooper-submit: nothing to submit: the drafts include no comment, have no message, and do not approve; change them with bin/whooper draft"
        );
    }
    if event == "APPROVE" && message.trim().is_empty() {
        message = if comments.is_empty() {
            String::new()
        } else {
            PRE_APPROVAL.into()
        };
    }
    // Why the fixes won't push at all, when GitHub's read of the PR tells; then they address nothing.
    let wont_push = target.as_ref().and_then(|t| match t["repo"].as_str() {
        None => Some("GitHub no longer has the repository of the PR's branch".to_string()),
        Some(to) if to != repo && t["maintainer_can_modify"] != true => Some(format!(
            "the PR's branch is in the fork {to}, whose author doesn't let maintainers push to it"
        )),
        Some(_) => None,
    });
    if event == "APPROVE" && !flags.approve_anyway {
        let addressed = if wont_push.is_some() {
            &[][..]
        } else {
            &addressed
        };
        let concerns = concerns(&run, &result, &drafts, addressed);
        if !concerns.is_empty() {
            let listed: String = concerns.iter().map(|c| format!("  {c}\n")).collect();
            return Err(refuse(
                NOT_SAFE_EXIT,
                format!(
                    "whooper-submit: nothing posted: the review approves the PR, and Whooper judges it not safe to approve:\n{listed}On the review's page in Prompting Time, close this and press Approve anyway or Post as comment. From a terminal, pass --approve-anyway, or make the review a comment with bin/whooper draft <run-id> comment."
                ),
            ));
        }
    }
    // Each handle with where it is, and what reading it on GitHub found when that failed. With
    // --allow-mentions nothing is read, since the review posts either way.
    let mut found = Vec::new();
    if !flags.allow_mentions {
        let places = comments
            .iter()
            .map(|(f, body)| {
                let place = format!(
                    "in the comment on {}:{} (finding {})",
                    f["path"].as_str().unwrap_or_default(),
                    f["line"],
                    f["id"].as_str().unwrap_or_default()
                );
                (place, body.as_str())
            })
            .chain(replies.iter().map(|(r, body)| {
                let place = format!("in the reply to {} on {}", answers(r), spot(r));
                (place, body.as_str())
            }))
            .chain([("in the message".to_string(), message.as_str())]);
        for (place, text) in places {
            for handle in mentions(text) {
                match handle_exists(&handle, &mut known) {
                    Ok(false) => {}
                    Ok(true) => found.push((handle, place.clone())),
                    Err(why) => {
                        let what = if handle.contains('/') { "team" } else { "user" };
                        found.push((
                            handle,
                            format!(
                                "{place}. Whooper couldn't check that this {what} exists: {why}"
                            ),
                        ))
                    }
                }
            }
        }
    }
    if let Some((first, _)) = found.first() {
        let listed: String = found.iter().map(|(h, w)| format!("  {h} {w}\n")).collect();
        return Err(refuse(
            MENTIONS_EXIT,
            format!(
                "whooper-submit: nothing posted: posting would notify these people or teams on GitHub:\n{listed}If one isn't a person or team, such as a package name or a path, write it in backticks, like `{first}`, and GitHub notifies no one. To notify them, close this and press Post anyway on the review's page in Prompting Time. From a terminal, pass --allow-mentions."
            ),
        ));
    }
    let mut request = json!({
        "commit_id": head,
        "event": event,
        "body": message,
        "comments": kept.iter().map(|(f, text)| json!({"path": f["path"], "line": f["line"], "side": f["side"], "body": text})).collect::<Vec<_>>(),
    });
    // The thread replies are part of what the fingerprint names, and post apart from the review, each
    // as a reply to its comment, and the reply to the review message as a comment in the PR's
    // conversation (issue_comment); a request without any has no replies key, as before there were any.
    // A retraction names the thread it resolves once posted.
    if !replies.is_empty() {
        request["replies"] = replies
            .iter()
            .map(|(r, body)| match r["comment"].as_str() {
                Some(id) if is_message(id) => json!({"issue_comment": true, "body": body}),
                _ if r["kind"] == "retraction" => {
                    json!({"comment_id": r["github_id"], "body": body, "resolve_thread": r["thread_id"]})
                }
                _ => json!({"comment_id": r["github_id"], "body": body}),
            })
            .collect();
    }
    // The push the fingerprint names too: where to, each fix's patch, and the comments that post in
    // place of the fixed ones' when GitHub refuses it; and what --print says of it, for the
    // confirmation, with why it won't push at all.
    let mut said = vec![];
    // Each fix's patch as hashed, which is what the push applies.
    let mut patches = vec![];
    if let Some(t) = &target {
        let files =
            crate::diff::diff_files(&fsx::read_text(&run.join("diff.patch")).unwrap_or_default());
        // The patches name lines of the reviewed head, which a no-op rebase's head may not have.
        let suggest = str_of(&item, "head_sha") == Some(head);
        let (mut commits, mut instead) = (vec![], vec![]);
        for fix in &fixes {
            let patch = fs::read_to_string(&fix.patch)?;
            let sha = format!("{:x}", Sha256::digest(patch.as_bytes()));
            commits.push(json!({"comment": fix.comment, "patch_sha256": sha}));
            if let Some((f, body)) = fixed.iter().find(|(f, _)| f["id"] == fix.comment.as_str()) {
                instead.push(crate::push::fallback(f, body, &patch, &files, suggest));
            }
            patches.push(patch);
        }
        let (to, branch) = (t["repo"].as_str(), t["branch"].as_str().unwrap_or_default());
        request["fixes"] =
            json!({"repo": to, "branch": branch, "commits": commits, "if_refused": instead});
        let count = fsx::plural(fixes.len(), "fix commit", "fix commits");
        said.push(match (&wont_push, to) {
            (Some(why), _) => format!(
                "won't push the {count}: {why}; each fix posts with its comment instead, as a suggestion when it can be one"
            ),
            (None, to) => format!(
                "pushes {count} to {} branch {branch}, then posts the review at the new head; if GitHub refuses the push, each fix posts with its comment instead",
                to.unwrap_or_default()
            ),
        });
        if wont_push.is_none() {
            said.push(
                "checks the review with GitHub first, and if GitHub refuses it after the push, reverts the fixes with one commit and posts nothing".into(),
            );
        }
        let base = t["base"].as_str().unwrap_or_default();
        // Only --print says it, for the confirmation, so the submit after it reads nothing more.
        if flags.print
            && event == "APPROVE"
            && wont_push.is_none()
            && gh::last_push_approval(&repo, base) == Some(true)
        {
            said.push(format!(
                "warning: {base}'s rules require approval of the most recent push by someone other than its pusher, so once you push the fixes your approval won't count toward merging"
            ));
        }
    }
    // The fingerprint names these exact bytes, so the submit Prompting Time runs after its
    // confirmation, with --expect, posts nothing the user did not see.
    let text = fsx::pretty(&request);
    let fingerprint = confirm::fingerprint(&text);
    if let Some(expect) = &flags.expect {
        expected(&run, REQUEST_FILE, &text, expect, "whooper-submit", || {
            format!(
                "whooper-submit: nothing posted: the drafts changed since --print showed the review, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            )
        })?;
    }
    let request_file = run.join(REQUEST_FILE);
    eevee_os::fs::write_atomic(&request_file, text.as_bytes(), 0o600)?;
    if flags.print {
        println!(
            "printed the request to {}; nothing posted",
            request_file.display()
        );
        for line in &said {
            println!("{line}");
        }
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    // Only one submit can create submit.json, so of two at once only one posts.
    let claim = json!({"status": "posting", "request": request});
    if eevee_os::fs::write_new(
        &run.join("submit.json"),
        fsx::pretty(&claim).as_bytes(),
        0o600,
    )
    .is_err()
    {
        fail!(
            "whooper-submit: {} was already submitted; see its submit.json",
            run.display()
        );
    }
    let mut review = request.clone();
    if let Some(r) = review.as_object_mut() {
        r.remove("replies");
        r.remove("fixes");
    }
    // What the push did, for submit.json: the commits it made, or why GitHub refused it.
    let mut pushed = Value::Null;
    if let Some(t) = &target {
        let unclaim = || fs::remove_file(run.join("submit.json"));
        let (to, branch) = (
            t["repo"].as_str().unwrap_or_default(),
            t["branch"].as_str().unwrap_or_default(),
        );
        let clone = crate::config::repo_clone(&repo);
        let outcome = match wont_push {
            Some(why) => Pushed::Refused(why),
            None => {
                // GitHub checks the review before anything is pushed, so a review it refuses
                // leaves the PR's branch as it was.
                if posts_review {
                    check_on_github(&repo, &pr, &review).inspect_err(|_| {
                        let _ = unclaim();
                    })?;
                }
                let patches: Vec<_> = fixes
                    .iter()
                    .zip(&patches)
                    .map(|(f, text)| (f.patch.as_path(), text.as_str()))
                    .collect();
                crate::push::push(&clone, head, &patches, to, branch).inspect_err(|_| {
                    let _ = unclaim();
                })?
            }
        };
        match outcome {
            Pushed::Rejected => {
                let _ = unclaim();
                let now = match crate::push::branch_head(&clone, to, branch) {
                    Some(now) => now,
                    None => gh::head(&repo, &pr)?,
                };
                return Err(new_commits(&now, "nothing pushed or posted")?);
            }
            Pushed::Refused(why) => {
                let without = concerns(&run, &result, &drafts, &[]);
                if event == "APPROVE" && !flags.approve_anyway && !without.is_empty() {
                    let _ = unclaim();
                    let listed: String = without.iter().map(|c| format!("  {c}\n")).collect();
                    return Err(refuse(
                        NOT_SAFE_EXIT,
                        format!(
                            "whooper-submit: nothing posted: GitHub refused the push of the fixes ({why}), and without them Whooper judges the PR not safe to approve:\n{listed}Press Approve anyway or Post as comment on the review's page, or pass --approve-anyway."
                        ),
                    ));
                }
                if let Some(comments) = review["comments"].as_array_mut() {
                    comments.extend(
                        request["fixes"]["if_refused"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
                println!("couldn't push the fixes ({why}); each posts with its comment instead");
                pushed = json!({"refused": why});
            }
            Pushed::Done { head: new, commits } => {
                at_pushed_head(&mut review, &clone, head, &new, &commits);
                println!(
                    "pushed {} to {to} branch {branch}",
                    fsx::plural(commits.len(), "commit", "commits")
                );
                pushed = json!({"head": new, "commits": commits.iter().zip(&fixes).map(|((sha, subject), f)| json!({"sha": sha, "subject": subject, "comment": f.comment})).collect::<Vec<_>>()});
            }
        }
    }
    let replies = request["replies"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(&replies)
        .map(|(posted, (r, _))| (answers(r), posted.clone()))
        .collect();
    post_review_and_replies(Posting {
        state,
        run: &run,
        repo: &repo,
        pr: &pr,
        request: &request,
        review: posts_review.then_some(&review),
        replies,
        fixes: pushed,
        post_only: false,
    })
}

/// review, the review a submit posts, as it posts at new, the head its push of the fixes made from
/// head: each comment on the head's side moved past the lines the fixes add or remove, as clone's
/// diff of the two says, its message ending with Pushed fixes: and a line for each of commits,
/// (short SHA, subject), and its commit_id new.
fn at_pushed_head(
    review: &mut Value,
    clone: &Path,
    head: &str,
    new: &str,
    commits: &[(String, String)],
) {
    // The remaining comments' lines, at the new head, which the fixes may have moved.
    let changes = crate::push::changes(clone, head, new);
    for c in review["comments"].as_array_mut().into_iter().flatten() {
        if c["side"] != "LEFT" {
            let path = c["path"].as_str().unwrap_or_default().to_string();
            let line = c["line"].as_i64().unwrap_or_default();
            c["line"] = json!(crate::push::moved_line(&changes, &path, line));
        }
    }
    let listed: String = commits
        .iter()
        .map(|(sha, subject)| format!("\n- {sha} {subject}"))
        .collect();
    let body = review["body"]
        .as_str()
        .unwrap_or_default()
        .trim_end()
        .to_string();
    let gap = if body.is_empty() { "" } else { "\n\n" };
    review["body"] = json!(format!("{body}{gap}Pushed fixes:{listed}"));
    review["commit_id"] = json!(new);
}

/// Creates review, the review a submit with fixes posts, as it stands at the PR's head before the push,
/// as a pending review that only the user sees, then deletes it: GitHub refuses there what it would
/// refuse once the fixes are pushed, such as a comment on a line outside the diff, while nothing is
/// pushed yet. Fails, pushing nothing, when GitHub refuses it or the pending review can't be deleted,
/// which would keep GitHub from taking the review the submit posts.
fn check_on_github(repo: &str, pr: &str, review: &Value) -> Result<()> {
    fsx::progress("Checking the review with GitHub");
    let draft = gh::create_pending_review(repo, pr, review).map_err(|printed| {
        Exit::new(
            1,
            format!(
                "whooper-submit: nothing pushed or posted: GitHub refused the review:\n{printed}"
            ),
        )
    })?;
    let id = draft["id"].as_i64().unwrap_or_default();
    if let Err(printed) = gh::delete_pending_review(repo, pr, id) {
        fail!(
            "whooper-submit: nothing pushed or posted: couldn't delete the draft review Whooper made to check this one, so it stays on GitHub as your pending review; delete it on the PR's page, then submit again:\n{printed}"
        );
    }
    Ok(())
}

/// Whether gh's error output says GitHub answered with a refusal (HTTP 4xx), so it took nothing; any
/// other failure, as an HTTP 5xx, a timeout, or a dropped connection, may come after GitHub took the
/// request.
fn refused(printed: &str) -> bool {
    printed.match_indices("(HTTP 4").any(|(at, _)| {
        let rest = &printed.as_bytes()[at + "(HTTP 4".len()..];
        rest.len() >= 3 && rest[..2].iter().all(u8::is_ascii_digit) && rest[2] == b')'
    })
}

/// Reverts the fixes a submit pushed, as pushed (submit.json's fixes) from request's head to request's
/// branch (push::revert), and carries run's review forward to the revert commit, whose PR change is the
/// one it reviewed unless the author changed the branch meanwhile (rebase::carry_forward), so the
/// submit can run again; the revert commit's SHA, or why it couldn't revert.
fn revert_fixes(
    state: &Path,
    run: &Path,
    repo: &str,
    request: &Value,
    pushed: &Value,
) -> std::result::Result<String, String> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let commits: Vec<(String, String)> = pushed["commits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (text(&c["sha"]), text(&c["subject"])))
        .collect();
    let sha = crate::push::revert(
        &crate::config::repo_clone(repo),
        &text(&request["commit_id"]),
        &text(&pushed["head"]),
        &commits,
        &text(&request["fixes"]["repo"]),
        &text(&request["fixes"]["branch"]),
    )?;
    let mut item = read_object(&run.join("run.json")).unwrap_or_default();
    item.insert("head_sha".into(), json!(sha));
    let moves = [crate::rebase::Move {
        run: run.to_path_buf(),
        item,
    }];
    let _ = crate::rebase::carry_forward(state, &moves, "submit");
    Ok(sha)
}

/// What post_review_and_replies posts and records in submit.json.
struct Posting<'a> {
    state: &'a Path,
    run: &'a Path,
    repo: &'a str,
    pr: &'a str,
    /// The request the user confirmed, which submit.json keeps.
    request: &'a Value,
    /// The review to post; None for a comment with nothing in it, which posts only its replies.
    review: Option<&'a Value>,
    /// Each thread reply as the request has it, with what it answers, as messages name it.
    replies: Vec<(String, Value)>,
    /// What the push of the fixes did, as submit.json's fixes; null without one.
    fixes: Value,
    /// Whether whooper submit --post-only posts the review a submit saved after it pushed the fixes.
    post_only: bool,
}

/// Posts the review, then each reply, and marks submit.json posted with GitHub's answers. When the
/// review fails to post after the fixes were pushed, submit.json stays saying posting, with GitHub's
/// answer, which keeps a second submit from pushing them again; any other failure to post anything
/// deletes it, so the review can be submitted again.
fn post_review_and_replies(p: Posting) -> Result<()> {
    let (run, repo, pr, request) = (p.run, p.repo, p.pr, p.request);
    let response = match p.review {
        Some(review) => {
            fsx::progress("Posting the review");
            match gh::post_review(repo, pr, review) {
                Ok(response) => response,
                Err(printed) if !p.fixes["head"].is_null() => {
                    // A submit's push goes with its review: one commit undoes the fixes, and the
                    // submit is as if it never ran, its fixes still included.
                    let reverted = match (p.post_only, refused(&printed)) {
                        (true, _) => Err("--post-only posts fixes an earlier submit pushed".to_string()),
                        (false, false) => Err(
                            "GitHub's answer didn't arrive, so the review may have posted with them".to_string(),
                        ),
                        (false, true) => revert_fixes(p.state, run, repo, request, &p.fixes),
                    };
                    if let Ok(sha) = reverted {
                        let _ = fs::remove_file(run.join("submit.json"));
                        fail!(
                            "whooper-submit: GitHub refused the review after the fixes were pushed, so Whooper reverted the fixes with commit {}; the PR's files are as they were, and the fixes are still included, so you can submit again once GitHub's answer is dealt with:\n{printed}",
                            &sha[..sha.len().min(12)]
                        )
                    }
                    let error = match (&reverted, p.post_only) {
                        (Err(why), false) => {
                            format!("{}\n\nCouldn't revert the fixes: {why}", printed.trim())
                        }
                        _ => printed.trim().to_string(),
                    };
                    // The commits are on the PR, so submit.json stays, saying posting, which keeps a second
                    // submit from pushing them again; with GitHub's answer, which the page shows.
                    let claim = json!({"status": "posting", "request": request, "fixes": p.fixes, "error": error});
                    eevee_os::fs::write_atomic(
                        &run.join("submit.json"),
                        fsx::pretty(&claim).as_bytes(),
                        0o600,
                    )?;
                    let run_id = fsx::name_of(run);
                    let why = match reverted {
                        Err(why) if !p.post_only => {
                            format!(", and Whooper couldn't revert them ({why})")
                        }
                        _ => String::new(),
                    };
                    fail!(
                        "whooper-submit: pushed the fixes, but posting the review failed{why}; check the PR, then post the review with bin/whooper submit {run_id} --post-only, or post it on GitHub by hand and record that with bin/whooper submit {run_id} --posted-by-hand; submitting again would push the fixes twice:\n{printed}"
                    )
                }
                Err(printed) => {
                    let _ = fs::remove_file(run.join("submit.json"));
                    fail!(
                        "whooper-submit: posting failed; unless GitHub answered with an error, check the PR before submitting again:\n{printed}"
                    )
                }
            }
        }
        None => Value::Null,
    };
    let posts_review = p.review.is_some();
    let replies = &p.replies;
    // The replies post one by one after the review; the first that fails stops the rest, and
    // submit.json says which posted. A posted retraction then resolves its thread; one that fails is
    // reported, not retried, since the retraction is on GitHub.
    let mut posted_replies = vec![];
    let mut failed = None;
    let mut unresolved = vec![];
    for (i, (what, r)) in replies.iter().enumerate() {
        fsx::progress(&format!("Posting reply {} of {}", i + 1, replies.len()));
        let body = r["body"].as_str().unwrap_or_default();
        let answer = match r["issue_comment"] == true {
            true => gh::post_issue_comment(repo, pr, body),
            false => gh::post_reply(repo, pr, r["comment_id"].as_i64().unwrap_or_default(), body),
        };
        match answer {
            Ok(answer) => posted_replies.push(answer),
            Err(printed) => {
                failed = Some((what.clone(), printed));
                break;
            }
        }
        // A retraction names the thread it resolves, null when Whooper has no node ID for it.
        if let Some(thread) = r.get("resolve_thread") {
            let resolved = match thread.as_str() {
                Some(thread) => gh::resolve_thread(thread),
                None => Err("Whooper has no node ID for its thread".into()),
            };
            if let Err(why) = resolved {
                unresolved.push((what.clone(), why));
            }
        }
    }
    if let Some((what, printed)) = &failed
        && !posts_review
        && posted_replies.is_empty()
    {
        let _ = fs::remove_file(run.join("submit.json"));
        fail!(
            "whooper-submit: posting the reply to {what} failed; unless GitHub answered with an error, check the PR before submitting again:\n{printed}"
        )
    }
    let mut posted = json!({"status": "posted", "request": request, "response": response});
    if !replies.is_empty() {
        posted["replies"] = json!(posted_replies);
    }
    if !unresolved.is_empty() {
        posted["unresolved"] = unresolved
            .iter()
            .map(|(what, why)| json!({"thread_of": what, "error": why}))
            .collect();
    }
    if !p.fixes.is_null() {
        posted["fixes"] = p.fixes;
    }
    if p.post_only {
        posted["posted_after_fixes"] = json!(true);
    }
    eevee_os::fs::write_atomic(
        &run.join("submit.json"),
        fsx::pretty(&posted).as_bytes(),
        0o600,
    )?;
    if posts_review {
        println!(
            "posted the review: {}",
            response["html_url"].as_str().unwrap_or_default()
        );
    }
    for answer in &posted_replies {
        println!(
            "posted a reply: {}",
            answer["html_url"].as_str().unwrap_or_default()
        );
    }
    let unresolved: String = unresolved
        .iter()
        .map(|(what, why)| format!("\nposted the retraction of {what}, but resolving its thread failed; resolve it on GitHub by hand: {}", why.trim()))
        .collect();
    if let Some((what, printed)) = failed {
        let left = replies.len() - posted_replies.len();
        fail!(
            "whooper-submit: posted {}, but posting the reply to {what} failed, so {} not posted; post {} on GitHub by hand:\n{printed}{unresolved}",
            if posts_review {
                "the review"
            } else {
                "the replies before it"
            },
            fsx::plural(left, "reply is", "replies are"),
            if left == 1 { "it" } else { "them" }
        )
    }
    if !unresolved.is_empty() {
        fail!("whooper-submit: {}", unresolved.trim_start())
    }
    Ok(())
}

/// An exclusive flock on run, which --post-only and --posted-by-hand hold while they read and rewrite
/// submit.json, so of two at once, as two confirmed presses of Post review…, only one posts.
fn hold_claim(run: &Path) -> Result<crate::lock::Flock> {
    match crate::lock::try_exclusive(run)? {
        Some(held) => Ok(held),
        None => fail!(
            "whooper-submit: nothing posted: another --post-only or --posted-by-hand of {} is running; check the PR once it ends",
            run.display()
        ),
    }
}

/// submit.json of a submit that pushed the fixes and then failed to post the review, so it still says
/// posting (status.rs's unposted), which flag acts on. Refuses any other, such as one a submit is
/// still writing before its push.
fn stuck_claim(run: &Path, flag: &str) -> Result<Object> {
    let Some(claim) = read_object(&run.join("submit.json")) else {
        fail!(
            "whooper-submit: {flag} acts on a submit that did not finish, and {} has none: it has no submit.json, or one that cannot be read",
            run.display()
        )
    };
    if str_of(&claim, "status") != Some("posting") {
        fail!(
            "whooper-submit: {flag} acts on a submit that did not finish, and {} was already submitted; see its submit.json",
            run.display()
        );
    }
    if claim
        .get("fixes")
        .and_then(|f| f["head"].as_str())
        .is_none()
    {
        fail!(
            "whooper-submit: nothing done: {flag} acts on a review whose submit pushed the fixes and then failed to post it, and the submit of {} pushed none: it may still be posting, or it stopped before it pushed; check the PR",
            run.display()
        );
    }
    Ok(claim)
}

/// whooper submit --post-only: posts the review that a submit saved in submit.json once it pushed the
/// fixes and GitHub refused the review, at the head the push made and as that submit would have posted
/// it, then its thread replies, pushing nothing. An approval of the user's own PR, which GitHub refuses,
/// posts as a comment. --print writes the review and replies to submit-request.json and prints their
/// fingerprint, and --expect posts only that request, as for a submit. A review that fails to post
/// again leaves submit.json saying posting, with GitHub's new answer.
pub fn post_only(
    state: &Path,
    run_id: &str,
    login: &str,
    print: bool,
    expect: Option<&str>,
) -> Result<()> {
    let (run, item) = open_run(state, run_id)?;
    let (repo, pr) = (
        str_of(&item, "repo").unwrap_or_default().to_string(),
        item["pr"].to_string(),
    );
    let _held = hold_claim(&run)?;
    let claim = stuck_claim(&run, "--post-only")?;
    let Some(mut request) = claim.get("request").filter(|r| r.is_object()).cloned() else {
        fail!(
            "whooper-submit: nothing posted: the submit.json of {} has no review to post; check the PR",
            run.display()
        )
    };
    let fixes = claim.get("fixes").cloned().unwrap_or_default();
    let head = request["commit_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let new = fixes["head"].as_str().unwrap_or_default();
    let commits: Vec<(String, String)> = fixes["commits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let text = |key: &str| c[key].as_str().unwrap_or_default().to_string();
            (text("sha"), text("subject"))
        })
        .collect();
    let clone = crate::config::repo_clone(&repo);
    // The fixes' commits are on no branch of the clone, so git may have pruned them since the push.
    crate::push::fetch_missing(&clone, &[&head, new]);
    let mut review = request.clone();
    if let Some(r) = review.as_object_mut() {
        r.remove("replies");
        r.remove("fixes");
    }
    at_pushed_head(&mut review, &clone, &head, new, &commits);
    let mut said = vec![format!(
        "posts the review the submit saved when it pushed the fixes, at their head {}, and pushes nothing",
        &new[..new.len().min(12)]
    )];
    if review["event"] == "APPROVE" && own_pr(&run, login) {
        review["event"] = json!("COMMENT");
        request["event"] = json!("COMMENT");
        said.push(format!(
            "posts it as a comment, since GitHub doesn't let you approve your own pull request, and {login} wrote this one"
        ));
    }
    let posted_replies = request["replies"].as_array().cloned().unwrap_or_default();
    let mut shown = review.clone();
    if !posted_replies.is_empty() {
        shown["replies"] = json!(posted_replies);
        said.push(format!(
            "then posts {}",
            fsx::plural(posted_replies.len(), "reply", "replies")
        ));
    }
    // As for a submit, the fingerprint names these exact bytes.
    let text = fsx::pretty(&shown);
    let fingerprint = confirm::fingerprint(&text);
    if let Some(expect) = expect {
        expected(&run, REQUEST_FILE, &text, expect, "whooper-submit", || {
            format!(
                "whooper-submit: nothing posted: the review changed since --print showed it, so its fingerprint is now {fingerprint}, not {expect}. Run with --print to show it again."
            )
        })?;
    }
    let request_file = run.join(REQUEST_FILE);
    eevee_os::fs::write_atomic(&request_file, text.as_bytes(), 0o600)?;
    if print {
        println!(
            "printed the request to {}; nothing posted",
            request_file.display()
        );
        for line in &said {
            println!("{line}");
        }
        println!("fingerprint: {fingerprint}");
        return Ok(());
    }
    // A reply to the review message posts as a comment in the PR's conversation.
    let replies = posted_replies
        .into_iter()
        .map(|r| {
            let what = match r["issue_comment"] == true {
                true => "your review message".to_string(),
                false => format!("your comment {}", r["comment_id"]),
            };
            (what, r)
        })
        .collect();
    post_review_and_replies(Posting {
        state,
        run: &run,
        repo: &repo,
        pr: &pr,
        request: &request,
        review: Some(&review),
        replies,
        fixes,
        post_only: true,
    })
}

/// whooper submit --posted-by-hand: records that the user posted on GitHub the review of a submit that
/// did not finish, as one whose push of the fixes went through and whose review GitHub refused: it marks
/// submit.json posted, by hand, so the review no longer waits on them and no submit runs again.
pub fn posted_by_hand(state: &Path, run_id: &str) -> Result<()> {
    let (run, _) = open_run(state, run_id)?;
    let _held = hold_claim(&run)?;
    let mut claim = stuck_claim(&run, "--posted-by-hand")?;
    claim.insert("status".into(), json!("posted"));
    claim.insert("by_hand".into(), json!(true));
    eevee_os::fs::write_atomic(
        &run.join("submit.json"),
        fsx::pretty(&Value::Object(claim)).as_bytes(),
        0o600,
    )?;
    println!(
        "recorded that you posted the review of {run_id} on GitHub yourself; Whooper won't submit it again"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_http_4xx_counts_as_githubs_refusal() {
        assert!(refused("gh: Unprocessable Entity (HTTP 422)\n{}"));
        assert!(refused("gh: Forbidden (HTTP 403)"));
        assert!(!refused("gh: Bad Gateway (HTTP 502)"));
        assert!(!refused(
            "Post \"https://api.github.com/...\": dial tcp: i/o timeout"
        ));
        assert!(!refused("(HTTP 4)"));
    }

    #[test]
    fn of_two_post_onlys_at_once_the_second_refuses_until_the_first_ends() {
        let run = tempfile::tempdir().unwrap();
        let first = hold_claim(run.path()).unwrap();
        let second = hold_claim(run.path()).err().unwrap();
        assert!(second.message.contains("is running"), "{}", second.message);
        drop(first);
        assert!(hold_claim(run.path()).is_ok());
    }

    #[test]
    fn a_handle_in_prose_is_a_mention_and_an_email_or_a_path_is_none() {
        assert_eq!(
            mentions(
                "cc @alice and @example-org/orders-team, not alice@example.com or src/@types/x"
            ),
            ["@alice", "@example-org/orders-team"]
        );
        // A real draft's package name, written in plain text, still counts until gh says no team has it.
        assert_eq!(
            mentions("The app shell and @example-org/components only ship `@font-face` rules"),
            ["@example-org/components"]
        );
    }

    #[test]
    fn a_handle_in_an_inline_code_span_is_none() {
        assert_eq!(
            mentions("`@example-org/components` and ``a ` @bob`` ship it"),
            Vec::<String>::new()
        );
        // A run of two backticks closes only at the next run of two, so a single one inside is code.
        assert_eq!(mentions("``@a`b`` then @carol"), ["@carol"]);
        // Backticks with no closing run, or escaped, are text.
        assert_eq!(mentions("a ` then @dana"), ["@dana"]);
        assert_eq!(mentions(r"\`@erin\`"), ["@erin"]);
        // A span ends with its paragraph.
        assert_eq!(mentions("`open\n\n@frank`"), ["@frank"]);
        assert_eq!(mentions("`spans\na line @gus`"), Vec::<String>::new());
    }

    #[test]
    fn a_handle_in_a_fenced_or_indented_code_block_is_none() {
        let fenced =
            "Run:\n```ts\nimport x from \"@example-org/components\";\n```\nthen ask @hana.";
        assert_eq!(mentions(fenced), ["@hana"]);
        let tildes = "~~~~\n@ivan\n~~~\nstill code @jo\n~~~~\n@kim";
        assert_eq!(mentions(tildes), ["@kim"]);
        // A fence nobody closes runs to the end.
        assert_eq!(mentions("```\n@lee"), Vec::<String>::new());
        let indented = "Like this:\n\n    @decorator\n    def f(): pass\n\nthanks @max";
        assert_eq!(mentions(indented), ["@max"]);
        // An indented line can't start code inside a paragraph, and is a list item's text.
        assert_eq!(mentions("Text\n    @ned"), ["@ned"]);
        assert_eq!(mentions("- item\n\n    @olga owns it"), ["@olga"]);
    }
}
