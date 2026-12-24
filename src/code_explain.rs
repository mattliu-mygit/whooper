//! whooper explain-code: explains one changed function, or one hunk, of a finished review, on the
//! page's click, with the AI [jobs] rewrite_places names, on the agent's ask model: what the code does for
//! its caller or user, what the PR changed in it and why, who calls it and what the change does there,
//! and two or three questions to ask next.
//!
//! Whooper checks out the review's head read-only (src/ask_trees.rs) before the agent starts, so the
//! agent reads the code the diff shows with its file tools and runs no command. Each explanation is
//! saved in the run's folder as code-explain/<key>.json, key a hash of the file, the function's name,
//! and the head, so asking again shows the saved one at once. The record says explaining, explained,
//! failed, or stopped, and whooper show reads it as interrupted once the process it names is gone. The
//! prompt, transcript, and error output sit beside it as code-explain/<key>.*, and while a Claude or
//! Codex agent works, code-explain/<key>.steps.txt holds one line per tool it called.

use eevee_os::signals;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};
use crate::proc::{self, Ended};

const TAG: &str = "whooper-explain-code";
const USAGE: &str = "usage: whooper explain-code <run-id> --file <path> --name <name> --lines <first>-<last>, or whooper explain-code <run-id> --file <path> --name <name> --stop";

/// How long a stop waits for the explanation it signalled to save its record before it kills it:
/// the run stops its agent's process tree within 6 seconds (proc::stop_tree), then writes the record.
/// proc::give_up_after scales it in the tests.
const STOP_WAIT: Duration = Duration::from_secs(8);
/// The folder of a run's explanations.
pub(crate) const FOLDER: &str = "code-explain";
/// The longest name the page sends, such as `(*Store).Get`, `lines 40–58`, or a test's title,
/// which can run to a few hundred characters (page/src/regions.ts).
const MAX_NAME: usize = 500;
/// The longest name of a caller an explanation keeps, such as `(*Store).Get`.
const MAX_CALLER_NAME: usize = 120;
/// The most callers and questions an explanation keeps.
const MAX_CALLERS: usize = 6;
const MAX_QUESTIONS: usize = 3;
/// The longest each part may be, in characters.
const MAX_PART: usize = 900;
const MAX_EFFECT: usize = 400;
const MAX_QUESTION: usize = 200;
/// The most callers from connections.json the prompt lists.
const MAX_FOUND: usize = 15;

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("{TAG}: {}", message.into()))
}

/// What the page asked to explain: a file of the review's diff, the function's name as the page's
/// outline finds it or "lines a–b" for a hunk, and its lines in the head.
struct Unit {
    path: String,
    name: String,
    start: i64,
    end: i64,
}

/// whooper explain-code <run-id> --file <path> --name <name> --lines <first>-<last>: explains that
/// code of a finished review and prints a line saying so; a saved explanation of the same file, name,
/// and head prints at once without running the agent. --stop, with --file and --name, stops one that
/// runs, which keeps no explanation.
pub fn explain_code(args: &[String]) -> Result<()> {
    let (mut run_id, mut path, mut name, mut lines, mut stop) = (None, None, None, None, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().cloned().ok_or_else(|| die(USAGE));
        match arg.as_str() {
            "--file" => path = Some(value()?),
            "--name" => name = Some(value()?),
            "--lines" => lines = Some(value()?),
            "--stop" => stop = true,
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(die(USAGE)),
        }
    }
    let (Some(run_id), Some(path), Some(name)) = (run_id, path, name) else {
        return Err(die(USAGE));
    };
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.contains('\n') {
        return Err(die(format!(
            "--name takes one line of at most {MAX_NAME} characters"
        )));
    }
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, &run_id, TAG)?;
    let Some(ran) = fsx::read_object(&run.join("run.json")) else {
        return Err(die(format!(
            "{run_id} has no run.json, so it has no code to explain"
        )));
    };
    let head = fsx::str_of(&ran, "head_sha")
        .unwrap_or_default()
        .to_string();
    let record = record_path(&run, &path, &name, &head);
    if stop {
        if lines.is_some() {
            return Err(die("--stop takes no --lines"));
        }
        println!("{}", stop_explaining(&run, &record)?);
        return Ok(());
    }
    let Some((start, end)) = lines.as_deref().and_then(parse_lines) else {
        return Err(die("--lines takes <first>-<last>, such as 40-59"));
    };
    let patch = fsx::read_text(&run.join("diff.patch")).unwrap_or_default();
    if !crate::diff::diff_files(&patch)
        .iter()
        .any(|f| f.path == path && !f.deleted)
    {
        return Err(die(format!(
            "{path} is not a file the review's diff changes and keeps"
        )));
    }
    let unit = Unit {
        path,
        name,
        start,
        end,
    };
    signals::catch();
    let line = explain(&whooper, &run, &run_id, &ran, &head, &record, &unit, &patch)?;
    println!("{line}");
    Ok(())
}

fn parse_lines(text: &str) -> Option<(i64, i64)> {
    let (a, b) = text.split_once('-')?;
    let (a, b) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
    (a >= 1 && b >= a).then_some((a, b))
}

/// The record of the explanation of name in path at head: code-explain/<key>.json in the run's folder.
fn record_path(run: &Path, path: &str, name: &str, head: &str) -> PathBuf {
    let digest = Sha256::digest(format!("{path}\0{name}\0{head}").as_bytes());
    let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    run.join(FOLDER).join(format!("{key}.json"))
}

/// The prefix of a record's other files: its path without .json.
fn prefix_of(record: &Path) -> PathBuf {
    record.with_extension("")
}

fn with_suffix(prefix: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", prefix.display()))
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// One record as whooper show reads it: interrupted when it says explaining but the process it
/// names is gone, and while it works, `steps`, what its agent did so far (Claude's and Codex's only).
fn read_one(path: &Path) -> Option<Value> {
    let mut record = fsx::read_json(path)?;
    let working = record["status"] == "explaining";
    let live = record["pid"]
        .as_i64()
        .is_some_and(|pid| crate::lock::runs(pid, TAG));
    let object = record.as_object_mut()?;
    if working && !live {
        object.insert("status".into(), json!("interrupted"));
    } else if working
        && let Some(text) = fsx::read_text(&with_suffix(&prefix_of(path), ".steps.txt"))
        && !text.is_empty()
    {
        object.insert("steps".into(), json!(text.lines().collect::<Vec<_>>()));
    }
    Some(record)
}

/// Every explanation of the review in run, oldest first, as whooper show lists them.
pub fn records(run: &Path) -> Vec<Value> {
    let mut all: Vec<Value> = fsx::entries(&run.join(FOLDER))
        .iter()
        .filter(|p| {
            // Only the records, <16 hex digits>.json, not the agent's own files beside them.
            fsx::name_of(p)
                .strip_suffix(".json")
                .is_some_and(|key| key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .filter_map(|p| read_one(p))
        .filter(|r| r.get("path").is_some())
        .collect();
    all.sort_by(|a, b| {
        let at = |r: &Value| r["started_at"].as_str().unwrap_or_default().to_string();
        at(a).cmp(&at(b))
    });
    all
}

fn write_record(path: &Path, record: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(eevee_os::fs::write_atomic(
        path,
        fsx::pretty(record).as_bytes(),
        0o600,
    )?)
}

/// Runs the agent on unit and saves its explanation, or prints the saved one.
#[allow(clippy::too_many_arguments)]
fn explain(
    whooper: &Whooper,
    run: &Path,
    run_id: &str,
    ran: &fsx::Object,
    head: &str,
    record: &Path,
    unit: &Unit,
    patch: &str,
) -> Result<String> {
    let agent = whooper.agent("rewrite_places");
    if crate::agent::Agent::from_name(&agent).is_none() {
        return Err(die(format!(
            "{} ran on {agent}, which Whooper cannot run",
            run.display()
        )));
    }
    let started = fsx::utc_stamp();
    // The check and the claim go under the run folder's lock, so of two clicks only one runs the agent.
    {
        let _held = crate::lock::folder(run)?;
        if let Some(old) = read_one(record) {
            match old["status"].as_str() {
                Some("explained") => {
                    return Ok(format!(
                        "Explained {} at {} before; this is the saved explanation.",
                        unit.name,
                        short(old["head"].as_str().unwrap_or_default())
                    ));
                }
                Some("explaining") => {
                    return Err(die(format!(
                        "{} is already being explained, by process {}",
                        unit.name, old["pid"]
                    )));
                }
                _ => {}
            }
        }
        if let Some(pid) = crate::status::running_runs(&whooper.state).get(run_id) {
            return Err(die(format!(
                "the review is still running, in process {pid}; explain its code once it ends"
            )));
        }
        write_record(
            record,
            &json!({"status": "explaining", "path": unit.path, "name": unit.name,
                    "lines": [unit.start, unit.end], "head": head, "agent": agent,
                    "pid": std::process::id(), "started_at": started}),
        )?;
    }
    let prefix = prefix_of(record);
    let marker = with_suffix(&prefix, ".stop");
    let _ = fs::remove_file(&marker);
    let outcome = write_explanation(whooper, run, ran, head, &agent, &prefix, unit, patch);
    let stopped_by_user =
        matches!(&outcome, Err(e) if e.code == proc::stopped().code) && marker.is_file();
    let _ = fs::remove_file(with_suffix(&prefix, ".steps.txt"));
    let mut saved = json!({"path": unit.path, "name": unit.name, "lines": [unit.start, unit.end],
                           "head": head, "agent": agent, "started_at": started, "ended_at": fsx::utc_stamp()});
    match &outcome {
        Ok((explanation, problems)) => {
            saved["status"] = json!("explained");
            saved["explanation"] = explanation.clone();
            if !problems.is_empty() {
                saved["problems"] = json!(problems);
            }
        }
        Err(_) if stopped_by_user => saved["status"] = json!("stopped"),
        // Another signal leaves the record explaining, which whooper show reads as interrupted once
        // this process is gone.
        Err(e) if e.code == proc::stopped().code => return Err(proc::stopped()),
        Err(e) => {
            saved["status"] = json!("failed");
            saved["error"] = json!(
                e.message
                    .strip_prefix(&format!("{TAG}: "))
                    .unwrap_or(&e.message)
            );
        }
    }
    write_record(record, &saved)?;
    let _ = fs::remove_file(&marker);
    if stopped_by_user {
        return Err(die("stopped; no explanation was saved"));
    }
    outcome.map(|(_, problems)| {
        let mut line = format!("Explained {} at {}.", unit.name, short(head));
        if !problems.is_empty() {
            line.push_str(&format!(" Left out {}.", problems.join("; ")));
        }
        line
    })
}

/// Checks out the head, runs the agent, and returns the explanation it wrote that keeps the rules,
/// with each part Whooper left out and why.
#[allow(clippy::too_many_arguments)]
fn write_explanation(
    whooper: &Whooper,
    run: &Path,
    ran: &fsx::Object,
    head: &str,
    agent: &str,
    prefix: &Path,
    unit: &Unit,
    patch: &str,
) -> Result<(Value, Vec<String>)> {
    let repo = fsx::str_of(ran, "repo").unwrap_or_default();
    let tree = crate::ask_read::clone_of(repo)
        .and_then(|clone| crate::ask_trees::checkout(repo, &clone, head))
        .map(|(tree, _)| tree)
        .map_err(|e| e.message.clone());
    let file_patch = crate::diff::files_named(patch, &HashSet::from([unit.path.clone()]));
    let callers = found_callers(run, unit);
    let prompt = crate::prompt::explain_code(
        whooper,
        &crate::prompt::CodeToExplain {
            run,
            repo,
            pr: ran.get("pr").and_then(Value::as_i64).unwrap_or_default(),
            head,
            tree: tree.as_ref().map(PathBuf::as_path).map_err(String::as_str),
            path: &unit.path,
            name: &unit.name,
            start: unit.start,
            end: unit.end,
            patch: &file_patch,
            callers: &callers,
        },
    )?;
    let text = read_agent(whooper, agent, run, prefix, TAG, &prompt)?;
    let answer = json_in(&text).map_err(die)?;
    check(&answer, tree.as_deref().ok()).map_err(die)
}

/// The callers connections.json found for the unit: each line "<name> at <path>:<line> (<how>)".
fn found_callers(run: &Path, unit: &Unit) -> Vec<String> {
    let Some(graph) = fsx::read_json(&run.join("connections.json")) else {
        return Vec::new();
    };
    let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
    let ours: HashSet<&str> = nodes
        .iter()
        .filter(|n| {
            n["path"] == unit.path.as_str()
                && n["change"] != "unchanged"
                && (n["name"] == unit.name.as_str()
                    || n["line"]
                        .as_i64()
                        .is_some_and(|l| l >= unit.start && l <= unit.end))
        })
        .filter_map(|n| n["id"].as_str())
        .collect();
    let mut seen = HashSet::new();
    graph["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["to"].as_str().is_some_and(|to| ours.contains(to)))
        .filter_map(|e| {
            let from = nodes.iter().find(|n| n["id"] == e["from"])?;
            let line = format!(
                "{} {} it, at {}:{} (found by {})",
                from["name"].as_str()?,
                e["kind"].as_str().unwrap_or("calls"),
                from["path"].as_str()?,
                from["line"],
                e["found_by"]
                    .as_str()
                    .unwrap_or("name search")
                    .replace('_', " ")
            );
            seen.insert(line.clone()).then_some(line)
        })
        .take(MAX_FOUND)
        .collect()
}

/// A part of the answer that is text of at most max characters, trimmed; None when it is missing or
/// empty, and why when it is too long.
fn text_of(value: &Value, max: usize) -> std::result::Result<Option<String>, String> {
    let Some(text) = value.as_str().map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > max {
        return Err(format!("it is over {max} characters"));
    }
    Ok(Some(text.to_string()))
}

/// The explanation the answer holds, each caller and question that breaks a rule left out with why;
/// fails without a `does` that keeps the rules. With the head's checkout, a caller's file must be in
/// it and its line within the file.
fn check(answer: &Value, tree: Option<&Path>) -> std::result::Result<(Value, Vec<String>), String> {
    let does = text_of(&answer["does"], MAX_PART)
        .map_err(|e| format!("the explanation's `does` breaks a rule: {e}"))?
        .ok_or("the agent's answer has no `does`")?;
    let mut problems = Vec::new();
    let changed = match text_of(&answer["changed"], MAX_PART) {
        Ok(changed) => changed,
        Err(e) => {
            problems.push(format!("`changed`: {e}"));
            None
        }
    };
    let mut callers = Vec::new();
    for (i, caller) in answer["callers"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let at = format!("caller {}", i + 1);
        if callers.len() == MAX_CALLERS {
            problems.push(format!("{at}: more than {MAX_CALLERS} callers"));
            continue;
        }
        let path = caller["path"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches("./");
        let line = caller["line"].as_i64().unwrap_or(0);
        let name = text_of(&caller["name"], MAX_CALLER_NAME);
        let effect = text_of(&caller["effect"], MAX_EFFECT);
        let reason = if path.is_empty()
            || path.starts_with('/')
            || Path::new(path)
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            Some("its path is not a file of the repository".to_string())
        } else if line < 1 {
            Some("it has no line".to_string())
        } else if !matches!(name, Ok(Some(_))) || !matches!(effect, Ok(Some(_))) {
            Some("it needs a name and an effect of a fitting length".to_string())
        } else if let Some(tree) = tree {
            match fs::read_to_string(tree.join(path)) {
                Err(_) => Some(format!("{path} is not in the head")),
                Ok(text) if text.lines().count() < line as usize => {
                    Some(format!("{path} has no line {line}"))
                }
                Ok(_) => None,
            }
        } else {
            None
        };
        match reason {
            Some(reason) => problems.push(format!("{at}: {reason}")),
            None => callers.push(json!({"path": path, "line": line,
                                        "name": name.unwrap().unwrap(),
                                        "effect": effect.unwrap().unwrap()})),
        }
    }
    let mut questions = Vec::new();
    for (i, question) in answer["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        match text_of(question, MAX_QUESTION) {
            Ok(Some(q)) if questions.len() < MAX_QUESTIONS => questions.push(json!(q)),
            Ok(Some(_)) => problems.push(format!(
                "question {}: more than {MAX_QUESTIONS} questions",
                i + 1
            )),
            Ok(None) => problems.push(format!("question {}: it is empty", i + 1)),
            Err(e) => problems.push(format!("question {}: {e}", i + 1)),
        }
    }
    let mut explanation = json!({"does": does, "callers": callers, "questions": questions});
    if let Some(changed) = changed {
        explanation["changed"] = json!(changed);
    }
    Ok((explanation, problems))
}

/// whooper explain-code ... --stop: stops the explanation that runs, keeping none. It gets TERM, after a
/// marker that says the user stopped it, and is killed with its agent's process tree when it has not
/// saved its record ask::STOP_WAIT later.
fn stop_explaining(run: &Path, record: &Path) -> Result<String> {
    let prefix = prefix_of(record);
    let marker = with_suffix(&prefix, ".stop");
    let pid = {
        let _held = crate::lock::folder(run)?;
        let Some(now) = read_one(record) else {
            return Err(die("nothing explains that code"));
        };
        if now["status"] != "explaining" {
            return Err(die(format!(
                "the explanation is not running; it is {}",
                now["status"].as_str().unwrap_or("unknown")
            )));
        }
        let pid = now["pid"].as_i64().unwrap_or_default();
        eevee_os::fs::write_atomic(&marker, pid.to_string().as_bytes(), 0o600)?;
        pid
    };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let working = || fsx::read_json(record).is_some_and(|r| r["status"] == "explaining");
    let deadline = std::time::Instant::now() + proc::give_up_after(STOP_WAIT);
    while working() && crate::lock::runs(pid, TAG) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if working() {
        if crate::lock::runs(pid, TAG) {
            // The groups its agents lead, found before its SIGKILL gives them a new parent.
            let own = unsafe { libc::getpgid(pid as i32) };
            let mut groups: Vec<i32> = eevee_os::process::children(pid as u32)
                .into_iter()
                .map(|child| unsafe { libc::getpgid(child as i32) })
                .filter(|&group| group > 1 && group != own)
                .collect();
            groups.sort_unstable();
            groups.dedup();
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            for group in groups {
                proc::stop_tree(group);
            }
        }
        if let Some(mut now) = fsx::read_json(record).filter(|r| r["status"] == "explaining") {
            now["status"] = json!("stopped");
            now["ended_at"] = json!(fsx::utc_stamp());
            if let Some(fields) = now.as_object_mut() {
                fields.remove("pid");
            }
            write_record(record, &now)?;
        }
        let _ = fs::remove_file(with_suffix(&prefix, ".steps.txt"));
    }
    let _ = fs::remove_file(&marker);
    Ok("stopped the explanation; nothing was saved".into())
}

/// Runs agent on prompt_text with an ask's read-only tools, on its ask model, and
/// returns its answer. Its files go beside prefix: <prefix>.prompt.md, the transcript, the error
/// output, and while a Claude or Codex agent works, <prefix>.steps.txt, one line per tool it called.
/// tag starts its errors, such as whooper-explain-code.
fn read_agent(
    whooper: &Whooper,
    agent: &str,
    run: &Path,
    prefix: &Path,
    tag: &str,
    prompt_text: &str,
) -> Result<String> {
    let die = |message: String| Exit::new(1, format!("{tag}: {message}"));
    let with = |suffix: &str| PathBuf::from(format!("{}{suffix}", prefix.display()));
    let prompt = with(".prompt.md");
    eevee_os::fs::write_atomic(&prompt, prompt_text.as_bytes(), 0o600)?;
    let work = tempfile::tempdir()?;
    let answer = work.path().join("answer.md");
    // Claude's and Codex's transcripts name each tool the agent calls as it calls it; Devin's has
    // them only at the end.
    let streaming = crate::agent::streams(agent, false).then(|| {
        crate::streaming::Streaming::start(
            agent,
            with(".transcript.jsonl"),
            work.path().join("partial.md"),
            with(".steps.txt"),
            vec![run.to_path_buf()],
            Vec::new(),
        )
    });
    let env = vec![("WHOOPER_RUN".to_string(), run.display().to_string())];
    let minutes = whooper.limits.ask;
    let ended = crate::agent::run(
        whooper,
        agent,
        &crate::agent::Job::Read {
            prompt: &prompt,
            answer: &answer,
            prefix,
            run,
        },
        Duration::from_secs_f64(minutes * 60.0),
        None,
        &env,
    );
    if let Some(streaming) = streaming {
        streaming.stop();
    }
    let code = match ended? {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => {
            return Err(die(format!(
                "the agent passed its {}-minute limit, [ask] timeout_minutes; see {}.*",
                fsx::number(minutes),
                prefix.display()
            )));
        }
        Ended::Exited(code) => code,
    };
    let text = fsx::read_text(&answer).unwrap_or_default();
    if code != 0 || text.trim().is_empty() {
        return Err(die(format!(
            "the agent exited {code} without an answer; see {}.*",
            prefix.display()
        )));
    }
    Ok(text)
}

/// The JSON object in an agent's answer, around which it may have put a Markdown fence or a line of
/// text, or why there is none.
fn json_in(text: &str) -> std::result::Result<Value, String> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Err("the agent's answer holds no JSON object".into());
    };
    serde_json::from_str(&text[start..=end.max(start)])
        .map_err(|e| format!("the agent's answer is not JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(path: &str, line: i64) -> Value {
        json!({"path": path, "line": line, "name": "Page", "effect": "Shows the new column."})
    }

    #[test]
    fn check_keeps_the_parts_that_fit_and_says_why_it_left_out_the_rest() {
        let answer = json!({
            "does": "Draws one Evaluation's page.",
            "changed": "Adds a scorer column.",
            "callers": [caller("a.ts", 3), caller("../x.ts", 1), caller("b.ts", 0)],
            "questions": ["Why a column?", "", "What breaks?", "One more?", "Too many?"]
        });
        let (kept, problems) = check(&answer, None).unwrap();
        assert_eq!(kept["callers"], json!([caller("a.ts", 3)]));
        assert_eq!(
            kept["questions"],
            json!(["Why a column?", "What breaks?", "One more?"])
        );
        assert_eq!(kept["changed"], "Adds a scorer column.");
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(check(&json!({"changed": "x"}), None).is_err());
        assert!(check(&json!({"does": "x".repeat(MAX_PART + 1)}), None).is_err());
    }

    #[test]
    fn a_callers_name_keeps_its_own_short_limit() {
        let mut long = caller("a.ts", 3);
        long["name"] = json!("n".repeat(200));
        let answer = json!({"does": "x", "callers": [long]});
        let (kept, problems) = check(&answer, None).unwrap();
        assert_eq!(kept["callers"], json!([]));
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn a_caller_must_be_a_line_of_a_file_in_the_head() {
        let tree = tempfile::tempdir().unwrap();
        fs::write(tree.path().join("a.ts"), "1\n2\n3\n").unwrap();
        let answer = json!({"does": "x", "callers": [caller("a.ts", 3), caller("a.ts", 4), caller("b.ts", 1)]});
        let (kept, problems) = check(&answer, Some(tree.path())).unwrap();
        assert_eq!(kept["callers"], json!([caller("a.ts", 3)]));
        assert_eq!(
            problems,
            vec![
                "caller 2: a.ts has no line 4",
                "caller 3: b.ts is not in the head"
            ]
        );
    }

    #[test]
    fn a_record_is_named_by_its_file_name_and_head() {
        let run = Path::new("/r");
        let one = record_path(run, "a.go", "F", "abc");
        assert_eq!(one, record_path(run, "a.go", "F", "abc"));
        assert_ne!(one, record_path(run, "a.go", "F", "abd"));
        assert_ne!(one, record_path(run, "a.go", "G", "abc"));
        assert_eq!(fsx::name_of(&one).len(), "0123456789abcdef.json".len());
    }
}
