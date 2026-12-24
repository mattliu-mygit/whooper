//! whooper fixes: makes a fix for each comment of a review the user included, so the comments with
//! one clear answer can carry it. An agent, the review's fix agent chat (src/ask_chat.rs) in a swarm
//! checkout of its own (ask_workspace::Pool::Swarm) on the swarm's AI and its fixes_model
//! (Whooper::fixes_model), first confirms each comment holds, then fixes only nits, bug fixes, and
//! redundant code whose fix changes only the code the comment is about and its tests, one commit per
//! comment, and lists what it did in .whooper-fixes/fixes.json (schemas/fixes.json). As its session
//! closes once each turn ends, Whooper saves each commit as a patch in fixes/<n>/ in the run folder,
//! with whether it applies alone on the review's head. Running it again asks the same chat about the
//! comments that have no fix yet. A re-review that
//! carries drafts in from the PR's earlier review carries their fixes that still apply on its head too
//! (carry).
//!
//! The agent runs at [agents.<agent>] fixes_level: by default full on Devin and Claude Code, which
//! runs every command, such as installing dependencies, running tests, or committing, without asking
//! but those Whooper's deny list names (src/agent/deny.rs), and auto on Codex, whose sandbox runs
//! them in the fix's checkout; at ask each command its mode wouldn't run on its own waits in the
//! chat for the user's confirmed answer (whooper approval ... --chat <id>, src/answer.rs); auto on
//! Devin and Claude, the mode every other ask runs in, refuses those.

use std::collections::BTreeMap;

use eevee::events::EndReason;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::ask_chat::Kind;
use crate::config::Whooper;
use crate::fsx::{self, Exit, Object, Result};
use eevee_chat::ChatId;
use eevee_os::spawn::Spawn;

/// The folder of a run's fix generations, each in a numbered folder of its own.
pub const DIR: &str = "fixes";
/// Where a fix agent writes fixes.json: a folder in its working directory, the head checkout of its
/// workspace, the only place its mode lets it write. It never commits it.
pub const OUT: &str = ".whooper-fixes";
/// What a fix agent writes last in OUT.
const FILE: &str = "fixes.json";
/// The comments a generation asked the agent to fix, each {id, at, label, text}, written before its
/// ask starts.
const SENT: &str = "comments.json";
/// What Whooper made of the agent's fixes.json when the generation's ask ended (collect).
const RESULT: &str = "result.json";
/// In DIR, the fixes a new checkout of the conversation could not commit again (restore_list), by
/// comment ID, each its generation's number: not fixed until a later collect of that generation, or a
/// newer generation, makes it again.
const UNRESTORED: &str = "unrestored.json";

/// The fixes of run that did not restore (UNRESTORED).
fn unrestored(run: &Path) -> Object {
    fsx::read_object(&run.join(DIR).join(UNRESTORED)).unwrap_or_default()
}

fn write_unrestored(run: &Path, lost: &Object) {
    let path = run.join(DIR).join(UNRESTORED);
    if lost.is_empty() {
        let _ = fs::remove_file(path);
    } else {
        let _ = eevee_os::fs::write_atomic(&path, fsx::pretty(&json!(lost)).as_bytes(), 0o600);
    }
}

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-fixes: {}", message.into()))
}

/// The folder of generation n of run's fixes.
pub fn folder(run: &Path, n: u64) -> PathBuf {
    run.join(DIR).join(n.to_string())
}

/// The numbers of run's fix generations, oldest first.
fn generations(run: &Path) -> Vec<u64> {
    let mut numbers: Vec<u64> = fsx::entries(&run.join(DIR))
        .iter()
        .filter(|p| p.is_dir())
        .filter_map(|p| fsx::name_of(p).parse().ok())
        .collect();
    numbers.sort_unstable();
    numbers
}

/// The question a fix generation's ask asks: the rule, the steps, and fixes.json's shape, then the
/// comments; `again` for a generation after the first, in the same conversation, and `carried` for a
/// first one whose checkout has the fixes carried from the PR's earlier review committed (carry).
pub fn brief(comments: &[Value], again: bool, carried: bool) -> String {
    let opening = match (again, carried) {
        (true, _) => {
            "Fixes again: the comments below have no fix yet. Fix them as before, on top of your earlier commits."
        }
        (false, true) => {
            "Fixes: make the fix for each review comment below that has one clear answer, one commit per comment, so the reviewer can push them with the review. Your workspace has the review's head checked out, with the fixes Whooper carried from the PR's earlier review committed on top, which your fixes.json lists already, and the merge base beside it."
        }
        (false, false) => {
            "Fixes: make the fix for each review comment below that has one clear answer, one commit per comment, so the reviewer can push them with the review. Your workspace has the review's head checked out and the merge base beside it."
        }
    };
    let listed: Vec<String> = comments
        .iter()
        .map(|c| {
            format!(
                "- {} at {} ({}):\n  {}",
                c["id"].as_str().unwrap_or_default(),
                c["at"].as_str().unwrap_or_default(),
                c["label"].as_str().unwrap_or_default(),
                c["text"].as_str().unwrap_or_default().replace('\n', "\n  ")
            )
        })
        .collect();
    format!(
        "{opening}

For each comment, in order:
1. Confirm it holds at the head: read the code it names, and run or write a check when that settles it. If it does not hold, change nothing and record status doesnt_hold with the evidence in reason.
2. Fix only nits, bug fixes, and removing redundant code. Never delete a feature or make a design decision, such as a schema, a table, an API's shape, or reworking a large part of the PR. Fix only when the fix changes just the code the comment is about and its tests, and adds no new file, public API, dependency, or migration. Never choose one of several reasonable behaviors, such as which of two conflicting values wins, what a fallback returns, or whether to add a flag, a gate, or a setting, even when the comment calls the current behavior a bug. When a fix would break one of these rules, change nothing and record status declined with why in reason, such as \"needs a schema change\"; for a choice of behavior, say which choice the author needs to make, such as \"the author must choose whether the file's value or the flag's wins\".
3. Make the smallest change that fixes it, with a test when it fixes a bug; run the nearest tests; commit only that change with `git commit -m \"Fix: <the comment's title>\"`. Record status fixed, commit (the full SHA, from git rev-parse HEAD), what you changed in reason, and tests_run, each command you ran and whether it passed.

Commit each fix on top of the last; change another comment's commit only when asked to change its fix. Write {OUT}/{FILE} in your working directory last, and never commit it, as schemas/fixes.json in Whooper's folder says: [{{\"comment\": \"<id>\", \"status\": \"fixed\" or \"declined\" or \"doesnt_hold\", \"reason\": \"…\", \"commit\": \"<sha>\" or null, \"tests_run\": [\"…\"]}}], one entry for every comment you were asked about in this conversation, and write it again after any change. Whooper saves each commit as a patch under its comment.

Your answer: each comment's status in one line. Push, post, and comment nowhere.

The comments:
{}",
        listed.join("\n")
    )
}

/// whooper fixes <run-id> [--json]: starts a fix agent on the review's included comments that have no
/// fix yet, a message in the review's fix agent chat, which a host serves after this command ends
/// (ask_chat::start_job), saying which chat and generation it is.
pub fn fixes(args: &[String]) -> Result<()> {
    let usage = || die("usage: whooper fixes <run-id> [--json]");
    let (mut run_id, mut as_json) = (None, false);
    for arg in args {
        match arg.as_str() {
            "--json" => as_json = true,
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    let run_id = run_id.ok_or_else(usage)?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-fixes")?;
    // Refused before a generation is reserved, as launch would refuse it.
    crate::config::fixes_local()?;
    let (n, count) = reserve(&run, wanted(&run))?;
    let chat = launch(&whooper, &run, &run_id, n)?;
    if as_json {
        println!(
            "{}",
            fsx::pretty(
                &json!({"run_id": run_id, "fixes": n, "chat": chat.as_str(), "comments": count})
            )
        );
    } else {
        println!(
            "Started fixing {} in chat {chat}; the fixes show under their comments once it is done.",
            fsx::plural(count, "comment", "comments")
        );
    }
    Ok(())
}

/// Reserves run's next fix generation: refuses a submitted review, one whose fix agent still runs, and
/// one with no included comment to fix, comments being what wanted gave; writes the comments in the
/// generation's folder, under the next free number. Returns that number and how many comments it fixes.
pub fn reserve(run: &Path, comments: Vec<Value>) -> Result<(u64, usize)> {
    if run.join("submit.json").exists() {
        return Err(die("the review was submitted, so its comments take no fix"));
    }
    if read_all(run)["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|j| j["status"] == "fixing")
    {
        return Err(die("its fix agent still runs; ask again once it ends"));
    }
    if comments.is_empty() {
        return Err(die("no included comment needs a fix"));
    }
    let n = next_generation(run)?;
    eevee_os::fs::write_atomic(
        &folder(run, n).join(SENT),
        fsx::pretty(&json!(comments)).as_bytes(),
        0o600,
    )?;
    Ok((n, comments.len()))
}

/// The newest generation of run that asked the fix agent for fixes (reserve wrote its comments),
/// which the fix agent's chat collects into as each of its sessions closes, a follow-up the user
/// asked in it too.
pub fn newest(run: &Path) -> Option<u64> {
    generations(run)
        .into_iter()
        .rfind(|&n| folder(run, n).join(SENT).is_file())
}

/// Makes run's next generation's folder, under the next free number, and returns that number.
fn next_generation(run: &Path) -> Result<u64> {
    fs::create_dir_all(run.join(DIR))?;
    let mut n: u64 = 1;
    while let Err(e) = fs::create_dir(folder(run, n)) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.into());
        }
        n += 1;
    }
    Ok(n)
}

/// For whooper-review, once it carried drafts in from the earlier review from (src/carried.rs): carries
/// into run the current fix there of each comment it carried, so the fixer doesn't make it again. A fix
/// carries when it is fixed and not stale there, its comment's text is the same here, each fix it
/// depends on carries too, and it applies on run's head after those and after every fix carried before
/// it, as submit and a fresh checkout of the fix conversation commit them, in order (in_order); git
/// checks that in clone, the repo's clone, which holds the head, in a throwaway index (applies). A
/// rebase with no code change carries every one; one the new head changed under is fixed again.
/// Saves them as a new generation with no ask, whose result.json's carried_from names the earlier run:
/// each fix with its patch copied, its comment's ID and dependencies by the IDs here, whether it applies
/// alone on the head, and carried_from, the run, generation, and comment it came from. Returns how many
/// it carried.
pub fn carry(clone: &Path, run: &Path, from: &Path) -> Result<usize> {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let Some(head) = ran["head_sha"].as_str().filter(|h| is_sha(h)) else {
        return Ok(0);
    };
    let now = crate::prompt::draft_comments(run).unwrap_or_default();
    // Each carried comment's ID here, by its ID in the earlier review.
    let ids: BTreeMap<String, String> = crate::carried::comments(run)
        .iter()
        .filter_map(|c| {
            let id = c["id"].as_str()?.to_string();
            Some((c["carried"]["id"].as_str()?.to_string(), id))
        })
        .collect();
    let shown = read_all(from)["comments"].clone();
    let (ordered, _) = in_order(from, |old, n| {
        let fix = &shown[old];
        fix["generation"] == json!(n)
            && fix["status"] == "fixed"
            && fix["stale"] == false
            && ids
                .get(old)
                .is_some_and(|id| now[id]["text"] == fix["text"])
    });
    // Each fix carried, with the earlier fixes it needs, by their IDs there.
    let mut carried: Vec<(&Included, Vec<String>)> = Vec::new();
    for fix in &ordered {
        let needs: Vec<String> = shown[&fix.comment]["depends_on"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(String::from))
            .collect();
        if !needs
            .iter()
            .all(|d| carried.iter().any(|(c, _)| c.comment == *d))
        {
            continue;
        }
        // What it needs and what those need, in the order carried.
        let mut under: Vec<&str> = needs.iter().map(String::as_str).collect();
        for (c, its) in carried.iter().rev() {
            if under.contains(&c.comment.as_str()) {
                under.extend(its.iter().map(String::as_str));
            }
        }
        let after = |only: bool| -> Vec<&Path> {
            carried
                .iter()
                .filter(|(c, _)| !only || under.contains(&c.comment.as_str()))
                .map(|(c, _)| c.patch.as_path())
                .chain([fix.patch.as_path()])
                .collect()
        };
        if applies(clone, head, &after(true)) && applies(clone, head, &after(false)) {
            carried.push((fix, needs));
        }
    }
    if carried.is_empty() {
        return Ok(0);
    }
    let n = next_generation(run)?;
    let into = folder(run, n);
    let (mut fixes, mut sent) = (Vec::new(), Vec::new());
    for (i, (fix, needs)) in carried.iter().enumerate() {
        let (old, id) = (&fix.comment, &ids[&fix.comment]);
        let was = &shown[old];
        let name = format!("{i}.patch");
        fs::copy(&fix.patch, into.join(&name))?;
        let mut entry = json!({"comment": id, "status": "fixed", "reason": was["reason"],
            "commit": was["commit"], "text": now[id]["text"], "patch": name,
            "applies_alone": needs.is_empty() || applies(clone, head, &[&fix.patch]),
            "carried_from": {"run_id": fsx::name_of(from), "generation": was["generation"], "comment": old}});
        if was["tests_run"].is_array() {
            entry["tests_run"] = was["tests_run"].clone();
        }
        if entry["applies_alone"] == false {
            entry["depends_on"] = json!(needs.iter().map(|d| &ids[d]).collect::<Vec<_>>());
        }
        fixes.push(entry);
        let c = &now[id];
        sent.push(json!({"id": id, "at": c["at"], "label": c["label"], "text": c["text"]}));
    }
    eevee_os::fs::write_atomic(
        &into.join(SENT),
        fsx::pretty(&json!(sent)).as_bytes(),
        0o600,
    )?;
    let result =
        json!({"fixes": fixes, "dropped": [], "problem": null, "carried_from": fsx::name_of(from)});
    eevee_os::fs::write_atomic(&into.join(RESULT), fsx::pretty(&result).as_bytes(), 0o600)?;
    Ok(fixes.len())
}

/// Whether run has fixes carry carried in.
fn has_carried(run: &Path) -> bool {
    generations(run).into_iter().any(|n| {
        fsx::read_json(&folder(run, n).join(RESULT)).is_some_and(|r| r["carried_from"].is_string())
    })
}

/// Asks the fix agent for generation n of run, which reserve wrote: its brief as a message in the
/// review's fix agent chat, which the first generation starts on the swarm's AI, its fixes_model, and
/// [fixes] timeout_minutes (ask_chat::start_job). Refuses when eevee's config runs asks on a provider,
/// since the fix conversation runs on this Mac only (config::fixes_local), and removes the generation
/// when it fails to start. Returns the chat's id.
pub fn launch(whooper: &Whooper, run: &Path, run_id: &str, n: u64) -> Result<ChatId> {
    let started = crate::config::fixes_local().and_then(|()| {
        let brief = question(whooper, run, n)?;
        let agent = whooper.agent("swarm");
        let job = crate::ask_chat::Job {
            kind: Kind::Fixes,
            model: whooper.fixes_model(&agent),
            minutes: Some(whooper.limits.fixes_timeout),
            agent,
        };
        crate::ask_chat::start_job(&whooper.state, run, run_id, job, &brief)
    });
    started.map_err(|e| {
        let _ = fs::remove_dir_all(folder(run, n));
        Exit::new(
            e.code,
            e.message
                .replacen("whooper-ask:", "whooper-fixes:", 1)
                .replacen("whooper:", "whooper-fixes:", 1),
        )
    })
}

/// The comments a new generation fixes: each draft comment the user included, but a question or a
/// request for evidence, which have no fix, and one whose fix is current (fixed, for the comment's
/// text as it is now).
pub fn wanted(run: &Path) -> Vec<Value> {
    let fixed = read_all(run)["comments"].clone();
    let Some(Value::Object(drafts)) = crate::prompt::draft_comments(run) else {
        return vec![];
    };
    drafts
        .into_iter()
        .filter(|(id, c)| {
            c["included"] == true
                && c["label"] != "question"
                && c["label"] != "evidence"
                && !(fixed[id]["status"] == "fixed" && fixed[id]["stale"] == false)
        })
        .map(|(id, c)| json!({"id": id, "at": c["at"], "label": c["label"], "text": c["text"]}))
        .collect()
}

/// The message that asks the fix agent for generation n: the brief, for a later generation one that
/// says it goes on in the same chat, so the agent keeps its checkout and commits.
fn question(whooper: &Whooper, run: &Path, n: u64) -> Result<String> {
    let comments = fsx::read_json(&folder(run, n).join(SENT))
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| die(format!("no fix generation {n} in {}", run.display())))?;
    let again = fixer(&whooper.state, run).is_some();
    let carried = !again && has_carried(run);
    let mut question = brief(&comments, again, carried);
    // Builds and tests run in the review's sandbox, not on this Mac (src/sandbox_check.rs).
    if let Some(note) = crate::sandbox_check::fix_note(run) {
        question = format!("{question}\n\n{note}");
    }
    Ok(question)
}

/// The review's fix agent chat, once its first generation started it.
fn fixer(state: &Path, run: &Path) -> Option<crate::ask_chat::JobChat> {
    crate::ask_chat::jobs(state, run)
        .into_iter()
        .find(|job| job.settings.kind == Kind::Fixes)
}

/// git in folder, with no external diff tool from the environment; what it printed, or its error
/// output.
fn git(folder: &Path, args: &[&str], index: Option<&Path>) -> std::result::Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args(args)
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .stdin(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let out = command.output_locked().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Whether text names a commit as fixes.json may: 7 to 40 hex digits, so git never reads it as an
/// option.
fn is_sha(text: &str) -> bool {
    (7..=40).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads fixes.json from the fix agent's working directory, head, into generation n of run: each entry
/// that fits schemas/fixes.json and names a comment the conversation was asked about, with its
/// comment's text then; for each fixed one, its commit as a patch (git format-patch), which must sit
/// on top of the review's head, whether it applies alone on the head, and else the earlier fixes it
/// depends on. Writes result.json, with the
/// entries it dropped and why, or the problem that kept it from reading any.
pub fn collect(head: &Path, run: &Path, n: u64) {
    let into = folder(run, n);
    let result = read_fixes(head, run, &into).unwrap_or_else(|problem| json!({"problem": problem}));
    let _ = eevee_os::fs::write_atomic(&into.join(RESULT), fsx::pretty(&result).as_bytes(), 0o600);
    // The generation's fixes are what the agent listed now, from a checkout whose fixes.json left out
    // those that did not restore.
    let mut lost = unrestored(run);
    lost.retain(|_, k| *k != json!(n));
    write_unrestored(run, &lost);
}

fn read_fixes(head: &Path, run: &Path, into: &Path) -> std::result::Result<Value, String> {
    let written = head.join(OUT).join(FILE);
    if !written.is_file() {
        return Err(format!("the agent ended without writing {FILE}"));
    }
    let list = fsx::read_json(&written)
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| format!("{FILE} is not a JSON list"))?;
    let schema = fsx::read_json(&crate::config::root().join("schemas/fixes.json"))
        .ok_or("Whooper has no schemas/fixes.json")?;
    let reviewed = fsx::read_json(&run.join("run.json")).unwrap_or_default()["head_sha"]
        .as_str()
        .filter(|h| is_sha(h))
        .ok_or("the review's run.json names no head")?
        .to_string();
    // Each comment the conversation was asked about, with its text as the newest generation sent it.
    let mut sent = Object::new();
    for k in generations(run) {
        for c in fsx::read_json(&folder(run, k).join(SENT))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
        {
            sent.insert(c["id"].as_str().unwrap_or_default().to_string(), c);
        }
    }
    // The fixes carry carried in, by comment ID, with their patches: one the agent lists again with the
    // same change, as restore_list gave it, stays carried.
    let mut carried = BTreeMap::new();
    for k in generations(run) {
        let result = fsx::read_json(&folder(run, k).join(RESULT)).unwrap_or_default();
        for f in result["fixes"].as_array().into_iter().flatten() {
            if let (true, Some(id), Some(name)) = (
                result["carried_from"].is_string(),
                f["comment"].as_str(),
                f["patch"].as_str(),
            ) {
                let patch = fsx::read_text(&folder(run, k).join(name)).unwrap_or_default();
                carried.insert(id.to_string(), (f["carried_from"].clone(), patch));
            }
        }
    }
    let (mut fixes, mut dropped) = (Vec::new(), Vec::new());
    for (i, entry) in list.iter().enumerate() {
        let place = format!("{FILE}[{i}]");
        if let Err(why) = crate::schema::check(entry, &schema["items"], &place) {
            dropped.push(json!(why));
            continue;
        }
        let id = entry["comment"].as_str().unwrap_or_default();
        let Some(comment) = sent.get(id) else {
            dropped.push(json!(format!(
                "{place} names comment {id}, which it was not asked to fix"
            )));
            continue;
        };
        let mut fix = entry.clone();
        fix["text"] = comment["text"].clone();
        if entry["status"] == "fixed" {
            let commit = entry["commit"].as_str().unwrap_or_default();
            let patch = is_sha(commit)
                .then_some(())
                .ok_or_else(|| "it is not a commit's SHA".to_string())
                .and_then(|()| {
                    git(
                        head,
                        &["merge-base", "--is-ancestor", &reviewed, commit],
                        None,
                    )
                })
                .and_then(|_| {
                    (git(head, &["rev-parse", commit], None)?.trim() != reviewed)
                        .then_some(())
                        .ok_or_else(|| "it is the head itself".to_string())
                })
                .and_then(|()| git(head, &["format-patch", "-1", "--stdout", commit], None))
                .and_then(|p| {
                    (!p.trim().is_empty())
                        .then_some(p)
                        .ok_or_else(|| "it changes nothing".into())
                });
            let patch = match patch {
                Ok(patch) => patch,
                Err(why) => {
                    dropped.push(json!(format!(
                        "{place}: commit {commit} is no fix on top of the review's head: {why}"
                    )));
                    continue;
                }
            };
            let name = format!("{i}.patch");
            fs::write(into.join(&name), &patch).map_err(|e| e.to_string())?;
            fix["patch"] = json!(name);
            fix["applies_alone"] = json!(applies(head, &reviewed, &[&into.join(&name)]));
            if let Some((from, before)) = carried.get(id)
                && changes(before) == changes(&patch)
            {
                fix["carried_from"] = from.clone();
            }
        }
        fixes.push(fix);
    }
    // A fix that doesn't apply alone depends on each earlier fix under its commit after which it
    // applies; when no one of them is enough, on all of those that touch a file it touches.
    let committed: Vec<(String, String, PathBuf)> = fixes
        .iter()
        .filter_map(|f| {
            let id = f["comment"].as_str()?.to_string();
            Some((
                id,
                f["commit"].as_str()?.to_string(),
                into.join(f["patch"].as_str()?),
            ))
        })
        .collect();
    let touched = |commit: &str| -> Vec<String> {
        git(
            head,
            &["diff", "--name-only", &format!("{commit}^"), commit],
            None,
        )
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
    };
    for fix in fixes.iter_mut().filter(|f| f["applies_alone"] == false) {
        let commit = fix["commit"].as_str().unwrap_or_default().to_string();
        let patch = into.join(fix["patch"].as_str().unwrap_or_default());
        let under: Vec<&(String, String, PathBuf)> = committed
            .iter()
            .filter(|(_, c, _)| *c != commit)
            .filter(|(_, c, _)| {
                git(head, &["merge-base", "--is-ancestor", c, &commit], None).is_ok()
            })
            .collect();
        let mut depends: Vec<&String> = under
            .iter()
            .filter(|(_, _, before)| applies(head, &reviewed, &[before, &patch]))
            .map(|(id, _, _)| id)
            .collect();
        if depends.is_empty() {
            let files = touched(&commit);
            depends = under
                .iter()
                .filter(|(_, c, _)| touched(c).iter().any(|f| files.contains(f)))
                .map(|(id, _, _)| id)
                .collect();
        }
        fix["depends_on"] = json!(depends);
    }
    Ok(json!({"fixes": fixes, "dropped": dropped, "problem": null}))
}

/// The lines a patch adds and removes, file by file, without its header, line numbers, or blob IDs,
/// which differ for the same change committed on another head.
fn changes(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .skip_while(|l| !l.starts_with("diff --git "))
        .filter(|l| l.starts_with(['+', '-']) || l.starts_with("diff --git "))
        .collect()
}

/// Whether patches apply one after another on commit head, checked in a throwaway index, so no
/// checkout changes.
fn applies(folder: &Path, head: &str, patches: &[&Path]) -> bool {
    let Ok(dir) = tempfile::tempdir() else {
        return false;
    };
    let index = dir.path().join("index");
    git(folder, &["read-tree", head], Some(&index)).is_ok()
        && patches.iter().all(|p| {
            let p = p.display().to_string();
            git(folder, &["apply", "--cached", &p], Some(&index)).is_ok()
        })
}

/// The run's fixes for whooper show: `jobs`, each generation oldest first, with its number, the fix
/// agent's chat, and its status: fixing while that chat is busy (ask_chat::jobs) and the generation
/// is the newest, which its turns collect into, then done once Whooper read its fixes.json, or failed
/// with why when the turn ended without one it could read, and needs_you while what the agent asks
/// waits in the chat for the user's answer; and
/// `comments`, by comment ID, the
/// newest fix of each, with its status, reason, commit, tests_run, patch (the patch's text), whether
/// it applies alone and what it depends on, whether it is stale, made for a text the comment no longer
/// has, and whether it is included (fix_included).
pub fn read_all(run: &Path) -> Value {
    let fixer = run
        .parent()
        .and_then(Path::parent)
        .and_then(|state| fixer(state, run));
    let drafts = crate::submit::read_drafts(run).unwrap_or_default();
    let now = crate::prompt::draft_comments(run).unwrap_or_default();
    let lost = unrestored(run);
    let newest = newest(run);
    let (mut jobs, mut comments) = (Vec::new(), Object::new());
    for n in generations(run) {
        let into = folder(run, n);
        let result = fsx::read_json(&into.join(RESULT));
        let (Some(fixer), true) = (&fixer, into.join(SENT).is_file()) else {
            // A generation carry made from an earlier review's fixes asked no agent, and has no
            // job to show.
            if let Some(r) = result.as_ref().filter(|r| r["carried_from"].is_string()) {
                add_fixes(r, n, &into, &now, &lost, &mut comments);
            }
            continue;
        };
        // The fix agent's chat collects into the newest generation, a follow-up the user asked in
        // it too, so its turn is that generation's.
        let (status, problem) = match (&result, &fixer.ended) {
            _ if Some(n) == newest && fixer.busy => ("fixing", Value::Null),
            // Whooper reads fixes.json as the session closes, before the chat reads as ended.
            (Some(r), _) if r["problem"].is_null() => ("done", Value::Null),
            (Some(r), _) => ("failed", r["problem"].clone()),
            (None, Some((EndReason::Interrupted, _))) => {
                ("failed", json!("the fix agent was stopped"))
            }
            (None, ended) => (
                "failed",
                json!(
                    ended
                        .as_ref()
                        .and_then(|(_, error)| error.as_deref())
                        .unwrap_or("the fix agent ended without its fixes")
                ),
            ),
        };
        // At fixes_level ask, what the agent asks waits in its chat for the user's answer.
        let needs_you = status == "fixing" && fixer.status == eevee_chat::format::Status::NeedsYou;
        jobs.push(json!({"id": n, "chat": fixer.id.as_str(), "status": status, "problem": problem, "dropped": result.as_ref().map(|r| r["dropped"].clone()), "needs_you": needs_you}));
        if let Some(r) = &result {
            add_fixes(r, n, &into, &now, &lost, &mut comments);
        }
    }
    let included: Vec<bool> = comments
        .keys()
        .map(|id| fix_included(id, &comments, &drafts))
        .collect();
    for (fix, included) in comments.values_mut().zip(included) {
        fix["included"] = json!(included);
    }
    json!({"jobs": jobs, "comments": comments})
}

/// Puts each fix of generation n's result, in folder into, in comments by comment ID, over an older one
/// of its comment, as read_all shows it, with its patch's text, whether it is stale given the drafts'
/// comments now, and its generation; a fix that did not restore (lost) takes its comment's out.
fn add_fixes(
    result: &Value,
    n: u64,
    into: &Path,
    now: &Value,
    lost: &Object,
    comments: &mut Object,
) {
    for fix in result["fixes"].as_array().into_iter().flatten() {
        let id = fix["comment"].as_str().unwrap_or_default().to_string();
        // A fix that did not restore is gone with an older one of its comment.
        if lost.get(&id) == Some(&json!(n)) {
            comments.remove(&id);
            continue;
        }
        let mut fix = fix.clone();
        let stale = now[&id]["text"] != fix["text"];
        let patch = fix["patch"]
            .as_str()
            .and_then(|name| fsx::read_text(&into.join(name)));
        fix["patch"] = json!(patch);
        fix["stale"] = json!(stale);
        fix["generation"] = json!(n);
        if let Some(f) = fix.as_object_mut() {
            for key in ["commit", "applies_alone", "depends_on", "carried_from"] {
                f.entry(key).or_insert(Value::Null);
            }
        }
        comments.insert(id, fix);
    }
}

/// Whether the newest fix of comment id, among fixes by comment ID, is included: the user's choice in
/// drafts (fix_included), else whether it is fixed, current, and either applies alone or depends only
/// on fixes included by this same rule whose comments the drafts include too, as included pushes them.
/// The page's protocol.ts (fixIncluded) applies the same rule to the drafts it holds.
fn fix_included(id: &str, fixes: &Object, drafts: &Value) -> bool {
    // through: the fixes whose dependencies are being decided, so a cycle includes none of them.
    fn by_default(id: &str, fixes: &Object, drafts: &Value, through: &mut Vec<String>) -> bool {
        if let Some(choice) = drafts["findings"][id]["fix_included"].as_bool() {
            return choice;
        }
        let Some(fix) = fixes.get(id) else {
            return false;
        };
        if fix["status"] != "fixed" || fix["stale"] != false || through.iter().any(|t| t == id) {
            return false;
        }
        if fix["applies_alone"] == true {
            return true;
        }
        let needs: Vec<String> = fix["depends_on"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(String::from))
            .collect();
        through.push(id.to_string());
        let all = !needs.is_empty()
            && needs.iter().all(|d| {
                drafts["findings"][d]["included"] == true && by_default(d, fixes, drafts, through)
            });
        through.pop();
        all
    }
    by_default(id, fixes, drafts, &mut Vec::new())
}

/// Writes OUT/FILE in head, a fix conversation's checkout made afresh, as its agent last wrote it:
/// each comment's newest entry over every generation, as patches_in_order restores each comment's
/// newest patch, each fixed one's commit the one restored, (patch, commit) pairs, made again from its
/// patch (ask_workspace::Workspace::restore_fixes), so the conversation's next ask collects its fixes
/// as before rather than finding no FILE. A fix whose patch was not restored is left out: its old
/// commit is not in the checkout, though the clone still has it, and collect would save it as fixed
/// again. Its generation records it (UNRESTORED), so read_all, and what submit pushes, no longer count
/// it as fixed though the generation's result.json still lists it, until the agent makes it again.
pub fn restore_list(run: &Path, head: &Path, restored: &[(PathBuf, String)]) {
    // None until a generation's ask ended: the first one's agent finds no FILE.
    let mut list: Option<Vec<Value>> = None;
    let mut lost = unrestored(run);
    for n in generations(run) {
        let Some(result) = fsx::read_json(&folder(run, n).join(RESULT)) else {
            continue;
        };
        let list = list.get_or_insert_default();
        for mut fix in result["fixes"].as_array().cloned().into_iter().flatten() {
            let id = fix["comment"].as_str().unwrap_or_default().to_string();
            list.retain(|f| f["comment"] != fix["comment"]);
            if let Some(name) = fix["patch"].as_str() {
                let patch = folder(run, n).join(name);
                let Some((_, commit)) = restored.iter().find(|(p, _)| *p == patch) else {
                    // An older fix a newer generation's entry replaces is recorded too, harmlessly.
                    lost.insert(id, json!(n));
                    continue;
                };
                fix["commit"] = json!(commit);
            }
            // What collect, or carry, added to the agent's entry.
            if let Some(f) = fix.as_object_mut() {
                for key in [
                    "text",
                    "patch",
                    "applies_alone",
                    "depends_on",
                    "carried_from",
                ] {
                    f.remove(key);
                }
            }
            list.push(fix);
        }
    }
    write_unrestored(run, &lost);
    let Some(list) = list else {
        return;
    };
    let _ = fs::create_dir_all(head.join(OUT));
    let _ = eevee_os::fs::write_atomic(
        &head.join(OUT).join(FILE),
        fsx::pretty(&json!(list)).as_bytes(),
        0o600,
    );
}

/// A fix whooper submit --with-fixes pushes: its comment's ID and its patch.
pub struct Included {
    pub comment: String,
    pub patch: PathBuf,
}

/// The fixes whooper submit --with-fixes pushes, in the order they apply: the newest fix of each
/// comment the drafts include whose fix they include too (read_all's included), in the order the agent
/// made them, generation by generation and each in its fixes.json's order, but after the fixes it
/// depends on. Refuses one that depends on a fix left out, which would not apply without it.
pub fn included(run: &Path) -> Result<Vec<Included>> {
    let shown = read_all(run)["comments"].clone();
    let now = crate::prompt::draft_comments(run).unwrap_or_default();
    let (ordered, missing) = in_order(run, |id, n| {
        shown[id]["generation"] == json!(n)
            && shown[id]["status"] == "fixed"
            && shown[id]["included"] == true
            && now[id]["included"] == true
    });
    if !missing.is_empty() {
        crate::fail!(
            "whooper-submit: nothing pushed or posted: these fixes need fixes that are left out:\n{}Include those with bin/whooper draft <run-id> include-fix <id>, or leave these out with leave-out-fix.",
            missing.concat()
        );
    }
    Ok(ordered)
}

/// Every patch of run's fix conversation, the newest fix of each comment that has one, in the order
/// included gives them but whether or not the user included them: the commits the conversation's
/// checkout held, for a new checkout to have them again (ask_workspace::Workspace::restore_fixes).
pub fn patches_in_order(run: &Path) -> Vec<PathBuf> {
    in_order(run, |_, _| true)
        .0
        .into_iter()
        .map(|f| f.patch)
        .collect()
}

/// The newest fix of each comment, generation by generation and each in its fixes.json's order, that
/// has a patch and that keep takes, given its comment's ID and its generation, each after the fixes it
/// depends on; and a line for each fix it depends on that is not among them.
fn in_order(run: &Path, keep: impl Fn(&str, u64) -> bool) -> (Vec<Included>, Vec<String>) {
    // Each comment's newest patch, the newest generation's last, with what it depends on.
    let mut made: Vec<(String, PathBuf, Vec<String>)> = Vec::new();
    let lost = unrestored(run);
    for n in generations(run) {
        let result = fsx::read_json(&folder(run, n).join(RESULT)).unwrap_or_default();
        for fix in result["fixes"].as_array().into_iter().flatten() {
            let id = fix["comment"].as_str().unwrap_or_default().to_string();
            made.retain(|(c, _, _)| *c != id);
            let restored = lost.get(&id) != Some(&json!(n));
            if let (true, true, Some(name)) = (restored, keep(&id, n), fix["patch"].as_str()) {
                let needs = fix["depends_on"].as_array().into_iter().flatten();
                let needs = needs.filter_map(|d| d.as_str().map(String::from)).collect();
                made.push((id, folder(run, n).join(name), needs));
            }
        }
    }
    let mut ordered: Vec<Included> = Vec::new();
    let mut missing = Vec::new();
    // Each fix after those it needs; made holds no cycle, since a fix depends only on earlier commits.
    fn place(
        at: usize,
        made: &[(String, PathBuf, Vec<String>)],
        ordered: &mut Vec<Included>,
        missing: &mut Vec<String>,
    ) {
        let (id, patch, needs) = &made[at];
        if ordered.iter().any(|f| f.comment == *id) {
            return;
        }
        for need in needs {
            match made.iter().position(|(c, _, _)| c == need) {
                Some(before) => place(before, made, ordered, missing),
                None => missing.push(format!("  the fix for {id} needs the fix for {need}\n")),
            }
        }
        ordered.push(Included {
            comment: id.clone(),
            patch: patch.clone(),
        });
    }
    for at in 0..made.len() {
        place(at, &made, &mut ordered, &mut missing);
    }
    (ordered, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sha_is_hex_and_never_an_option() {
        assert!(is_sha("1a2b3c4"));
        assert!(is_sha(&"f".repeat(40)));
        assert!(!is_sha("--output=x"));
        assert!(!is_sha("HEAD"));
        assert!(!is_sha("abc"));
    }

    #[test]
    fn the_brief_lists_each_comment_with_its_place_and_label() {
        let comments =
            [json!({"id": "2", "at": "a.txt:2", "label": "nit", "text": "Trim it.\nTwice."})];
        let first = brief(&comments, false, false);
        assert!(first.starts_with("Fixes: make the fix"), "{first}");
        assert!(
            first.contains("- 2 at a.txt:2 (nit):\n  Trim it.\n  Twice."),
            "{first}"
        );
        assert!(first.contains(".whooper-fixes/fixes.json"), "{first}");
        assert!(brief(&comments, true, false).starts_with("Fixes again:"));
        assert!(brief(&comments, false, true).contains("carried from the PR's earlier review"));
    }

    #[test]
    fn the_brief_declines_a_fix_that_chooses_between_behaviors() {
        let first = brief(&[], false, false);
        for rule in [
            "Never choose one of several reasonable behaviors",
            "which of two conflicting values wins, what a fallback returns, or whether to add a flag, a gate, or a setting",
            "even when the comment calls the current behavior a bug",
            "say which choice the author needs to make",
        ] {
            assert!(first.contains(rule), "{rule}\n---\n{first}");
        }
    }

    #[test]
    fn a_fix_is_included_by_default_when_the_fixes_it_depends_on_are() {
        let fix = |alone: bool, needs: &[&str]| json!({"status": "fixed", "stale": false, "applies_alone": alone, "depends_on": needs});
        let fixes: Object = serde_json::from_value(json!({
            "1": fix(true, &[]), "3": fix(false, &["1"]), "6": fix(false, &["3"]),
            "7": fix(false, &[]), "8": fix(false, &["9"]),
            "2": {"status": "fixed", "stale": true, "applies_alone": true},
            "4": fix(false, &["2"]), "5": {"status": "declined"}
        }))
        .unwrap();
        let shown = |drafts: Value| {
            let mut ids: Vec<&String> = fixes
                .keys()
                .filter(|id| fix_included(id, &fixes, &drafts))
                .collect();
            ids.sort();
            ids
        };
        // Every comment included, with choice's fix_included or included over its own.
        let choose = |id: &str, choice: Value| {
            let mut drafts = json!({"findings": {}});
            for c in ["1", "2", "3", "4", "5", "6", "7", "8"] {
                drafts["findings"][c] = json!({"included": true});
            }
            for (key, value) in choice.as_object().unwrap() {
                drafts["findings"][id][key] = value.clone();
            }
            drafts
        };
        let fix_of = |id: &str, include: bool| choose(id, json!({"fix_included": include}));
        // 7 applies nowhere, 8 needs a comment with no fix, 4 a stale fix.
        assert_eq!(shown(choose("1", json!({}))), ["1", "3", "6"]);
        assert_eq!(shown(fix_of("1", false)), Vec::<&String>::new());
        assert_eq!(shown(fix_of("3", false)), ["1"]);
        assert_eq!(shown(fix_of("2", true)), ["1", "2", "3", "4", "6"]);
        // A dependency counts only while its comment is included too, as submit pushes it.
        assert_eq!(shown(choose("1", json!({"included": false}))), ["1"]);
        assert_eq!(shown(choose("3", json!({"included": false}))), ["1", "3"]);
        // The dependent's own choice still wins.
        let mut chosen = choose("1", json!({"included": false}));
        chosen["findings"]["3"]["fix_included"] = json!(true);
        assert_eq!(shown(chosen), ["1", "3", "6"]);
        assert_eq!(shown(fix_of("5", true)), ["1", "3", "5", "6"]);
    }
}
