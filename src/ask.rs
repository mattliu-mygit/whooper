//! wooper ask: starts an Ask conversation about a review, a chat of eevee-chat's, or goes on with one
//! (src/ask_chat.rs).

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::agent::Agent;
use crate::config::Wooper;
use crate::fsx::{self, Exit, Result};

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("wooper-ask: {}", message.into()))
}

/// wooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]]
/// [--wait] [--json] starts an Ask conversation, a chat that a host keeps (src/ask_chat.rs), and
/// wooper ask <run-id> --chat <id> ... goes on with it. --quote is text the user selected in the
/// review, and --from where it sits, such as a section's name or path:line. Its prompt is made here
/// first, so a finding or a run it can't ask about is refused now rather than as its turn starts. A
/// review a live wooper review still runs gets no ask.
pub fn ask(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--chat") {
        let Some((run_id, rest)) = args.split_first().filter(|(r, _)| !r.starts_with("--")) else {
            return Err(die("usage: wooper ask <run-id> --chat <id> ..."));
        };
        return crate::ask_chat::command(&Wooper::load()?.state, run_id, rest);
    }
    let usage = || {
        die(
            "usage: wooper ask <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]] [--wait] [--json], or wooper ask <run-id> --chat <id> ...",
        )
    };
    let (mut run_id, mut question, mut finding) = (None, None, None);
    let (mut quote, mut from, mut as_json, mut wait) = (None, None, false, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--finding" => finding = Some(rest.next().ok_or_else(usage)?.clone()),
            "--quote" => quote = Some(rest.next().ok_or_else(usage)?.clone()),
            "--from" => from = Some(rest.next().ok_or_else(usage)?.clone()),
            "--json" => as_json = true,
            "--wait" => wait = true,
            _ if arg.starts_with("--") => return Err(usage()),
            _ if run_id.is_none() => run_id = Some(arg.clone()),
            _ if question.is_none() => question = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    if from.is_some() && quote.is_none() {
        return Err(die(
            "--from says where the --quote text sits, so it needs --quote",
        ));
    }
    if quote.as_deref().is_some_and(|q| q.trim().is_empty()) {
        return Err(die("the --quote text is empty"));
    }
    let (Some(run_id), Some(question)) = (
        run_id.filter(|r| !r.is_empty()),
        question.filter(|q| !q.is_empty()),
    ) else {
        return Err(usage());
    };
    let wooper = Wooper::load()?;
    let state = &wooper.state;
    let run = crate::status::run_dir(state, &run_id, "wooper-ask")?;
    match fsx::read_object(&run.join("run.json")) {
        Some(_) => {
            if let Some(pid) = crate::status::running_runs(state).get(&run_id) {
                return Err(die(format!(
                    "the review is still running, in process {pid}; ask again once it ends"
                )));
            }
        }
        None if run.join("failure.txt").is_file() => {}
        None => {
            return Err(die(format!(
                "no run {run_id} in {}",
                state.join("runs").display()
            )));
        }
    };
    // The review's next conversation starts with what the user chose for it (ask-choose without
    // --chat), else on [jobs] ask's AI at its ask_model.
    let ask_agent = wooper.agent("ask");
    let Some(choice) = crate::ask_chat::next_choice(&run, &wooper.values)
        .filter(|choice| Agent::from_name(choice.ai.name()).is_some())
    else {
        return Err(die(format!(
            "{} ran on {ask_agent}, which Wooper cannot run",
            run.display()
        )));
    };
    let agent = choice.ai.name();
    let context = crate::prompt::AskContext {
        finding: finding.as_deref(),
        quote: quote.as_deref(),
        from: from.as_deref(),
    };
    crate::prompt::ask(&wooper, agent, &run, &question, &context)?;
    // A conversation idle past ask_workspace::IDLE lets its checkout folder go, so its services
    // stop even while no host runs.
    crate::ask_workspace::free_idle(&wooper);
    crate::ask_chat::start(
        state,
        &run,
        &run_id,
        &choice,
        &question,
        quote.as_deref(),
        from.as_deref(),
        finding.as_deref(),
        wait,
        as_json,
    )
}

/// Takes a new ask number in asks by writing text as its <n>.prompt.md, the first that doesn't
/// exist: of two chats started at once each takes its own number, and a number one took is not
/// used again. A chat on a provider, a question's or a swarm agent's, names its environments by it
/// (src/ask_chat.rs), which wooper clean --ask finds them by.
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
