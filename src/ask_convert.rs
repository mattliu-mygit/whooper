//! Converts the Ask conversations Whooper kept before eevee-chat (src/ask.rs's asks/<n>.json) into
//! chats (src/ask_chat.rs), once, as whooper run's host starts: for each review whose asks/ holds a
//! conversation that converts, asks/ is first copied whole to asks.bak-<date>-<time>/ beside it, then
//! each such conversation becomes a chat listed in the run's chats.json, and its asks' files leave
//! asks/, so the next start finds nothing to convert, but for each ask's <n>.prompt.md: whooper ask
//! takes a new ask's number by creating the first <n>.prompt.md that doesn't exist (src/ask.rs), so
//! the prompt stays to keep its number taken, and a later swarm, capture, or fix ask gets a new one,
//! not one a draft comment's `ask` may still name. Every reader of asks/ lists asks by <n>.json, so
//! the prompt alone shows as no ask and converts no more.
//!
//! A conversation converts when it is a plain one the user started: not a swarm agent's, a
//! capture's, or a fix agent's, which stay on today's path, nor one with an ask still being
//! answered, which converts at a later start. Its chat holds each question, its answer, or the
//! answer so far of one that failed or was stopped, how each turn ended, and a note saying where the
//! original is, with the follow-ups that were queued and not sent. Its checkout folder becomes the
//! chat's, and the chat resumes the agent session the folder kept, where eevee still can; otherwise
//! its next message starts a new one, with a note (eevee-chat).
//!
//! A conversation that ran on a provider (its first ask's `place`) stays there as a chat, under its
//! number, which its environments' labels carry (ask_chat::Settings::ask). The host that may still
//! hold its session (src/ask_host.rs) is stopped first, which saves the session one last time and
//! deletes its environment; one that doesn't end within HOST_END leaves the conversation for a later
//! start. Its session archive and its checkouts' patches move into the chat's folder, `provider/`,
//! and the chat resumes the session the archive holds.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eevee::events::EndReason;
use eevee_chat::HostId;
use eevee_chat::format::Item;
use eevee_chat::store::{Change, FileStore, Step, Store};
use serde_json::{Value, json};

use crate::fsx;

/// Converts every review's conversations that convert; says what it did on whooper run's output.
pub fn convert_all(state: &Path) {
    let mut runs: Vec<_> = fsx::entries(&state.join("runs"))
        .into_iter()
        .filter(|run| run.join("asks").is_dir())
        .collect();
    runs.sort();
    for run in runs {
        match convert(state, &run) {
            Ok(0) => {}
            Ok(n) => println!(
                "=== converted {} of {} to chats; the old ones are in its asks.bak-*",
                fsx::plural(n, "Ask conversation", "Ask conversations"),
                fsx::name_of(&run)
            ),
            Err(why) => eprintln!(
                "whooper-run: kept {}'s Ask conversations as they were: {why}",
                fsx::name_of(&run)
            ),
        }
    }
}

/// How long the conversion waits for the host of a conversation on a provider to end: its last save
/// and its environment's delete.
const HOST_END: Duration = Duration::from_secs(120);

/// Whether the conversation whose asks are `asks`, oldest first, converts (the module says when).
fn converts(asks: &[Value]) -> bool {
    let first = &asks[0];
    ["swarm", "capture", "fixes"]
        .iter()
        .all(|key| first[*key].is_null())
        && asks.iter().all(|ask| ask["status"] != "asking")
}

/// Whether no host holds conversation thread's session in asks any longer: stops the one that
/// does, if any, and waits for it to end, at most HOST_END.
fn host_ended(asks: &Path, run_id: &str, thread: u64) -> bool {
    let lock = asks.join(format!("{thread}.host.lock"));
    if !lock.exists() {
        return true;
    }
    crate::ask_host::stop_host(asks, run_id, thread);
    let deadline = Instant::now() + HOST_END;
    loop {
        match crate::lock::try_exclusive(&lock) {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => return false,
        }
    }
}

/// Converts run's conversations that convert, and returns how many did.
pub fn convert(state: &Path, run: &Path) -> std::result::Result<usize, String> {
    let all: Vec<Value> = crate::ask::ask_files(run)
        .iter()
        .filter_map(|p| crate::ask::read_ask(p))
        .collect();
    let mut threads: Vec<Vec<Value>> = Vec::new();
    for ask in all {
        match threads.iter_mut().find(|t| t[0]["thread"] == ask["thread"]) {
            Some(thread) => thread.push(ask),
            None => threads.push(vec![ask]),
        }
    }
    threads.retain(|t| t[0]["id"] == t[0]["thread"] && converts(t));
    let asks = run.join("asks");
    let run_id = fsx::name_of(run);
    threads.retain(|t| {
        let thread = t[0]["id"].as_u64().unwrap_or(0);
        let ended = t[0]["place"].is_null() || host_ended(&asks, &run_id, thread);
        if !ended {
            eprintln!(
                "whooper-run: kept {run_id}'s Ask conversation {thread} as it was: its host on the provider didn't end within {} s",
                HOST_END.as_secs()
            );
        }
        ended
    });
    if threads.is_empty() {
        return Ok(0);
    }
    let stamp = jiff::Timestamp::now().strftime("%Y%m%d-%H%M%S").to_string();
    let name = format!("asks.bak-{stamp}");
    copy(&asks, &run.join(&name))?;
    let store = FileStore::new(state).map_err(|e| e.message)?;
    let host = HostId::new().map_err(|e| e.message)?;
    let mut queue = crate::ask::read_queue(run);
    for thread in &threads {
        let key = thread[0]["id"].to_string();
        let queued: Vec<String> = queue
            .as_object_mut()
            .and_then(|q| q.remove(&key))
            .and_then(|q| q.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|q| q.as_str().map(str::to_string))
            .collect();
        let mut note = format!(
            "Converted from Whooper's earlier format for Ask conversations; the original is in asks.bak-{stamp}/ of the review's folder."
        );
        if !queued.is_empty() {
            note.push_str(&format!(
                " These follow-ups were queued and not sent: {}",
                queued.join(" · ")
            ));
        }
        let chat = write(&store, &host, run, &run_id, thread, note)?;
        crate::ask_chat::list(run, &chat).map_err(|e| e.message)?;
        for ask in thread {
            let n = ask["id"].to_string();
            for file in fsx::entries(&asks) {
                let name = fsx::name_of(&file);
                if name.starts_with(&format!("{n}.")) && name != format!("{n}.prompt.md") {
                    let _ = fs::remove_dir_all(&file).or_else(|_| fs::remove_file(&file));
                }
            }
        }
    }
    let queue_file = run.join("asks/queue.json");
    if queue.as_object().is_some_and(|q| q.is_empty()) {
        let _ = fs::remove_file(&queue_file);
    } else {
        let _ = eevee_os::fs::write_atomic(&queue_file, fsx::pretty(&queue).as_bytes(), 0o600);
    }
    Ok(threads.len())
}

/// Writes thread's chat, as a host writes a turn's items, under a claim it gives up after, and
/// hands it the conversation's checkout folder and session.
fn write(
    store: &FileStore,
    host: &HostId,
    run: &Path,
    run_id: &str,
    thread: &[Value],
    note: String,
) -> std::result::Result<eevee_chat::ChatId, String> {
    let first = &thread[0];
    let text = |value: &Value| value.as_str().map(str::to_string);
    let provider = text(&first["place"]);
    let settings = crate::ask_chat::Settings {
        run_id: run_id.to_string(),
        agent: text(&first["agent"]).unwrap_or_else(|| "claude".into()),
        quote: text(&first["quote"]),
        from: text(&first["from"]),
        finding: text(&first["finding"]),
        started_at: text(&first["started_at"]).unwrap_or_default(),
        ask: provider.as_ref().and_then(|_| first["id"].as_u64()),
        provider,
    };
    let carried = settings.ask.is_some();
    let agent = json!(settings.agent);
    let chat = store
        .create(
            settings.to_json(),
            Some(crate::ask_chat::context(run, run_id)),
        )
        .map_err(|e| e.message)?;
    store.claim(&chat, host).map_err(|e| e.message)?;
    let mut steps: Vec<Step> = items(thread, note).into_iter().map(Step::Item).collect();
    let local = hand_over(run_id, &first["id"], &chat, &first["agent"]);
    let session = match carried {
        true => carry_over(
            &run.join("asks"),
            &first["id"],
            &store.folder(&chat),
            &agent,
        )?,
        false => local,
    };
    if let Some(session) = session {
        steps.push(Step::Session(session));
    }
    steps.push(Step::Release);
    for step in steps {
        let host = host.clone();
        store
            .update(&chat, Change::Host { host, step })
            .map_err(|e| e.message)?;
    }
    Ok(chat)
}

/// The chat's items for the asks of a conversation, oldest first, then note.
fn items(thread: &[Value], note: String) -> Vec<Item> {
    let mut items = Vec::new();
    let mut next = 0;
    let mut id = || {
        next += 1;
        format!("converted-{next}")
    };
    for ask in thread {
        let at = ask["started_at"]
            .as_str()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok())
            .map_or(0, |t| t.as_millisecond().max(0) as u64);
        items.push(Item::User {
            id: id(),
            text: ask["question"].as_str().unwrap_or_default().to_string(),
            at,
        });
        let said = ask["answer"]
            .as_str()
            .or_else(|| ask["partial"].as_str())
            .filter(|t| !t.is_empty());
        if let Some(text) = said {
            items.push(Item::Assistant {
                id: id(),
                text: text.to_string(),
                streaming: false,
            });
        }
        let (reason, error) = match ask["status"].as_str() {
            Some("answered") => (EndReason::Completed, None),
            Some("failed") => (
                EndReason::Failed,
                Some(ask["error"].as_str().unwrap_or("it failed").to_string()),
            ),
            _ => (EndReason::Interrupted, None),
        };
        items.push(Item::Ended {
            id: id(),
            reason,
            error,
        });
    }
    items.push(Item::Note {
        id: id(),
        text: note,
    });
    items
}

/// Hands the checkout folder of conversation `thread` of run_id, if one still holds it, to chat,
/// and returns the agent session it kept, when agent ran it.
fn hand_over(
    run_id: &str,
    thread: &Value,
    chat: &eevee_chat::ChatId,
    agent: &Value,
) -> Option<String> {
    let owner = format!("{run_id}/{thread}");
    let record_of = |folder: &Path| folder.join(crate::ask_workspace::RECORD);
    let folder = fsx::entries(&crate::checkouts::checkouts_dir())
        .iter()
        .flat_map(|top| fsx::entries(top))
        .find(|folder| {
            fsx::name_of(folder).starts_with("ask-")
                && fsx::read_json(&record_of(folder))
                    .is_some_and(|r| r["conversation"] == json!(owner))
        })?;
    let _held = crate::lock::try_exclusive(&folder).ok()??;
    let mut record = fsx::read_json(&record_of(&folder))?;
    record["conversation"] = json!(format!("{run_id}/chat-{chat}"));
    let session = (record["session"]["agent"] == *agent)
        .then(|| record["session"]["id"].as_str().map(str::to_string))
        .flatten();
    // The chat keeps its session in eevee-chat's store, so the folder forgets it, and letting the
    // folder go deletes it no more.
    if let Some(object) = record.as_object_mut() {
        object.remove("session");
    }
    eevee_os::fs::write_atomic(&record_of(&folder), fsx::pretty(&record).as_bytes(), 0o600).ok()?;
    session
}

/// Moves what conversation `thread` on a provider carries, its session archive and its
/// checkouts' patches (asks/<thread>.state.tar.gz and .workspace/), into the chat's folder, where
/// the chat's session on the provider takes them (ask_chat::Asks::equip_on), and returns the
/// session the archive holds, when agent ran it.
fn carry_over(
    asks: &Path,
    thread: &Value,
    folder: &Path,
    agent: &Value,
) -> std::result::Result<Option<String>, String> {
    let kept = folder.join("provider");
    fs::create_dir_all(&kept).map_err(|e| format!("can't make {}: {e}", kept.display()))?;
    let mut archived = false;
    for (from, to) in [("state.tar.gz", "state.tar.gz"), ("workspace", "workspace")] {
        let from = asks.join(format!("{thread}.{from}"));
        if from.exists() {
            fs::rename(&from, kept.join(to))
                .map_err(|e| format!("can't move {}: {e}", from.display()))?;
            archived |= to == "state.tar.gz";
        }
    }
    let record = fsx::read_json(&asks.join(format!("{thread}.state.json")));
    Ok(record
        .filter(|r| archived && r["agent"] == *agent)
        .and_then(|r| r["id"].as_str().map(str::to_string)))
}

/// Copies folder `from` to `to`, with everything in it.
fn copy(from: &Path, to: &Path) -> std::result::Result<(), String> {
    let failed = |what: &str, path: &Path, error: std::io::Error| {
        format!("can't {what} {}: {error}", path.display())
    };
    fs::create_dir_all(to).map_err(|error| failed("make", to, error))?;
    for entry in fs::read_dir(from).map_err(|error| failed("read", from, error))? {
        let entry = entry.map_err(|error| failed("read", from, error))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if source.is_dir() {
            copy(&source, &target)?;
        } else if source.is_file() {
            fs::copy(&source, &target).map_err(|error| failed("copy", &source, error))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swarm_capture_fix_and_running_conversations_stay() {
        let plain = json!({"id": 1, "thread": 1, "status": "answered"});
        assert!(converts(std::slice::from_ref(&plain)));
        for key in ["swarm", "capture", "fixes"] {
            let mut first = plain.clone();
            first[key] = json!(1);
            assert!(!converts(&[first]), "{key}");
        }
        // A conversation on a provider converts too, staying there.
        let provider = json!({"id": 2, "thread": 1, "status": "answered", "place": "fake"});
        assert!(converts(&[plain.clone(), provider]));
        let asking = json!({"id": 2, "thread": 1, "status": "asking"});
        assert!(!converts(&[plain, asking]));
    }

    #[test]
    fn each_ask_becomes_its_question_its_answer_and_how_it_ended() {
        let thread = [
            json!({"question": "Why?", "answer": "Because.", "status": "answered", "started_at": "2026-12-01T00:00:00Z"}),
            json!({"question": "And?", "partial": "So far", "status": "stopped"}),
            json!({"question": "Then?", "status": "failed", "error": "no answer"}),
        ];
        let items = items(&thread, "Converted.".into());
        let kinds: Vec<String> = items
            .iter()
            .map(|i| {
                serde_json::to_value(i).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "user",
                "assistant",
                "ended",
                "user",
                "assistant",
                "ended",
                "user",
                "ended",
                "note"
            ]
        );
        assert!(matches!(&items[0], Item::User { at, .. } if *at > 0));
        assert!(matches!(
            &items[5],
            Item::Ended {
                reason: EndReason::Interrupted,
                ..
            }
        ));
        assert!(
            matches!(&items[7], Item::Ended { reason: EndReason::Failed, error: Some(e), .. } if e == "no answer")
        );
    }
}
