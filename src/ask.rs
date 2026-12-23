//! whooper-ask: answers a question about a review with an agent that may read the review's record.

use std::path::{Path, PathBuf};

use crate::fsx;
use eevee_sandbox::spawn::Spawn;

/// Ask n's own error output, which a swarm's or capture's ask, started in the background, keeps
/// (swarm::start_ask): read_ask quotes its last lines when the ask's process ended without an answer.
pub fn whooper_log(asks: &Path, n: u64) -> PathBuf {
    asks.join(format!("{n}.whooper.log"))
}

/// How many of the last lines of whooper_log an interrupted ask's error quotes.
const LOG_LINES: usize = 5;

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

use crate::agent::{Agent, Event};
use crate::config::Whooper;
use crate::fsx::{Exit, Result};
use crate::proc::{self, Ended};

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-ask: {}", message.into()))
}

/// How long an ask's record may say it is being answered before whooper show calls it interrupted
/// even while its process ID names a live whooper ask: a process that died and whose ID another ask
/// took since would otherwise keep it "asking". An ask stops itself at [ask] timeout_minutes, 30 by
/// default and at most config::MAX_ASK_MINUTES.
const ASKING_AT_MOST: i64 = 24 * 60 * 60;

/// whooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]]
/// [--thread <n>] [--json], or whooper ask <run-id> --retry <n> [--json]: answers a question about
/// a review run with a new run of the ask's AI (Whooper::agent_on_review), prints the answer, and saves the conversation's turn as asks/<n>.json in
/// the run's directory. It writes that record before the agent starts, with status asking and its
/// own process ID, and rewrites it with status answered and the answer, or failed and why, when the
/// run ends, so an ask the user leaves still saves its answer. An ask stopped by a signal, or
/// killed, leaves the record asking, which whooper show reports as interrupted once the process is
/// gone; one whooper ask --stop stopped says stopped. --retry <n> asks such an interrupted,
/// stopped, or failed ask again, in place: the same number, question, quote, and conversation.
/// --quote is text the user selected in the review, and --from where it sits, such as a section's
/// name or path:line; the prompt quotes both. --thread <n> asks a follow-up in the conversation ask
/// n started: it resumes the agent session the conversation's asks ran in, with only its question
/// and the record's files that changed since, while the conversation keeps its checkout folder;
/// else a new session's prompt carries that conversation's quote and every question and answer so
/// far (run_ask). --json prints the saved record instead of the answer. whooper ask <run-id> --stop
/// <n> [--json] stops ask n while its agent answers (stop_ask), and --resume <n> starts its agent again
/// in the same session, as its watchdog does on its own for an answer that stalled (resume_ask). whooper ask <run-id> --queue <n>
/// [--queued <question>]... [--json] saves the follow-ups the page queued in conversation n
/// (save_queue). A review a live whooper review still runs gets no ask. A review stopped before it
/// wrote run.json left failure.txt and recorded no agent, so in a config from before `ai` without
/// [jobs] ask, the reviews' AI answers about it. The new run works as a review's does, in a writable checkout of the review's
/// head and merge base that its conversation keeps for its follow-ups (src/ask_workspace.rs), where it
/// may build, run tests and scripts, and edit; it reads any PR's code with whooper ask-read. It runs
/// like the user's own session, but in Claude's auto mode, Devin's smart mode, or Codex's
/// workspace-write sandbox, with no GitHub login (src/agent/); the prompt tells it not to write to
/// Slack unless the user asks. The prompt ends with
/// the checkout's folders and the PR's stack as GitHub has it when the ask starts. A stopped ask runs the repo's teardown script when the agent
/// ran the setup script with ask-setup.
/// A run that passes [ask] timeout_minutes is stopped with everything it started, and its record
/// says failed; its number is not used again.
pub fn ask(args: &[String]) -> Result<()> {
    // whooper ask <run-id> --host <thread>: a conversation's host on a provider (src/ask_host.rs),
    // which its asks start.
    if let [run_id, flag, thread] = args
        && flag == "--host"
    {
        return crate::ask_host::serve(run_id, thread);
    }
    // whooper ask <run-id> --chat <id> ...: an Ask conversation on eevee-chat (src/ask_chat.rs).
    if args.iter().any(|a| a == "--chat") {
        let Some((run_id, rest)) = args.split_first().filter(|(r, _)| !r.starts_with("--")) else {
            return Err(die("usage: whooper ask <run-id> --chat <id> ..."));
        };
        return crate::ask_chat::command(&Whooper::load()?.state, run_id, rest);
    }
    let usage = || {
        die(
            "usage: whooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]] [--thread <n>] [--json], or whooper ask <run-id> (--retry | --stop | --resume) <n> [--json], or whooper ask <run-id> --queue <n> [--queued <question>]... [--json]",
        )
    };
    let (mut run_id, mut question, mut finding) = (None, None, None);
    let (mut quote, mut from, mut thread, mut as_json) = (None, None, None, false);
    let mut wait = false;
    let (mut retry, mut stop, mut resume) = (None, None, None);
    let (mut queue, mut queued) = (None, Vec::new());
    let (mut swarm, mut capture, mut fixes) = (None, None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--finding" => finding = Some(rest.next().ok_or_else(usage)?.clone()),
            "--quote" => quote = Some(rest.next().ok_or_else(usage)?.clone()),
            "--from" => from = Some(rest.next().ok_or_else(usage)?.clone()),
            "--thread" => thread = Some(rest.next().ok_or_else(usage)?.clone()),
            "--retry" => retry = Some(rest.next().ok_or_else(usage)?.clone()),
            "--stop" => stop = Some(rest.next().ok_or_else(usage)?.clone()),
            "--resume" => resume = Some(rest.next().ok_or_else(usage)?.clone()),
            "--queue" => queue = Some(rest.next().ok_or_else(usage)?.clone()),
            "--queued" => queued.push(rest.next().ok_or_else(usage)?.clone()),
            "--swarm" => swarm = Some(rest.next().ok_or_else(usage)?.clone()),
            flag @ ("--capture" | "--fixes") => {
                let n = rest.next().ok_or_else(usage)?;
                let what = if flag == "--capture" {
                    "a capture's"
                } else {
                    "a fix generation's"
                };
                let n = Some(
                    n.parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| die(format!("{flag} takes {what} number, not {n}")))?,
                );
                if flag == "--capture" {
                    capture = n;
                } else {
                    fixes = n;
                }
            }
            "--json" => as_json = true,
            "--wait" => wait = true,
            _ if run_id.is_none() => run_id = Some(arg.clone()),
            _ if question.is_none() => question = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    if (capture.is_some() || fixes.is_some())
        && (swarm.is_some()
            || (capture.is_some() && fixes.is_some())
            || question.is_some()
            || finding.is_some()
            || quote.is_some()
            || thread.is_some()
            || retry.is_some()
            || stop.is_some()
            || resume.is_some()
            || queue.is_some())
    {
        return Err(die(
            "--capture and --fixes start a conversation with their brief, so they take no question, --swarm, --finding, --quote, --thread, --retry, --stop, --resume, or --queue, nor each other",
        ));
    }
    // The fix conversation runs on this Mac only (src/ask_place.rs); a retry is checked once its
    // record is read.
    if fixes.is_some() {
        crate::config::fixes_local()?;
    }
    let swarm = match swarm {
        None if fixes.is_some() => Some(&crate::swarm::FIXES),
        None => capture.map(|_| &crate::swarm::CAPTURE),
        Some(id) => {
            if question.is_some()
                || finding.is_some()
                || quote.is_some()
                || thread.is_some()
                || retry.is_some()
                || stop.is_some()
                || resume.is_some()
                || queue.is_some()
            {
                return Err(die(
                    "--swarm starts a conversation with its angle's brief, so it takes no question, --finding, --quote, --thread, --retry, --stop, --resume, or --queue",
                ));
            }
            let angle = crate::swarm::angle(&id).ok_or_else(|| {
                die(format!(
                    "no swarm angle {id}; the angles are {}",
                    crate::swarm::ANGLES.map(|a| a.id).join(", ")
                ))
            })?;
            question = Some(crate::swarm::brief(angle));
            Some(angle)
        }
    };
    if queue.is_some()
        && (question.is_some()
            || finding.is_some()
            || quote.is_some()
            || from.is_some()
            || thread.is_some()
            || retry.is_some()
            || stop.is_some())
    {
        return Err(die(
            "--queue saves the follow-ups queued in a conversation, so it takes no question, --finding, --quote, --from, --thread, --retry, or --stop",
        ));
    }
    if queue.is_none() && !queued.is_empty() {
        return Err(die(
            "--queued names a follow-up queued in a conversation, so it needs --queue",
        ));
    }
    if resume.is_some()
        && (stop.is_some()
            || question.is_some()
            || finding.is_some()
            || quote.is_some()
            || from.is_some()
            || thread.is_some()
            || retry.is_some())
    {
        return Err(die(
            "--resume starts an ask's agent again while it runs, so it takes no question, --finding, --quote, --from, --thread, --retry, or --stop",
        ));
    }
    if stop.is_some()
        && (question.is_some()
            || finding.is_some()
            || quote.is_some()
            || from.is_some()
            || thread.is_some()
            || retry.is_some())
    {
        return Err(die(
            "--stop stops an ask that runs, so it takes no question, --finding, --quote, --from, --thread, or --retry",
        ));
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
    let mut whooper = Whooper::load()?;
    let Some(run_id) = run_id.filter(|r| !r.is_empty()) else {
        return Err(usage());
    };
    if let Some(n) = stop {
        let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-ask")?;
        return stop_ask(&run, &run_id, &n, as_json);
    }
    if let Some(n) = resume {
        let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-ask")?;
        return resume_ask(&run, &run_id, &n, as_json);
    }
    if let Some(n) = queue {
        let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-ask")?;
        return save_queue(&run, &n, &queued, as_json);
    }
    let question = question.filter(|q| !q.is_empty());
    if retry.is_none() && question.is_none() && capture.is_none() && fixes.is_none() {
        return Err(usage());
    }
    let state = whooper.state.clone();
    let run = crate::status::run_dir(&state, &run_id, "whooper-ask")?;
    // A capture asks in the folder whooper capture made for it.
    let question = match capture {
        Some(n) if !crate::capture::folder(&run, n).is_dir() => {
            return Err(die(format!("no capture {n} in {}", run.display())));
        }
        Some(_) => Some(crate::capture::brief()),
        None => question,
    };
    // A fix generation asks in the folder whooper fixes made for it, in the conversation of the first.
    let question = match fixes {
        Some(n) => {
            let (brief, first) = crate::fixes::question(&run, n)?;
            thread = first;
            Some(brief)
        }
        None => question,
    };
    let reviewed_by = match fsx::read_object(&run.join("run.json")) {
        Some(ran) => {
            if let Some(pid) = crate::status::running_runs(&state).get(&run_id) {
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
    // The ask's AI (Whooper::agent_on_review) answers every ask, a follow-up or retry too, even in a
    // conversation another agent started, where it starts a session of its own whose prompt carries
    // the conversation so far. A swarm's agent runs on the swarm's AI, model, and time limit, and its
    // conversation's follow-ups and retries on those its first ask recorded.
    let root = swarm_root(&run, thread.as_deref(), retry.as_deref());
    let agent = match (swarm, &root) {
        (Some(_), _) => whooper.agent_on_review("swarm", &reviewed_by),
        (None, Some(root)) => root["swarm"]["ai"].as_str().map_or_else(
            || whooper.agent_on_review("ask", &reviewed_by),
            str::to_string,
        ),
        (None, None) => whooper.agent_on_review("ask", &reviewed_by),
    };
    let (swarm_model, swarm_minutes) = match (swarm, &root) {
        (Some(_), _) if fixes.is_some() => (
            whooper.fixes_model(&agent),
            Some(whooper.limits.fixes_timeout),
        ),
        (Some(_), _) => (whooper.swarm_model(&agent), whooper.limits.swarm_timeout),
        (None, Some(root)) => (
            root["swarm"]["model"].as_str().map(str::to_string),
            root["swarm"]["timeout_minutes"].as_f64(),
        ),
        (None, None) => (None, None),
    };
    if let Some(model) = &swarm_model {
        whooper.set_agent_setting(&agent, "ask_model", model);
    }
    if let Some(minutes) = swarm_minutes {
        whooper.limits.ask = minutes;
    }
    if Agent::from_name(&agent).is_none() {
        return Err(die(format!(
            "{} ran on {agent}, which Whooper cannot run",
            run.display()
        )));
    }
    // A conversation the user starts runs as a chat, which the host in whooper run keeps
    // (src/ask_chat.rs), on this Mac or on the provider its review ran on, unless that provider can
    // no longer run it (src/ask_place.rs); its prompt is made here first, so a finding or a run it
    // can't ask about is refused now rather than as its turn starts.
    if swarm.is_none()
        && thread.is_none()
        && retry.is_none()
        && crate::ask_chat::runs_as_chat(&whooper, &run)?
    {
        let question = question.as_deref().unwrap_or_default();
        let context = crate::prompt::AskContext {
            finding: finding.as_deref(),
            quote: quote.as_deref(),
            from: from.as_deref(),
            conversation: &[],
        };
        crate::prompt::ask(&whooper, &agent, &run, question, &context)?;
        // As each new ask did as it started: a conversation idle past ask_workspace::IDLE lets its
        // checkout folder go, so its services stop even while whooper run doesn't run.
        crate::ask_workspace::free_idle(&whooper);
        return crate::ask_chat::start(
            &state,
            &run,
            &run_id,
            &agent,
            question,
            quote.as_deref(),
            from.as_deref(),
            finding.as_deref(),
            wait,
            as_json,
        );
    }
    // A swarm agent's own run, its first ask or a retry of it, runs where [whooper] swarm says, which
    // refuses a repo or an AI that can't run there before any record is saved; every other ask runs
    // where src/ask_place.rs says.
    let old = retry
        .as_ref()
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| read_ask(&run.join("asks").join(format!("{n}.json"))));
    if old.as_ref().is_some_and(|old| old["fixes"].is_u64()) {
        crate::config::fixes_local()?;
    }
    let swarm_agent = match &old {
        Some(old) => crate::swarm_place::is_agent(old),
        None => swarm.is_some_and(|angle| crate::swarm::angle(angle.id).is_some()),
    };
    if swarm_agent {
        crate::swarm_place::place(&whooper, &run, &agent)?;
    }
    proc::catch_signals();
    let work = tempfile::tempdir()?;
    let asks = run.join("asks");
    let started = fsx::utc_stamp();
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
                Some("interrupted" | "failed" | "stopped") => {}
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
            // The new run writes its own transcript, which the answered record names, and its own
            // answer so far.
            for old_file in fsx::entries(&asks) {
                let name = fsx::name_of(&old_file);
                if name.starts_with(&format!("{n}.transcript."))
                    || name.starts_with(&format!("{n}.cut-"))
                    || name == format!("{n}.{PROGRESS}")
                    || name == format!("{n}.{RESUME}")
                    || name == format!("{n}.partial.md")
                    || name == format!("{n}.steps.txt")
                    || name == format!("{n}.whooper.log")
                    || name == format!("{n}.stop")
                {
                    let _ = fs::remove_file(old_file);
                }
            }
            // The scratch folder a killed run left.
            let _ = fs::remove_dir_all(scratch(&asks, n));
            let mut record = asking(
                n,
                thread,
                old["question"].as_str().unwrap_or_default(),
                old["quote"].clone(),
                old["from"].clone(),
                old["finding"].clone(),
            );
            // A swarm agent's angle and a capture's or fix generation's number stay with the ask
            // through a retry.
            for key in ["swarm", "capture", "fixes"] {
                if !old[key].is_null() {
                    record[key] = old[key].clone();
                }
            }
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
            let n = take_number(&asks, &text)?;
            let thread = root.and_then(|a| a["id"].as_u64()).unwrap_or(n);
            let mut record = asking(
                n,
                thread,
                question,
                json!(quote),
                json!(from),
                json!(finding),
            );
            if let Some(angle) = swarm {
                record["swarm"] =
                    crate::swarm::record_of(angle, &agent, swarm_model.as_deref(), swarm_minutes);
            }
            if let Some(n) = capture {
                record["capture"] = json!(n);
            }
            if let Some(n) = fixes {
                record["fixes"] = json!(n);
            }
            fsx::write_file(
                &asks.join(format!("{n}.json")),
                &fsx::pretty(&record),
                false,
            )?;
            (n, record)
        }
    };
    let answer = work.path().join("answer.md");
    let partial = asks.join(format!("{n}.partial.md"));
    let steps = asks.join(format!("{n}.steps.txt"));
    let question = record["question"].as_str().unwrap_or_default().to_string();
    let thread = record["thread"].as_u64().unwrap_or(n);
    let first = read_ask(&asks.join(format!("{thread}.json")));
    // A swarm's conversations work in the swarm's folders, its follow-ups and retries too.
    let pool = match &first {
        Some(root) if !root["swarm"].is_null() => crate::ask_workspace::Pool::Swarm,
        _ => crate::ask_workspace::Pool::Ask,
    };
    // A fix agent's conversation runs at fixes_level, its follow-ups too, which ask it to change a fix.
    let fix = record["fixes"].is_u64() || first.as_ref().is_some_and(|r| r["fixes"].is_u64());
    let mut workspace = None;
    let mut placed = Placed::default();
    let outcome = run_ask(
        &whooper,
        &agent,
        &mut placed,
        &AskRun {
            run: &run,
            run_id: &run_id,
            asks: &asks,
            n,
            thread,
            question: &question,
            finding: record["finding"].as_str(),
            answer: &answer,
            pool,
            fix,
            fixes: record["fixes"].as_u64(),
        },
        &mut workspace,
    );
    // A capture's agent saved its frames in its workspace; they move to the capture's folder before
    // the record says the ask ended, which whooper show reads as the capture being done.
    let root = read_ask(&asks.join(format!("{thread}.json")));
    let captured = root.as_ref().and_then(|r| r["capture"].as_u64());
    if let (Some(k), Some(ws)) = (captured, &workspace) {
        match crate::capture::collect(&ws.head(), &crate::capture::folder(&run, k)) {
            Ok(_) => {}
            Err(why) => eprintln!("whooper-ask: kept none of capture {k}'s frames: {why}"),
        }
    }
    // Likewise a fix agent's fixes, from a follow-up in its conversation too, which may change one.
    if let (Some(k), Some(ws)) = (
        crate::fixes::collects_into(&run, &record, root.as_ref()),
        &workspace,
    ) {
        crate::fixes::collect(&ws.head(), &run, k);
    }
    let _ = fs::remove_dir_all(scratch(&asks, n));
    // whooper ask --stop leaves asks/<n>.stop before it sends the signal, so this ask was stopped by the
    // user rather than by Prompting Time quitting.
    let marker = asks.join(format!("{n}.stop"));
    let stopped_by_user =
        matches!(&outcome, Err(e) if e.code == proc::stopped().code) && marker.is_file();
    // The steps say what the agent does while it works; whooper show lists them while it asks, and
    // after the user stopped it, with the answer so far.
    if !stopped_by_user {
        let _ = fs::remove_file(&steps);
    }
    let object = record.as_object_mut().expect("the record is an object");
    object.remove("pid");
    if let Some(name) = placed.provider {
        object.insert("place".into(), json!(name));
    }
    if let Some(note) = placed.note {
        object.insert("place_note".into(), json!(note));
    }
    object.insert("ended_at".into(), json!(fsx::utc_stamp()));
    match &outcome {
        Ok(text) => {
            // Claude's, Codex's, and Devin's ACP transcript is <n>.transcript.jsonl, and the transcript
            // `devin -p` exports when Devin's ACP server does not start is <n>.transcript.json.
            let transcript = fsx::entries(&asks)
                .into_iter()
                .rfind(|p| fsx::name_of(p).starts_with(&format!("{n}.transcript.")) && p.is_file());
            object.insert("status".into(), json!("answered"));
            object.insert("answer".into(), json!(text));
            object.insert(
                "transcript".into(),
                json!(transcript.map(|t| t.display().to_string())),
            );
            // The answer replaces the answer so far, which an ask that failed or was stopped keeps.
            let _ = fs::remove_file(&partial);
        }
        Err(_) if stopped_by_user => {
            object.insert("status".into(), json!("stopped"));
        }
        // Another signal stops the ask; its record stays asking, which whooper show reports as
        // interrupted once this process is gone.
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
    let _ = fs::remove_file(&marker);
    // A fix agent its review started on its own lets its review slot go (fixing::running).
    crate::fixing::ended(&whooper.state, &run_id, n);
    // After the record, which whooper ask --stop waits for: a stopped ask stops the services ask-setup
    // started; its conversation keeps the folder, with the agent's changes, for a retry or follow-up.
    if let Some(workspace) = workspace {
        if matches!(&outcome, Err(e) if e.code == proc::stopped().code) {
            proc::clear();
            workspace.tear_down(&whooper);
        }
        workspace.done();
    }
    if stopped_by_user {
        return Err(die(format!(
            "ask {n} was stopped; --retry {n} asks it again"
        )));
    }
    let text = outcome?;
    if as_json {
        println!("{}", fsx::pretty(&record));
    } else {
        println!("{text}");
    }
    Ok(())
}

/// The follow-ups the Ask panel queued in a run's conversations while an answer ran, by the number
/// of the ask that started each conversation, oldest first: {"1": ["And from the API?"]}.
const QUEUE: &str = "asks/queue.json";

/// The follow-ups queued in each of run's conversations, as whooper show lists them as `ask_queue`;
/// {} when none are.
pub fn read_queue(run: &Path) -> Value {
    Value::Object(fsx::read_object(&run.join(QUEUE)).unwrap_or_default())
}

/// whooper ask <run-id> --queue <n> [--queued <question>]... [--json]: saves the follow-ups queued in
/// the conversation ask n started, in order, in place of what it held; none clears it. The page sends
/// each one itself, as a follow-up, once the answer before it ends; the file only keeps the list
/// across a reload of the page, such as when Prompting Time restarts. It refuses a number that names
/// no conversation's first ask, and an empty question. It reads and writes the file without a lock:
/// the page sends one of these at a time per run, and nothing else writes it.
fn save_queue(run: &Path, n: &str, questions: &[String], as_json: bool) -> Result<()> {
    let id = thread_asks(run, n)?[0]["id"].clone();
    let thread = id.to_string();
    if questions.iter().any(|q| q.trim().is_empty()) {
        return Err(die("a --queued question is empty"));
    }
    let path = run.join(QUEUE);
    let mut queue = fsx::read_object(&path).unwrap_or_default();
    if questions.is_empty() {
        queue.remove(&thread);
    } else {
        queue.insert(thread.clone(), json!(questions));
    }
    if queue.is_empty() {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    } else {
        fsx::write_file(&path, &fsx::pretty(&Value::Object(queue)), false)?;
    }
    if as_json {
        println!("{}", json!({"thread": id, "queued": questions}));
    } else if questions.is_empty() {
        println!("Cleared the follow-ups queued in conversation {thread}.");
    } else {
        println!(
            "Queued {} in conversation {thread}.",
            fsx::plural(questions.len(), "follow-up", "follow-ups")
        );
    }
    Ok(())
}

/// How long whooper ask --stop waits for the ask it signalled to save its record before it kills it: the
/// ask stops its agent's process tree within 6 seconds (proc::stop_tree), then writes the record.
/// proc::give_up_after scales it in the tests.
pub(crate) const STOP_WAIT: Duration = Duration::from_secs(8);

/// whooper ask <run-id> --stop <n> [--json]: stops ask n while its agent answers, keeping its answer so
/// far and steps, and its record says stopped, which --retry asks again. It refuses a number that names
/// no saved ask, an ask that is not being answered, and one whose recorded process is not that ask's
/// whooper ask: a live whooper ask about this run that started before the record says the ask did. It
/// leaves asks/<n>.stop, then sends that process TERM, so the ask stops its agent's tree (TERM, then
/// SIGKILL 4 seconds later) and saves the record as stopped. An ask that has not saved it STOP_WAIT
/// later is killed with its children's process trees, and this command saves the record. Prints the
/// record with --json, else what it did.
fn stop_ask(run: &Path, run_id: &str, n: &str, as_json: bool) -> Result<()> {
    let asks = run.join("asks");
    let missing = || die(format!("no saved ask {n} in {} to stop", asks.display()));
    let n: u64 = n.parse().map_err(|_| missing())?;
    if !asks.is_dir() {
        return Err(missing());
    }
    let path = asks.join(format!("{n}.json"));
    let marker = asks.join(format!("{n}.stop"));
    let pid = {
        // Under the flock on asks/, as a retry checks and rewrites the record, so no retry starts
        // between this check and the signal.
        let _held = crate::lock::wait_exclusive(&asks)?;
        let record = read_ask(&path).ok_or_else(missing)?;
        // read_ask says asking only while a live whooper ask holds the record's pid.
        let status = record["status"].as_str().unwrap_or_default();
        if status != "asking" {
            return Err(die(format!(
                "ask {n} is not being answered; it is {status}"
            )));
        }
        let pid = record["pid"].as_i64().unwrap_or_default();
        if !started_for(pid, run_id, &record) {
            return Err(die(format!(
                "process {pid} is not ask {n}'s whooper ask, so nothing was stopped"
            )));
        }
        fsx::write_file(&marker, &pid.to_string(), false)?;
        pid
    };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let asking = || fsx::read_json(&path).is_some_and(|r| r["status"] == "asking");
    let deadline = std::time::Instant::now() + proc::give_up_after(STOP_WAIT);
    while asking() && crate::lock::runs(pid, "whooper-ask") && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    if asking() {
        if crate::lock::runs(pid, "whooper-ask") {
            // Its children each run in a session of their own (proc::spawn), so killing it leaves
            // them; their groups are read before it dies, while they are still its children.
            let groups = child_groups(pid);
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            for group in groups {
                proc::stop_tree(group);
            }
        }
        if let Some(mut record) = fsx::read_json(&path).filter(|r| r["status"] == "asking")
            && let Some(object) = record.as_object_mut()
        {
            object.remove("pid");
            object.insert("status".into(), json!("stopped"));
            object.insert("ended_at".into(), json!(fsx::utc_stamp()));
            fsx::write_file(&path, &fsx::pretty(&record), false)?;
        }
    }
    let _ = fs::remove_file(&marker);
    let record = read_ask(&path).ok_or_else(missing)?;
    if as_json {
        println!("{}", fsx::pretty(&record));
    } else if record["status"] == "stopped" {
        println!("stopped ask {n}");
    } else {
        println!(
            "ask {n} ended before it stopped; it is {}",
            record["status"]
        );
    }
    Ok(())
}

/// whooper ask --resume <n>: asks the watchdog of ask n, while its agent answers, to stop the agent
/// and resume its session now, as for a stalled answer (src/watch.rs): leaves asks/<n>.resume, which
/// the watchdog takes at its next look, within 15 seconds.
fn resume_ask(run: &Path, run_id: &str, n: &str, as_json: bool) -> Result<()> {
    let asks = run.join("asks");
    let missing = || die(format!("no saved ask {n} in {} to resume", asks.display()));
    let n: u64 = n.parse().map_err(|_| missing())?;
    let record = read_ask(&asks.join(format!("{n}.json"))).ok_or_else(missing)?;
    let status = record["status"].as_str().unwrap_or_default();
    if status != "asking" {
        return Err(die(format!(
            "ask {n} is not being answered; it is {status}, and --retry {n} asks it again"
        )));
    }
    let pid = record["pid"].as_i64().unwrap_or_default();
    if !started_for(pid, run_id, &record) {
        return Err(die(format!(
            "process {pid} is not ask {n}'s whooper ask, so nothing resumes"
        )));
    }
    fsx::write_file(&asks.join(format!("{n}.{RESUME}")), "", false)?;
    if as_json {
        println!("{}", fsx::pretty(&record));
    } else {
        println!("ask {n} starts its agent again in a moment");
    }
    Ok(())
}

/// Whether process pid is the whooper ask that wrote the asking record of an ask about run run_id: its
/// command line names the run, and it started no later than the record says the ask did, so a process
/// that took the ID of an ask killed since does not count.
fn started_for(pid: i64, run_id: &str, record: &Value) -> bool {
    let Some(started) = record["started_at"]
        .as_str()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
    else {
        return false;
    };
    let Ok(out) = std::process::Command::new("/bin/ps")
        .args(["-o", "etime=", "-o", "command=", "-p", &pid.to_string()])
        .output_locked()
    else {
        return false;
    };
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let Some((etime, command)) = line.split_once(' ') else {
        return false;
    };
    let Some(running) = elapsed_seconds(etime) else {
        return false;
    };
    // ps and the record both count whole seconds, which rounds each down by up to one.
    let began = jiff::Timestamp::now().as_second() - running;
    command.split_whitespace().any(|word| word == run_id) && began <= started.as_second() + 2
}

/// The seconds ps's etime says a process has run: [[dd-]hh:]mm:ss.
fn elapsed_seconds(etime: &str) -> Option<i64> {
    let (days, clock) = match etime.split_once('-') {
        Some((days, clock)) => (days.parse::<i64>().ok()?, clock),
        None => (0, etime),
    };
    let mut seconds = 0;
    for part in clock.split(':') {
        seconds = seconds * 60 + part.parse::<i64>().ok()?;
    }
    Some(days * 24 * 60 * 60 + seconds)
}

/// The process groups of pid's children other than pid's own group.
pub(crate) fn child_groups(pid: i64) -> Vec<i32> {
    let Ok(out) = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid="])
        .output_locked()
    else {
        return Vec::new();
    };
    let rows: Vec<[i64; 3]> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let f: Vec<i64> = l
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            <[i64; 3]>::try_from(f).ok()
        })
        .collect();
    let own = rows.iter().find(|r| r[0] == pid).map(|r| r[2]);
    let mut groups: Vec<i32> = rows
        .iter()
        .filter(|r| r[1] == pid && Some(r[2]) != own)
        .map(|r| r[2] as i32)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

/// The ask a run_ask call answers: the review's run directory and ID, its asks/ folder, the ask's
/// number and its conversation's, its question and the finding it is about, and the file its answer
/// goes to.
struct AskRun<'a> {
    run: &'a Path,
    run_id: &'a str,
    asks: &'a Path,
    n: u64,
    thread: u64,
    question: &'a str,
    finding: Option<&'a str>,
    answer: &'a Path,
    /// The folders its conversation takes its checkout from.
    pool: crate::ask_workspace::Pool,
    /// Whether it is a fix generation's ask (src/fixes.rs), which runs at [agents.<agent>]
    /// fixes_level.
    fix: bool,
    /// The fix generation it asks about, whose folder a review may have handed its checkout to
    /// (ask_workspace::hand_over).
    fixes: Option<u64>,
}

/// The scratch folder of ask n, asks/<n>.tmp/, the agent's TMPDIR, which goes when the ask ends.
fn scratch(asks: &Path, n: u64) -> PathBuf {
    asks.join(format!("{n}.tmp"))
}

/// The step a follow-up shows when it cannot resume its conversation's session, because the
/// conversation let its checkout folder go (ask_workspace::free_idle) or another agent ran its asks.
const SESSION_EXPIRED: &str = "Starting a new session: the old one expired";
/// The step a follow-up shows when the agent no longer has the session its conversation saved.
const SESSION_LOST: &str = "Starting a new session: the old one could not be resumed";
/// The file beside an ask's record, asks/<n>.progress.json, where its watchdog keeps its progress
/// while its agent runs (src/watch.rs).
pub const PROGRESS: &str = "progress.json";
/// The file whooper ask --resume leaves beside a running ask's record, asks/<n>.resume, which asks its
/// watchdog to stop the agent and resume its session now.
const RESUME: &str = "resume";
/// What a session the watchdog cut is told as it resumes.
const CONTINUE: &str = "Your last turn was cut off: Whooper lost the connection to you, or saw no progress for a long time. Continue the work from where you left off. Then give your whole answer as your last message, not only the part after the cut.\n";

/// Runs ask n's agent on its prompt, asks/<n>.prompt.md, with its workspace (src/ask_workspace.rs),
/// which it leaves in workspace for the caller to let go, and returns its answer, trimmed, or why it
/// gave none. The first ask of a conversation starts the agent's session with the whole prompt, the
/// PR's stack added before its question. A follow-up, or a retry, resumes that session with only its
/// question (prompt::ask_resumed), while the conversation keeps its folder; else, or when the agent
/// no longer has the session, it starts a new one with the whole prompt, which carries the
/// conversation so far, and its steps say so. The run's answer so far and steps stream to
/// asks/<n>.partial.md and asks/<n>.steps.txt meanwhile.
///
/// A swarm agent's ask on a provider, or a follow-up of one, runs as a turn of its conversation's
/// session there instead, which the conversation's host holds (src/ask_host.rs, src/ask_place.rs),
/// from the review's or the swarm's snapshot (src/swarm_place.rs); placed says where it ran, and why
/// on this Mac when its conversation ran on a provider. A conversation the user starts is a chat
/// (src/ask_chat.rs), wherever it runs.
fn run_ask(
    whooper: &Whooper,
    agent: &str,
    placed: &mut Placed,
    ask: &AskRun,
    workspace: &mut Option<crate::ask_workspace::Workspace>,
) -> Result<String> {
    let AskRun {
        run,
        asks,
        n,
        thread,
        question,
        finding,
        answer,
        ..
    } = *ask;
    let prefix = &asks.join(n.to_string());
    let minutes = whooper.limits.ask;
    let prompt = asks.join(format!("{n}.prompt.md"));
    let asked = fs::read_to_string(&prompt)?;
    let last = format!("\n## The question\n\n{question}\n");
    let at = asked.strip_suffix(&last).map_or(asked.len(), str::len);
    // On a provider the setup and the agent share the ask's time limit.
    let provider_deadline = std::time::Instant::now() + Duration::from_secs_f64(minutes * 60.0);
    let steps = asks.join(format!("{n}.steps.txt"));
    let record = read_ask(&asks.join(format!("{n}.json"))).unwrap_or_default();
    let first = read_ask(&asks.join(format!("{thread}.json"))).unwrap_or_else(|| record.clone());
    let place = crate::ask_place::place(whooper, run, agent, &record, &first, n, thread)?;
    let mut note = None;
    if let Some(why) = place.why_here {
        eprintln!("whooper-ask: {why}");
        note = Some(why.clone());
        placed.note = Some(why);
    }
    // On a provider the conversation's host holds its session (src/ask_host.rs); one that moved to
    // this Mac stops it.
    let mut remote = None;
    let mut remote_session = None;
    let host = match place.provider {
        Some(chosen) => {
            let _ = fsx::write_file(
                &steps,
                &format!(
                    "Working in an environment on provider {}, which stays while the conversation goes on",
                    chosen.provider.name
                ),
                false,
            );
            placed.provider = Some(chosen.provider.name.clone());
            let mut host =
                crate::ask_host::Host::connect(ask.run_id, asks, thread, provider_deadline)?;
            let mut opened = host.open(
                json!({
                    "agent": agent,
                    "n": n,
                    "prompt": prompt,
                    "answer": answer,
                    "prefix": prefix,
                    "model": whooper.ask_model(agent).ok(),
                    "minutes": minutes,
                }),
                provider_deadline,
            )?;
            remote_session = opened.session.take();
            remote = Some(opened);
            Some(std::cell::RefCell::new(host))
        }
        None => {
            crate::ask_host::stop_host(asks, ask.run_id, thread);
            None
        }
    };
    // The workspace is taken before the stack is read, not beside it: a program another thread starts
    // meanwhile would hold a copy of each folder's flock from its fork to its exec, so a folder the take
    // tried and let go, or one free_idle let go, would look held for that moment, and the take would
    // pass it over (seen under load in the tests). Taking a folder takes under a second but for a new
    // worktree, about 5 s for example-org/widgets, or a teardown script. The session is read once the folder
    // is held, so of two follow-ups started at once the second resumes the session the first saved.
    let taken = match &remote {
        Some(_) => Err(String::new()),
        None => take_workspace(whooper, ask),
    };
    if taken.is_err() && proc::stopping() {
        return Err(proc::stopped());
    }
    let has_setup = fsx::read_json(&run.join("run.json"))
        .and_then(|r| r["repo"].as_str().map(str::to_string))
        .and_then(|repo| whooper.repo(&repo).ok())
        .is_some_and(|r| r.setup.is_some());
    let code = match &remote {
        Some(remote) => crate::swarm_place::prompt_section(
            &remote.provider,
            remote.start,
            &remote.setup_log,
            whooper.limits.provider_idle,
        ),
        None => crate::ask_workspace::prompt_section(&taken, has_setup),
    };
    // The whole prompt, with the stack, which goes in once the record says asking, and before the
    // question, which ends the prompt (prompt::ask_facts). Reading it takes a GitHub read for each step
    // of the stack: 21 s for a stack of 40 in example-org/widgets (2026-12-01). A resumed session has it from
    // its first prompt.
    let whole = || {
        let text = format!(
            "{}{code}{}{}",
            &asked[..at],
            crate::prompt::ask_stack(run),
            &asked[at..]
        );
        // On a provider the agent finds the review's record at the environment's path.
        match &remote {
            Some(_) => crate::swarm_place::shown(&text, run),
            None => text,
        }
    };
    *workspace = taken.ok();
    let started = jiff::Timestamp::now().as_millisecond();
    // The drafts as this ask starts, from which the conversation's next follow-up tells the session
    // which drafts the user changed meanwhile, with their text: told only that drafts.json changed, a
    // resumed session judged the review's comment instead of the user's edit (2026-12-01).
    let drafts = crate::prompt::draft_comments(run);
    let session = match &remote {
        Some(_) => remote_session,
        None => workspace.as_ref().and_then(|w| w.session(agent)),
    };
    match &session {
        Some(s) => {
            // The conversation's quote, which its first ask took, says which draft it is about.
            let first = read_ask(&asks.join(format!("{thread}.json"))).unwrap_or_default();
            let context = crate::prompt::AskContext {
                finding,
                quote: None,
                from: first["from"].as_str(),
                conversation: &[],
            };
            let resumed =
                crate::prompt::ask_resumed(run, question, &context, s.asked_at, s.drafts.as_ref())?;
            let resumed = match &remote {
                Some(_) => crate::swarm_place::shown(&resumed, run),
                None => resumed,
            };
            fsx::write_file(&prompt, &resumed, false)?
        }
        None => {
            if (workspace.is_some() || remote.is_some()) && thread != n && note.is_none() {
                note = Some(SESSION_EXPIRED.to_string());
            }
            fsx::write_file(&prompt, &whole(), false)?;
        }
    }
    let scratch = scratch(asks, n);
    fs::create_dir_all(&scratch)?;
    // The agent runs in its AI's auto, smart, or sandboxed mode with no GitHub login (src/agent/).
    // Programs it starts keep their temporary files in the ask's scratch folder, and Go builds in the
    // reviews' Go build cache, which rounds trim.
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ("WHOOPER_RUN".into(), run.display().to_string()),
        ("TMPDIR".into(), scratch.display().to_string()),
        ("GOCACHE".into(), whooper.go_cache().display().to_string()),
    ];
    if let Some(w) = workspace.as_ref() {
        env.push((
            crate::ask_workspace::ENV.into(),
            w.folder.display().to_string(),
        ));
    }
    let roots: Vec<PathBuf> = std::iter::once(run.to_path_buf())
        .chain(workspace.as_ref().map(|w| w.folder.clone()))
        .collect();
    // Where a fix agent's approvals wait at fixes_level ask, in Whooper's state, and the review as
    // their confirmation names it.
    let approvals = ask.fix.then(|| {
        let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
        let review = format!(
            "{}#{} fix agent",
            ran["repo"].as_str().unwrap_or_default(),
            ran["pr"]
        );
        crate::approvals::Place {
            command: "whooper-ask",
            ..crate::approvals::Place::of(&whooper.state, ask.run_id, review)
        }
    });
    // The watchdog, which stops an agent that shows no activity for [ask] stall_minutes so it resumes
    // below, or at the user's Retry (whooper ask --resume), and keeps asks/<n>.progress.json.
    let watch = crate::watch::Watch::start(crate::watch::Setup {
        file: asks.join(format!("{n}.{PROGRESS}")),
        settings: crate::watch::Settings {
            stall: Duration::from_secs_f64(whooper.limits.ask_stall * 60.0),
        },
        notice: crate::watch::Notice {
            title: "Whooper: answer stalled".into(),
            name: format!("ask {n} of {}", ask.run_id),
        },
        notify: whooper.notify(),
        hosts: vec!["api.github.com".into(), crate::agent::host(agent).into()],
        resume: Some(asks.join(format!("{n}.{RESUME}"))),
    });
    watch.phase("agent", true);
    let deadline = match &remote {
        Some(_) => provider_deadline,
        None => std::time::Instant::now() + Duration::from_secs_f64(minutes * 60.0),
    };
    // The notes a turn on a provider's answer starts with (ask_host::TurnEnd).
    let host_notes = std::cell::RefCell::new(Vec::new());
    let attempt = |resume: Option<&str>, first: Vec<String>| {
        if !first.is_empty() {
            let _ = fsx::write_file(&steps, &first.join("\n"), false);
        }
        // Each agent's transcript of an ask says what the run does as it goes: Devin's is the
        // messages of its ACP server (src/agent/devin.rs).
        let streaming = crate::agent::streams(agent, true).then(|| {
            Streaming::start(
                agent,
                PathBuf::from(format!("{}.transcript.jsonl", prefix.display())),
                asks.join(format!("{n}.partial.md")),
                steps.clone(),
                roots.clone(),
                first,
                Some(watch.progress_clock()),
            )
        });
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let ended = if left.is_zero() {
            Ok(Ended::TimedOut)
        } else if let Some(host) = &host {
            // The watchdog restarts the agent by interrupting the turn (Watch::started_agent).
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            watch.started_agent(cancel.clone());
            let clock = watch.progress_clock();
            let active = || {
                clock.store(
                    jiff::Timestamp::now().as_millisecond(),
                    std::sync::atomic::Ordering::SeqCst,
                )
            };
            let turned = host.borrow_mut().turn(
                json!({
                    "prompt": prompt,
                    "answer": answer,
                    "prefix": prefix,
                    "asked_at": started,
                    "drafts": drafts,
                }),
                deadline,
                &cancel,
                &active,
            );
            turned.and_then(|end| {
                host_notes.borrow_mut().extend(end.notes);
                if matches!(end.ended, Ended::Exited(0)) && !end.answer.trim().is_empty() {
                    fs::write(answer, &end.answer)?;
                }
                Ok(match end.ended {
                    Ended::Exited(0) if end.answer.trim().is_empty() => Ended::Exited(1),
                    ended => ended,
                })
            })
        } else {
            crate::agent::run_watched(
                whooper,
                agent,
                &crate::agent::Job::Ask {
                    prompt: &prompt,
                    answer,
                    prefix,
                    run,
                    workspace: workspace.as_ref().map(|w| w.folder.as_path()),
                    resume,
                    fix: approvals.as_ref(),
                    place: None,
                },
                left,
                None,
                &env,
                Some(&watch),
            )
        };
        if let Some(streaming) = streaming {
            streaming.stop();
        }
        ended
    };
    let mut ended = attempt(
        session.as_ref().map(|s| s.id.as_str()),
        note.into_iter().collect(),
    );
    // The agent no longer has the session, as when Claude Code deleted it after 30 days: the run exits
    // at once, having started none (agent::ask_session).
    if session.is_some()
        && host.is_none()
        && matches!(ended, Ok(Ended::Exited(code)) if code != 0)
        && crate::agent::ask_session(agent, prefix).is_none()
        && watch.recoveries() == 0
    {
        fsx::write_file(&prompt, &whole(), false)?;
        ended = attempt(None, vec![SESSION_LOST.into()]);
    }
    // The watchdog stopped a stalled agent, or the user asked to retry it: the agent resumes the
    // session the cut run was in, told its last turn was cut, with the steps so far and a line that
    // says so; the answer so far stays until the new run writes text. Without a session to resume, it
    // starts anew with the whole prompt. The cut run's transcript keeps its name with .cut-<k>, which
    // no record names.
    loop {
        let why = match watch.take_restart() {
            Some(why) => why,
            // The CLI gave up reaching the model: once the Mac is online, the session resumes.
            None if matches!(ended, Ok(Ended::Exited(crate::agent::DROPPED))) => {
                match watch.wait_online(deadline) {
                    Some(why) => why,
                    None => {
                        // A stop while it waits ends the ask as stopped, and its time limit
                        // passing ends it as timed out, each with a provider conversation's host,
                        // as they do during a turn.
                        let why = if proc::stopping() {
                            Some(Ended::Stopped)
                        } else if std::time::Instant::now() >= deadline {
                            Some(Ended::TimedOut)
                        } else {
                            None
                        };
                        if let Some(why) = why {
                            if let Some(host) = &host {
                                host.borrow().signal();
                            }
                            ended = Ok(why);
                        }
                        break;
                    }
                }
            }
            None => break,
        };
        if matches!(ended, Ok(Ended::Stopped)) {
            break;
        }
        let k = watch.recoveries();
        // A cut turn on a provider leaves its session live (src/ask_host.rs), which goes on.
        let cut_session = match &host {
            Some(_) => Some(String::new()),
            None => crate::agent::ask_session(agent, prefix),
        };
        for file in fsx::entries(asks) {
            let name = fsx::name_of(&file);
            if let Some(rest) = name.strip_prefix(&format!("{n}.transcript.")) {
                let _ = fs::rename(&file, asks.join(format!("{n}.cut-{k}.transcript.{rest}")));
            }
        }
        let mut first: Vec<String> = fsx::read_text(&steps)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        let clock = crate::status::clock(&fsx::now());
        first.push(match &cut_session {
            Some(_) => format!("{why} · resumed at {clock}"),
            None => format!("{why} · started again at {clock}"),
        });
        match &cut_session {
            Some(_) => fsx::write_file(&prompt, CONTINUE, false)?,
            None => fsx::write_file(&prompt, &whole(), false)?,
        }
        eprintln!("whooper-ask: {}", first.last().unwrap());
        ended = attempt(cut_session.as_deref(), first);
    }
    drop(watch);
    let _ = fs::remove_file(asks.join(format!("{n}.{PROGRESS}")));
    let _ = fs::remove_file(asks.join(format!("{n}.{RESUME}")));
    // Whatever the run ended with, the conversation's next ask resumes the session it ran in; one
    // without a folder to keep it in starts anew each time, as before sessions were kept. A session
    // on a provider is its host's (src/ask_host.rs), which keeps it.
    drop(host);
    let mut notes = host_notes.into_inner();
    if remote.is_none()
        && let Some(id) = crate::agent::ask_session(agent, prefix)
    {
        match workspace.as_ref() {
            Some(w) => w.keep_session(whooper, agent, &id, started, drafts.as_ref()),
            None => crate::agent::forget_session(whooper, agent, &id),
        }
    }
    let code = match ended? {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => {
            return Err(die(format!(
                "the ask run passed its {}-minute limit; see {}.*",
                fsx::number(minutes),
                prefix.display()
            )));
        }
        Ended::Exited(crate::agent::DROPPED) => {
            return Err(die(
                "the agent lost its connection to the model, and Whooper could not resume it; Retry asks again",
            ));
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
    notes.push(text.trim().to_string());
    Ok(notes.join("\n\n"))
}

/// Takes a new ask number in asks by writing text as its <n>.prompt.md, the first that doesn't
/// exist: of two asks started at once each takes its own number, and a number an earlier ask, or
/// a chat on a provider (src/ask_chat.rs), took is not used again.
pub fn take_number(asks: &Path, text: &str) -> Result<u64> {
    fs::create_dir_all(asks)?;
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
                return Ok(n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(_) => return Err(die(format!("cannot write {}", path.display()))),
        }
    }
}

/// Where an ask ran: the provider, or with None this Mac, and why on this Mac when its conversation
/// ran on a provider (src/ask_place.rs), for its record.
#[derive(Default)]
struct Placed {
    provider: Option<String>,
    note: Option<String>,
}

/// The checkout folder of the ask's conversation (ask_workspace::take), for the review's head and
/// merge base, or why it has none, for the prompt.
fn take_workspace(
    whooper: &Whooper,
    ask: &AskRun,
) -> std::result::Result<crate::ask_workspace::Workspace, String> {
    let ran = fsx::read_json(&ask.run.join("run.json")).unwrap_or_default();
    let text = |key: &str| ran[key].as_str().filter(|t| !t.is_empty());
    let (Some(repo), Some(head), Some(base)) = (text("repo"), text("head_sha"), text("merge_base"))
    else {
        return Err("the review's run.json names no repo, head, or merge base".into());
    };
    crate::ask_workspace::take(
        whooper,
        repo,
        ask.run,
        ask.run_id,
        &ask.thread.to_string(),
        head,
        base,
        ask.pool,
        ask.fixes,
    )
    .map(|mut workspace| {
        // A fix conversation's agent finds its fix commits in a folder checked out afresh too.
        if ask.fix {
            workspace.restore_fixes(ask.run);
        }
        workspace
    })
    .map_err(|e| {
        let message = e.message.trim_start_matches("whooper: ").trim();
        if message.is_empty() {
            format!("git could not check out {head} and {base}; see the ask's error output")
        } else {
            message.to_string()
        }
    })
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
/// asking while its process answers it, interrupted once that process is gone without an answer, with
/// `error` quoting the last lines it printed when it kept them (whooper_log),
/// stopped when the user stopped it (whooper ask --stop), answered, or failed with `error`. An ask
/// saved before statuses has its answer. One without its answer has `partial`, the answer so far,
/// once its agent started writing one, and one still asking, or stopped, has `steps`, what its agent
/// did so far, such as "Reading diff.patch".
pub fn read_ask(path: &Path) -> Option<Value> {
    let mut saved = fsx::read_json(path)?;
    let n: u64 = fsx::name_of(path).strip_suffix(".json")?.parse().ok()?;
    let mut interrupted = saved["status"] == "asking" && !still_asking(&saved);
    // The ask saves its record before it ends, so one that ended between the read above and the look
    // at its process has its record saved: read again, or it would show as interrupted.
    if interrupted {
        saved = fsx::read_json(path)?;
        interrupted = saved["status"] == "asking" && !still_asking(&saved);
    }
    let object = saved.as_object_mut()?;
    object.entry("id").or_insert(json!(n));
    object.entry("thread").or_insert(json!(n));
    object.entry("status").or_insert(json!("answered"));
    if interrupted {
        object.insert("status".into(), json!("interrupted"));
        // The watchdog's notes, such as "Connection dropped · resumed at 3:47 PM", which it prints as
        // whooper-ask: and adds to the steps, are progress, not why the process died.
        let steps =
            fsx::read_text(&path.with_file_name(format!("{n}.steps.txt"))).unwrap_or_default();
        let noted = |l: &str| {
            l.strip_prefix("whooper-ask: ")
                .is_some_and(|note| steps.lines().any(|s| s == note))
        };
        let printed: Vec<String> = fsx::read_text(&whooper_log(path.parent()?, n))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty() && !noted(l))
            .map(String::from)
            .collect();
        if !printed.is_empty() && object.get("error").is_none_or(Value::is_null) {
            let last = &printed[printed.len().saturating_sub(LOG_LINES)..];
            object.insert(
                "error".into(),
                json!(format!(
                    "the ask's process ended without an answer; it printed:\n{}",
                    last.join("\n")
                )),
            );
        }
    }
    if object["status"] != "answered"
        && let Some(text) = fsx::read_text(&path.with_file_name(format!("{n}.partial.md")))
        && !text.is_empty()
    {
        object.insert("partial".into(), json!(text));
    }
    if (object["status"] == "asking" || object["status"] == "stopped")
        && let Some(text) = fsx::read_text(&path.with_file_name(format!("{n}.steps.txt")))
        && !text.is_empty()
    {
        object.insert("steps".into(), json!(text.lines().collect::<Vec<_>>()));
    }
    // What the watchdog of an ask being answered says, such as that it stalled (src/watch.rs).
    if object["status"] == "asking" {
        let progress = crate::watch::read(&path.with_file_name(format!("{n}.{PROGRESS}")));
        if !progress.is_null() {
            object.insert("progress".into(), progress);
        }
    }
    Some(saved)
}

/// The first ask of the swarm conversation a follow-up (`thread`) or a retry (`retry`) asks in, or
/// None when it asks in no swarm's conversation.
fn swarm_root(run: &Path, thread: Option<&str>, retry: Option<&str>) -> Option<Value> {
    let asks = run.join("asks");
    let read = |n: &str| read_ask(&asks.join(format!("{}.json", n.parse::<u64>().ok()?)));
    let first = match (thread, retry) {
        (Some(n), _) => read(n)?,
        (None, Some(n)) => {
            let old = read(n)?;
            read(&old["thread"].as_u64()?.to_string())?
        }
        (None, None) => return None,
    };
    (!first["swarm"].is_null()).then_some(first)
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

/// How often an ask rewrites its answer so far at most, asks/<n>.partial.md, while its agent writes
/// the answer. Prompting Time tells the page a file changed 250 ms after the first change it hears
/// of, so the page shows the answer grow every half second or so.
const PARTIAL_EVERY: Duration = Duration::from_millis(200);
/// How often the ask looks for new lines in the agent's transcript.
const PARTIAL_LOOK: Duration = Duration::from_millis(50);

/// The answer so far of a run whose transcript says what it does as it goes (agent::events): the
/// text of the newest message of the run itself, not of a subagent it started. A message that calls a
/// tool is followed by another, so the text starts again at each new message; the last message's text
/// is the run's answer. Claude Code writes a message's text as it comes, but the API sends a reply
/// that follows a tool's result all at once when it ends, rather than as it is written (seen with
/// Claude Code 2.1.314 on 2026-12-01), as Devin's ACP server does too (Devin 3000.11.234 on
/// 2026-12-03), and Codex prints each message only whole, so the answer of an ask that reads files
/// shows only at its end; `steps`, one line per tool the run called, says what
/// it does meanwhile.
#[derive(Default)]
pub(crate) struct AnswerSoFar {
    text: String,
    pub(crate) steps: Vec<String>,
    /// Bytes of the transcript after its last whole line.
    rest: Vec<u8>,
    /// Whether a line other than a connection retry came since the last look (Streaming's clock).
    progressed: bool,
}

/// The step an ask shows while its agent tries to reach the model again (Event::Retry).
const RETRYING: &str = "Connection dropped · the agent is trying again";

impl AnswerSoFar {
    /// Takes in bytes agent's transcript gained, and says whether the text changed. roots are the
    /// review's record and the ask's workspace, which the steps name files in by their paths there.
    pub(crate) fn take(&mut self, agent: &str, bytes: &[u8], roots: &[PathBuf]) -> bool {
        self.rest.extend_from_slice(bytes);
        let Some(end) = self.rest.iter().rposition(|&b| b == b'\n') else {
            return false;
        };
        let lines: Vec<u8> = self.rest.drain(..=end).collect();
        let before = self.text.len();
        let mut started = false;
        for line in String::from_utf8_lossy(&lines).lines() {
            let Ok(line) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let events = crate::agent::events(agent, &line);
            // Any line but a connection retry shows the agent at work.
            self.progressed |= !events.contains(&Event::Retry);
            for event in events {
                match event {
                    Event::Message => {
                        self.text.clear();
                        started = true;
                    }
                    Event::Retry => {
                        self.text.clear();
                        started = true;
                        if self.steps.last().map(String::as_str) != Some(RETRYING) {
                            self.steps.push(RETRYING.into());
                        }
                    }
                    Event::Text(text) => self.text.push_str(&text),
                    Event::Tool { name, input } => self.steps.push(step(&name, &input, roots)),
                }
            }
        }
        started || self.text.len() != before
    }
}

/// One line that says what a tool call does, such as "Reading diff.patch" for Read of
/// <run>/diff.patch, "Editing head/api.go" for Edit of <workspace>/head/api.go, or "Running gh pr
/// view 4322" for Bash; a file outside roots is named by its path, and another tool by its name.
fn step(tool: &str, input: &Value, roots: &[PathBuf]) -> String {
    let arg = |key: &str| {
        let text = input[key].as_str().unwrap_or_default();
        let text = roots
            .iter()
            .find_map(|root| Path::new(text).strip_prefix(root).ok())
            .map_or(text.into(), |p| p.display().to_string());
        let line = text.lines().next().unwrap_or_default();
        // A long command or pattern shows its start, which says what it is.
        match line.char_indices().nth(STEP_CHARS) {
            Some((at, _)) => format!("{}…", &line[..at]),
            None => line.to_string(),
        }
    };
    let within = || match arg("path").as_str() {
        "" => String::new(),
        path => format!(" in {path}"),
    };
    match tool {
        "Read" => format!("Reading {}", arg("file_path")),
        "Edit" | "MultiEdit" => format!("Editing {}", arg("file_path")),
        "Write" => format!("Writing {}", arg("file_path")),
        "Grep" => format!("Searching for {}{}", arg("pattern"), within()),
        "Glob" => format!("Finding files named {}{}", arg("pattern"), within()),
        "Skill" => format!("Loading the {} skill", arg("skill")),
        "Bash" => {
            // A program named by its path, as whooper ask-read is, shows by its name.
            let command = arg("command");
            let program = command.split(' ').next().unwrap_or_default();
            let name = program.rsplit('/').next().unwrap_or(program);
            format!("Running {name}{}", &command[program.len()..])
        }
        "WebFetch" => format!("Fetching {}", arg("url")),
        "WebSearch" => format!("Searching the web for {}", arg("query")),
        // Devin's get_output, which waits for a command its exec tool moved to the background.
        "get_output" => "Waiting for a command".into(),
        // An MCP tool, mcp__<server>__<tool>, by its own name.
        _ => format!("Using {}", tool.rsplit("__").next().unwrap_or(tool)),
    }
}

/// The most characters a step shows of a tool call's argument.
const STEP_CHARS: usize = 100;

/// The thread that keeps asks/<n>.partial.md, the answer so far, and asks/<n>.steps.txt, one line
/// per tool call so far, while the agent writes its transcript.
pub(crate) struct Streaming {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl Streaming {
    /// Starts reading transcript as it grows, and rewriting partial with the answer so far and steps
    /// with the steps so far, at most every PARTIAL_EVERY. A new message's text replaces the last
    /// message's only once it has some, so the answer so far never goes blank. roots are the folders
    /// the steps name files in by their paths there (AnswerSoFar::take); first are steps Whooper took
    /// before the agent's, which the list starts with; clock, when given, gets the time of each read
    /// that found the agent at work (watch::Watch::progress_clock).
    pub(crate) fn start(
        agent: &str,
        transcript: PathBuf,
        partial: PathBuf,
        steps: PathBuf,
        roots: Vec<PathBuf>,
        first: Vec<String>,
        clock: Option<std::sync::Arc<std::sync::atomic::AtomicI64>>,
    ) -> Streaming {
        use std::io::{Read, Seek, SeekFrom};
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let agent = agent.to_string();
        let thread = std::thread::spawn(move || {
            let mut answer = AnswerSoFar {
                steps: first,
                ..AnswerSoFar::default()
            };
            let (mut read, mut written, mut stepped) = (0u64, String::new(), 0);
            let mut last = std::time::Instant::now()
                .checked_sub(PARTIAL_EVERY)
                .unwrap_or_else(std::time::Instant::now);
            loop {
                let last_look = stopping.load(std::sync::atomic::Ordering::Acquire);
                if let Ok(mut file) = fs::File::open(&transcript) {
                    let mut bytes = Vec::new();
                    if file.seek(SeekFrom::Start(read)).is_ok()
                        && file.read_to_end(&mut bytes).is_ok()
                    {
                        read += bytes.len() as u64;
                        answer.take(&agent, &bytes, &roots);
                        if std::mem::take(&mut answer.progressed)
                            && let Some(clock) = &clock
                        {
                            clock.store(
                                jiff::Timestamp::now().as_millisecond(),
                                std::sync::atomic::Ordering::SeqCst,
                            );
                        }
                    }
                }
                let due = last_look || last.elapsed() >= PARTIAL_EVERY;
                if due && answer.steps.len() != stepped {
                    if fsx::write_file(&steps, &answer.steps.join("\n"), false).is_ok() {
                        stepped = answer.steps.len();
                    }
                    last = std::time::Instant::now();
                }
                if due && !answer.text.is_empty() && answer.text != written {
                    if fsx::write_file(&partial, &answer.text, false).is_ok() {
                        written.clone_from(&answer.text);
                    }
                    last = std::time::Instant::now();
                }
                if last_look {
                    return;
                }
                std::thread::sleep(PARTIAL_LOOK);
            }
        });
        Streaming { stop, thread }
    }

    /// Writes the answer so far once more, from the transcript as the agent left it, and stops.
    pub(crate) fn stop(self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(text: &str) -> String {
        json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "content_block_delta", "index": 0,
                         "delta": {"type": "text_delta", "text": text}}})
        .to_string()
            + "\n"
    }

    fn run() -> &'static [PathBuf] {
        static ROOTS: std::sync::LazyLock<Vec<PathBuf>> = std::sync::LazyLock::new(|| {
            vec![
                PathBuf::from("/state/runs/r1"),
                PathBuf::from("/cache/checkouts/o-r/ask-0"),
            ]
        });
        &ROOTS
    }

    fn start() -> String {
        json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "message_start", "message": {}}})
        .to_string()
            + "\n"
    }

    #[test]
    fn elapsed_seconds_reads_ps_etime() {
        assert_eq!(elapsed_seconds("00:07"), Some(7));
        assert_eq!(elapsed_seconds("12:34"), Some(12 * 60 + 34));
        assert_eq!(elapsed_seconds("01:02:03"), Some(3723));
        assert_eq!(elapsed_seconds("2-01:02:03"), Some(2 * 86400 + 3723));
        assert_eq!(elapsed_seconds("x"), None);
    }

    #[test]
    fn the_answer_so_far_is_the_newest_messages_text_from_whole_lines() {
        let mut answer = AnswerSoFar::default();
        let first = start() + &delta("Let me read ") + &delta("the diff.");
        // Half a line waits for the rest of it.
        let (a, b) = first.split_at(first.len() - 7);
        assert!(answer.take("claude", a.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read ");
        assert!(answer.take("claude", b.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read the diff.");
        // A subagent's text, a tool's input, and other lines change nothing.
        let other = json!({"type": "stream_event", "parent_tool_use_id": "t1",
               "event": {"type": "content_block_delta",
                         "delta": {"type": "text_delta", "text": "inner"}}})
        .to_string()
            + "\n"
            + &json!({"type": "stream_event", "parent_tool_use_id": null,
               "event": {"type": "content_block_delta",
                         "delta": {"type": "input_json_delta", "partial_json": "{"}}})
            .to_string()
            + "\n{\"type\": \"assistant\"}\nnot json\n";
        assert!(!answer.take("claude", other.as_bytes(), run()));
        assert_eq!(answer.text, "Let me read the diff.");
        // A new message starts the text again.
        assert!(answer.take(
            "claude",
            (start() + &delta("It hides **a** change.")).as_bytes(),
            run()
        ));
        assert_eq!(answer.text, "It hides **a** change.");
    }

    #[test]
    fn a_codex_runs_answer_so_far_is_its_newest_message_and_its_steps_its_commands_searches_and_edits()
     {
        let mut answer = AnswerSoFar::default();
        let events = include_str!("../tests/fixtures/codex-events.jsonl");
        let roots = [PathBuf::from(
            "/home/sam/.local/state/whooper/runs/20310727T010246Z-12",
        )];
        assert!(answer.take("codex", events.as_bytes(), &roots));
        assert!(
            answer
                .text
                .starts_with("No. In PR `example-org/example-repo#12`")
        );
        let steps: Vec<String> = answer
            .steps
            .iter()
            .map(|s| s.chars().take(40).collect())
            .collect();
        assert_eq!(
            steps,
            [
                "Running ls -la /home/sam/.local/state/wh",
                "Running find /home/sam/.local/state/whoo",
                "Running find /home/sam/.claude/skills -m",
                "Searching the web for latest Python rele",
                "Writing /home/sam/work/notes.txt",
            ]
        );
    }

    #[test]
    fn the_steps_are_a_line_per_tool_call_of_the_run_itself() {
        let call = |parent: Value, name: &str, input: Value| {
            json!({"type": "assistant", "parent_tool_use_id": parent,
                   "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}})
            .to_string()
                + "\n"
        };
        let mut answer = AnswerSoFar::default();
        let lines = call(Value::Null, "Read", json!({"file_path": "/state/runs/r1/diff.patch"}))
            + &call(Value::Null, "Grep", json!({"pattern": "readConfig", "path": "/state/runs/r1/head"}))
            // A subagent's call adds nothing.
            + &call(json!("t9"), "Read", json!({"file_path": "/elsewhere"}))
            + &call(Value::Null, "Bash", json!({"command": "gh pr view 4322\necho done"}))
            + &call(Value::Null, "Bash", json!({"command": "/opt/whooper/bin/whooper ask-read pr 4322"}))
            + &call(Value::Null, "Skill", json!({"skill": "go-engineering"}))
            + &call(Value::Null, "Glob", json!({"pattern": "**/*.go"}))
            + &call(Value::Null, "Read", json!({"file_path": "/Users/me/notes.md"}))
            + &call(Value::Null, "mcp__github__get_pr", json!({}))
            + &call(Value::Null, "Edit", json!({"file_path": "/cache/checkouts/o-r/ask-0/head/api.go"}))
            + &call(Value::Null, "Write", json!({"file_path": "/state/runs/r1/asks/1.tmp/x.go"}))
            + &call(Value::Null, "Bash", json!({"command": "x".repeat(STEP_CHARS + 5)}))
            + &call(Value::Null, "get_output", json!({"shell_id": "e597f9"}));
        // The steps don't change the answer so far.
        assert!(!answer.take("claude", lines.as_bytes(), run()));
        assert_eq!(
            answer.steps,
            [
                "Reading diff.patch",
                "Searching for readConfig in head",
                "Running gh pr view 4322",
                "Running whooper ask-read pr 4322",
                "Loading the go-engineering skill",
                "Finding files named **/*.go",
                "Reading /Users/me/notes.md",
                "Using get_pr",
                "Editing head/api.go",
                "Writing asks/1.tmp/x.go",
                &format!("Running {}…", "x".repeat(STEP_CHARS)),
                "Waiting for a command",
            ]
        );
    }
}
