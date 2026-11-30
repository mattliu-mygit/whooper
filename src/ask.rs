//! whooper-ask: answers a question about a review with an agent that may read the review's record.

use std::path::{Path, PathBuf};

use crate::fsx;

/// whooper-ask's saved asks about the review in run, asks/1.json, asks/2.json, and so on, in
/// number order.
pub fn ask_files(run: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = fsx::entries(&run.join("asks"))
        .into_iter()
        .filter_map(|p| {
            let name = fsx::name_of(&p);
            let stem = name.strip_suffix(".json")?;
            if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((stem.parse().ok()?, p.clone()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

use std::fs;
use std::io::Write;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{AGENTS, Whooper};
use crate::fsx::{Exit, Result};
use crate::proc::{self, Ended};

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask: {}", message.into()))
}

/// How long an ask's record may say it is being answered before whooper show calls it interrupted
/// even while its process ID names a live whooper ask: a process that died and whose ID another ask
/// took since would otherwise keep it "asking". An ask stops itself at [ask] timeout_minutes, 10 by
/// default; a limit set above a day would need this raised.
const ASKING_AT_MOST: i64 = 24 * 60 * 60;

/// whooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]]
/// [--thread <n>] [--json], or whooper ask <run-id> --retry <n> [--json]: answers a question about a
/// review run with a new run of the agent that did the review, prints the answer, and saves the
/// conversation's turn as asks/<n>.json in the run's directory. It writes that record before the agent
/// starts, with status asking and its own process ID, and rewrites it with status answered and the
/// answer, or failed and why, when the run ends, so an ask the user leaves still saves its answer. An
/// ask stopped by a signal, or killed, leaves the record asking, which whooper show reports as
/// interrupted once the process is gone. --retry <n> asks such an interrupted or failed ask again, in
/// place: the same number, question, quote, and conversation. --quote is text the user selected in the
/// review, and --from where it sits, such as a section's name or path:line; the prompt quotes both.
/// --thread <n> asks a follow-up in the conversation ask n started: the prompt carries that
/// conversation's quote and every question and answer so far, since each ask is a new run with no
/// session to resume. --json prints the saved record instead of the answer. A review a live whooper
/// review still runs gets no ask. A review stopped before it wrote run.json left failure.txt and
/// recorded no agent, so the config's review agent answers about it. The new run may read the review's
/// record and write nothing but its answer, has no GitHub login, and has every Slack write denied. A
/// run that passes [ask] timeout_minutes is stopped with everything it started, and its record says
/// failed; its number is not used again.
pub fn ask(args: &[String]) -> Result<()> {
    let usage = || {
        die(
            "usage: whooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]] [--thread <n>] [--json], or whooper ask <run-id> --retry <n> [--json]",
        )
    };
    let (mut run_id, mut question, mut finding) = (None, None, None);
    let (mut quote, mut from, mut thread, mut as_json) = (None, None, None, false);
    let mut retry = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--finding" => finding = Some(rest.next().ok_or_else(usage)?.clone()),
            "--quote" => quote = Some(rest.next().ok_or_else(usage)?.clone()),
            "--from" => from = Some(rest.next().ok_or_else(usage)?.clone()),
            "--thread" => thread = Some(rest.next().ok_or_else(usage)?.clone()),
            "--retry" => retry = Some(rest.next().ok_or_else(usage)?.clone()),
            "--json" => as_json = true,
            _ if run_id.is_none() => run_id = Some(arg.clone()),
            _ if question.is_none() => question = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    if retry.is_some()
        && (question.is_some()
            || finding.is_some()
            || quote.is_some()
            || from.is_some()
            || thread.is_some())
    {
        return Err(die(
            "--retry asks a saved ask's question again, in its conversation, so it takes no question, --finding, --quote, --from, or --thread",
        ));
    }
    if from.is_some() && quote.is_none() {
        return Err(die(
            "--from says where the --quote text sits, so it needs --quote",
        ));
    }
    if quote.is_some() && thread.is_some() {
        return Err(die(
            "a follow-up keeps the quote its conversation started with, so --thread takes no --quote",
        ));
    }
    if quote.as_deref().is_some_and(|q| q.trim().is_empty()) {
        return Err(die("the --quote text is empty"));
    }
    let whooper = Whooper::load()?;
    let Some(run_id) = run_id.filter(|r| !r.is_empty()) else {
        return Err(usage());
    };
    let question = question.filter(|q| !q.is_empty());
    if retry.is_none() && question.is_none() {
        return Err(usage());
    }
    let state = whooper.state.clone();
    let run = crate::status::run_dir(&state, &run_id, "whooper-ask")?;
    let agent = match fsx::read_object(&run.join("run.json")) {
        Some(ran) => {
            let lock = state.join("locks").join(format!(
                "{}-{}",
                fsx::str_of(&ran, "repo").unwrap_or("").replace('/', "-"),
                ran.get("pr").cloned().unwrap_or(Value::Null)
            ));
            if let Some(pid) = crate::lock::pid_in(&lock)
                && fsx::read_text(&lock.join("run_id")).is_some_and(|r| r.trim() == run_id)
                && crate::lock::runs(pid, "whooper-review")
            {
                return Err(die(format!(
                    "the review is still running, in process {pid}; ask again once it ends"
                )));
            }
            fsx::str_of(&ran, "agent").unwrap_or("null").to_string()
        }
        None if run.join("failure.txt").is_file() => whooper.agent("review"),
        None => {
            return Err(die(format!(
                "no run {run_id} in {}",
                state.join("runs").display()
            )));
        }
    };
    if !AGENTS.contains(&agent.as_str()) {
        return Err(die(format!(
            "{} ran on {agent}, which Whooper cannot run",
            run.display()
        )));
    }
    proc::catch_signals();
    let work = tempfile::tempdir()?;
    let asks = run.join("asks");
    let started = now();
    let asking = |n: u64, thread: u64, question: &str, quote, from, finding| {
        json!({
            "id": n,
            "thread": thread,
            "question": question,
            "quote": quote,
            "from": from,
            "finding": finding,
            "agent": agent,
            "status": "asking",
            "pid": std::process::id(),
            "started_at": started,
        })
    };
    let (n, mut record) = match retry {
        Some(n) => {
            if !asks.is_dir() {
                return Err(die(format!(
                    "no saved ask {n} in {} to retry",
                    asks.display()
                )));
            }
            // Under the flock on asks/, so of two retries of one ask only the first runs.
            let _held = crate::lock::wait_exclusive(&asks)?;
            let old = n
                .parse::<u64>()
                .ok()
                .and_then(|n| read_ask(&asks.join(format!("{n}.json"))))
                .ok_or_else(|| die(format!("no saved ask {n} in {} to retry", asks.display())))?;
            let n = old["id"].as_u64().unwrap_or_default();
            match old["status"].as_str() {
                Some("interrupted" | "failed") => {}
                Some("asking") => {
                    return Err(die(format!(
                        "ask {n} is still being answered, in process {}",
                        old["pid"]
                    )));
                }
                _ => {
                    return Err(die(format!(
                        "ask {n} has its answer; ask a follow-up instead"
                    )));
                }
            }
            let thread = old["thread"].as_u64().unwrap_or(n);
            let mut conversation = thread_asks(&run, &thread.to_string())?;
            conversation.retain(|a| a["id"].as_u64().is_some_and(|id| id < n));
            let root = conversation.first().unwrap_or(&old).clone();
            let context = crate::prompt::AskContext {
                finding: old["finding"].as_str(),
                quote: root["quote"].as_str(),
                from: root["from"].as_str(),
                conversation: &answered(&conversation),
            };
            let text = crate::prompt::ask(
                &whooper,
                &agent,
                &run,
                old["question"].as_str().unwrap_or_default(),
                &context,
            )?;
            fsx::write_file(&asks.join(format!("{n}.prompt.md")), &text, false)?;
            // The new run writes its own transcript, which the answered record names.
            for old_file in fsx::entries(&asks) {
                if fsx::name_of(&old_file).starts_with(&format!("{n}.transcript.")) {
                    let _ = fs::remove_file(old_file);
                }
            }
            let record = asking(
                n,
                thread,
                old["question"].as_str().unwrap_or_default(),
                old["quote"].clone(),
                old["from"].clone(),
                old["finding"].clone(),
            );
            fsx::write_file(
                &asks.join(format!("{n}.json")),
                &fsx::pretty(&record),
                false,
            )?;
            (n, record)
        }
        None => {
            let question = question.as_deref().unwrap_or_default();
            let conversation = match &thread {
                Some(n) => thread_asks(&run, n)?,
                None => Vec::new(),
            };
            let root = conversation.first();
            let context = crate::prompt::AskContext {
                finding: finding.as_deref(),
                quote: quote
                    .as_deref()
                    .or_else(|| root.and_then(|a| a["quote"].as_str())),
                from: from
                    .as_deref()
                    .or_else(|| root.and_then(|a| a["from"].as_str())),
                conversation: &answered(&conversation),
            };
            let text = crate::prompt::ask(&whooper, &agent, &run, question, &context)?;
            fs::create_dir_all(&asks)?;
            // Of two asks started at once each takes its own number, and a number an earlier ask took
            // is not used again.
            let mut n: u64 = 1;
            loop {
                let path = asks.join(format!("{n}.prompt.md"));
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        file.write_all(text.as_bytes())?;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                    Err(_) => return Err(die(format!("cannot write {}", path.display()))),
                }
            }
            let thread = root.and_then(|a| a["id"].as_u64()).unwrap_or(n);
            let record = asking(
                n,
                thread,
                question,
                json!(quote),
                json!(from),
                json!(finding),
            );
            fsx::write_file(
                &asks.join(format!("{n}.json")),
                &fsx::pretty(&record),
                false,
            )?;
            (n, record)
        }
    };
    let prefix = asks.join(n.to_string());
    let answer = work.path().join("answer.md");
    let outcome = run_ask(&whooper, &agent, &run, &asks, n, &answer, &prefix);
    let object = record.as_object_mut().expect("the record is an object");
    object.remove("pid");
    object.insert("ended_at".into(), json!(now()));
    match &outcome {
        Ok(text) => {
            // Claude's transcript is <n>.transcript.jsonl and Devin's <n>.transcript.json.
            let transcript = fsx::entries(&asks)
                .into_iter()
                .rfind(|p| fsx::name_of(p).starts_with(&format!("{n}.transcript.")) && p.is_file());
            object.insert("status".into(), json!("answered"));
            object.insert("answer".into(), json!(text));
            object.insert(
                "transcript".into(),
                json!(transcript.map(|t| t.display().to_string())),
            );
        }
        // A signal stops the ask; its record stays asking, which whooper show reports as interrupted
        // once this process is gone.
        Err(e) if e.code == proc::stopped().code => return outcome.map(drop),
        Err(e) => {
            object.insert("status".into(), json!("failed"));
            object.insert(
                "error".into(),
                json!(
                    e.message
                        .strip_prefix("whooper-ask: ")
                        .unwrap_or(&e.message)
                ),
            );
        }
    }
    fsx::write_file(
        &asks.join(format!("{n}.json")),
        &fsx::pretty(&record),
        false,
    )?;
    let text = outcome?;
    if as_json {
        println!("{}", fsx::pretty(&record));
    } else {
        println!("{text}");
    }
    Ok(())
}

/// Runs ask n's agent on its prompt, asks/<n>.prompt.md, and returns its answer, trimmed, or why it
/// gave none.
fn run_ask(
    whooper: &Whooper,
    agent: &str,
    run: &Path,
    asks: &Path,
    n: u64,
    answer: &Path,
    prefix: &Path,
) -> Result<String> {
    let minutes = whooper.limits.ask;
    let env = vec![
        ("GH_TOKEN".to_string(), "disabled".to_string()),
        ("GIT_SSH_COMMAND".into(), "false".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("WHOOPER_RUN".into(), run.display().to_string()),
    ];
    let ended = crate::agent::run(
        whooper,
        agent,
        &crate::agent::Job::Ask {
            prompt: &asks.join(format!("{n}.prompt.md")),
            answer,
            prefix,
            run,
        },
        Duration::from_secs_f64(minutes * 60.0),
        None,
        &env,
    )?;
    let code = match ended {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => {
            return Err(die(format!(
                "the ask run passed its {}-minute limit; see {}.*",
                fsx::number(minutes),
                prefix.display()
            )));
        }
        Ended::Exited(code) => code,
    };
    let text = fsx::read_text(answer).unwrap_or_default();
    if code != 0 || text.trim().is_empty() {
        return Err(die(format!(
            "the ask run exited {code} without an answer; see {}.*",
            prefix.display()
        )));
    }
    Ok(text.trim().to_string())
}

fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// The asks among asks that have their answer, for a prompt's conversation so far.
fn answered(asks: &[Value]) -> Vec<Value> {
    asks.iter()
        .filter(|a| a["status"] == "answered")
        .cloned()
        .collect()
}

/// Whether the asking record's process still answers it: its process ID names a live whooper ask, and
/// it started less than ASKING_AT_MOST ago.
fn still_asking(record: &Value) -> bool {
    let young = record["started_at"]
        .as_str()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .is_none_or(|t| jiff::Timestamp::now().duration_since(t).as_secs() < ASKING_AT_MOST);
    young
        && record["pid"]
            .as_i64()
            .is_some_and(|pid| crate::lock::runs(pid, "whooper-ask"))
}

/// Ask n's saved record, with its number as `id`, the conversation it belongs to as `thread`: its
/// own number for an ask saved before conversations, or one that started its own; and its `status`:
/// asking while its process answers it, interrupted once that process is gone without an answer,
/// answered, or failed with `error`. An ask saved before statuses has its answer.
pub fn read_ask(path: &Path) -> Option<Value> {
    let mut saved = fsx::read_json(path)?;
    let n: u64 = fsx::name_of(path).strip_suffix(".json")?.parse().ok()?;
    let interrupted = saved["status"] == "asking" && !still_asking(&saved);
    let object = saved.as_object_mut()?;
    object.entry("id").or_insert(json!(n));
    object.entry("thread").or_insert(json!(n));
    object.entry("status").or_insert(json!("answered"));
    if interrupted {
        object.insert("status".into(), json!("interrupted"));
    }
    Some(saved)
}

/// The saved asks of the conversation ask `n` started, oldest first, for a follow-up's prompt;
/// refuses a number that names no saved ask, or one that follows up another's.
fn thread_asks(run: &Path, n: &str) -> Result<Vec<Value>> {
    let all: Vec<Value> = ask_files(run).iter().filter_map(|p| read_ask(p)).collect();
    let Some(start) = n
        .parse::<u64>()
        .ok()
        .and_then(|n| all.iter().find(|a| a["id"] == json!(n)))
    else {
        return Err(die(format!(
            "no saved ask {n} in {} to follow up",
            run.join("asks").display()
        )));
    };
    if start["thread"] != start["id"] {
        return Err(die(format!(
            "ask {n} follows up ask {}; give --thread {} to continue that conversation",
            start["thread"], start["thread"]
        )));
    }
    let id = start["id"].clone();
    Ok(all.into_iter().filter(|a| a["thread"] == id).collect())
}
