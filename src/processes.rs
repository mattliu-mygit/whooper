//! whooper processes: what the page's Processes tab lists, in three parts.
//!
//! - stuck: work that waits on the user. A review whose submit pushed its fixes and then failed to
//!   post it (status's unposted), unless the user marked the review done; a teardown script that
//!   failed (src/cleanups.rs); a teardown script still pending a minute after it was left, whose
//!   checkout folder no process holds, so neither its review nor its watcher will run it; and a
//!   running review whose watchdog saw no progress (progress.json's stalled_since).
//! - running: each live Whooper process of this state folder, from one ps call, each joined to the
//!   record that says what it does: run.lock and round.lock, the PR locks under locks/, the asks'
//!   records, the kept sandboxes' records, and the pending teardowns. A process that no record of
//!   this state names, such as a test's Whooper with a state folder of its own, isn't listed, and
//!   a process's own children, such as a review's steps and its agent, are part of its row.
//! - left_behind: what a round's sweep removes (clean::left_in_state), and the kept sandboxes'
//!   records whose keeper is gone, which the next round's sweep starts a keeper for.
//!
//! whooper status counts the stuck part only (stuck_count), from the reviews it already read, so its
//! number on the sidebar means "needs you" and costs status no other read.
//!
//! The tab's buttons act through two more modes, each only on what list would show now, read again
//! inside the command. --stop <id> stops a running item as its own command does: a review as whooper
//! stop does, an ask or fix agent as whooper ask --stop does, a sync or whooper sandbox run by its
//! process tree, after ps says the process still runs that command, and a sandbox keeper's sandbox
//! is deleted, unless a live process uses it. It refuses whooper run and its round, which Pause
//! holds back, and the helpers that end on their own (an ask's host, a provider cleanup, a teardown
//! watcher): stopping a keeper's or a cleanup's process early would leave environments on the
//! provider. --clear removes what left_behind lists: what a round's sweep removes, and for each
//! kept sandbox's record with no keeper, a keeper, which deletes its sandbox once it is due.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use eevee_sandbox::spawn::Spawn;
use serde_json::{Value, json};

use crate::fsx::{self, Object, Result};
use crate::{cleanups, kept, lock, status};

/// How long a teardown script may stay pending with its checkout folder free before it counts as
/// stuck: its watcher, whooper cleanup --pending, looks every 250 ms, so one still pending after a
/// minute has no watcher left.
const PENDING_GRACE: Duration = Duration::from_secs(60);

/// One process as ps lists it: its ID, its parent's, how many seconds it has run, and its command line.
#[derive(Debug, PartialEq)]
struct Row {
    pid: i64,
    ppid: i64,
    age: i64,
    command: String,
}

impl Row {
    /// The Whooper command the process runs and its arguments, by its command line: whooper review
    /// item.json, or whooper-review item.json from before commands became subcommands; None for
    /// any other program.
    fn whooper(&self) -> Option<(&str, Vec<&str>)> {
        let mut words = self.command.split_whitespace();
        let program = words.next()?;
        let name = program.rsplit('/').next().unwrap_or(program);
        if name == "whooper" {
            let sub = words.next()?;
            return Some((sub, words.collect()));
        }
        Some((name.strip_prefix("whooper-")?, words.collect()))
    }
}

/// Every process, from one ps call; none when ps fails.
fn ps() -> Vec<Row> {
    let Ok(out) = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,etime=,command="])
        .output_locked()
    else {
        return vec![];
    };
    parse_ps(&String::from_utf8_lossy(&out.stdout))
}

/// The rows of ps -o pid=,ppid=,etime=,command= output, skipping lines it can't read.
fn parse_ps(text: &str) -> Vec<Row> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let ppid = fields.next()?.parse().ok()?;
            let age = crate::watch::seconds(fields.next()?)? as i64;
            let command = fields.collect::<Vec<_>>().join(" ");
            (!command.is_empty()).then_some(Row {
                pid,
                ppid,
                age,
                command,
            })
        })
        .collect()
}

/// What a run reviews, as rows name it: widgets#12 for a PR of example-org/widgets, the repo's name
/// for local work, or the run's ID when its run.json can't be read.
fn run_name(state: &Path, run_id: &str) -> String {
    let item = fsx::read_object(&state.join("runs").join(run_id).join("run.json"));
    let repo = item.as_ref().and_then(|i| fsx::str_of(i, "repo"));
    let repo = repo.map(|r| r.rsplit('/').next().unwrap_or(r));
    match (repo, item.as_ref().and_then(|i| i.get("pr")?.as_i64())) {
        (Some(repo), Some(pr)) if pr > 0 => format!("{repo}#{pr}"),
        (Some(repo), _) => repo.to_string(),
        _ => format!("run {run_id}"),
    }
}

/// The provider run.json's place names, where the review runs, or None on this Mac.
fn run_place(state: &Path, run_id: &str) -> Option<String> {
    let item = fsx::read_object(&state.join("runs").join(run_id).join("run.json"))?;
    item.get("place")?["provider"].as_str().map(str::to_string)
}

/// A review's name in a stuck item's title, widgets#12, from its status record.
fn review_name(review: &Object) -> String {
    let repo = fsx::str_of(review, "repo").unwrap_or_default();
    let repo = repo.rsplit('/').next().unwrap_or(repo);
    match field(review, "pr").as_i64() {
        Some(pr) => format!("{repo}#{pr}"),
        None => repo.to_string(),
    }
}

/// The field key of a status record, null when it has none.
fn field<'a>(review: &'a Object, key: &str) -> &'a Value {
    review.get(key).unwrap_or(&Value::Null)
}

/// The stuck items, newest first, from the reviews whooper status read (status::recent_reviews) and
/// the failed and pending teardown scripts in state. whooper status counts them (stuck_count).
fn stuck(state: &Path, reviews: &[Object]) -> Vec<Value> {
    let now = fsx::now();
    let mut found = vec![];
    for review in reviews {
        let run_id = fsx::str_of(review, "run_id").unwrap_or_default();
        let base = || {
            json!({
                "run_id": run_id, "repo": field(review, "repo"), "pr": field(review, "pr"),
            })
        };
        // A review the user marked done waits on no one, though its banner keeps the claim.
        if *field(review, "unposted") == true && *field(review, "hold") != "done" {
            let run = state.join("runs").join(run_id);
            let unposted = status::unposted(&run);
            let error = unposted["error"].as_str().and_then(|e| e.lines().next());
            let head = unposted["fixes"]["head"].as_str().unwrap_or_default();
            let mut detail: Vec<String> =
                error.map(|e| format!("GitHub: {e}")).into_iter().collect();
            if !head.is_empty() {
                detail.push(format!("pushed {}", &head[..head.len().min(7)]));
            }
            let mut item = base();
            item["id"] = json!(format!("unposted:{run_id}"));
            item["kind"] = json!("unposted");
            item["title"] = json!(format!(
                "{} · fixes pushed, review not posted",
                review_name(review)
            ));
            item["detail"] = json!(detail.join(" · "));
            item["at"] = json!(
                status::modified_unix(&run.join("submit.json"))
                    .map(|at| fsx::local_time(at as i64))
                    .unwrap_or_default()
            );
            // A merged or closed PR takes no review, so only "I posted it" shows.
            item["pr_open"] = json!(!matches!(
                review.get("pr_state").and_then(Value::as_str),
                Some("merged" | "closed")
            ));
            found.push(item);
        }
        let progress = review.get("progress").unwrap_or(&Value::Null);
        if *field(review, "outcome") == "running" && progress["stalled_since"].is_string() {
            let mut item = base();
            item["id"] = json!(format!("stalled:{run_id}"));
            item["kind"] = json!("stalled");
            item["title"] = json!(format!("{} · review stalled", review_name(review)));
            item["detail"] = json!(crate::watch::words(progress, &now).unwrap_or_default());
            item["at"] = progress["stalled_since"].clone();
            found.push(item);
        }
    }
    for cleanup in cleanups::list(state) {
        let repo = cleanup["repo"].as_str().unwrap_or_default();
        let name = repo.rsplit('/').next().unwrap_or(repo);
        let what = match cleanup["kind"].as_str() {
            Some("ask") => "Ask conversation teardown failed",
            _ => "review teardown failed",
        };
        let title = match cleanup["pr"].as_i64() {
            Some(pr) => format!("{name}#{pr} · {what}"),
            None => format!("{name} · {what}"),
        };
        found.push(json!({
            "id": format!("cleanup:{}", cleanup["id"].as_str().unwrap_or_default()),
            "kind": "failed_teardown",
            "title": title,
            "detail": format!("{} {}", cleanup["script"].as_str().unwrap_or_default(), cleanup["why"].as_str().unwrap_or_default()),
            "at": cleanup["at"],
            "run_id": cleanup["run_id"],
            "repo": cleanup["repo"],
            "pr": cleanup["pr"],
            "cleanup": cleanup,
        }));
    }
    for (file, entry) in cleanups::pending_list(state) {
        let Some(at) = status::modified_unix(&file) else {
            continue;
        };
        let young =
            jiff::Timestamp::now().as_second() - (at as i64) < PENDING_GRACE.as_secs() as i64;
        let folder = entry["folder"].as_str().unwrap_or_default();
        // A review that runs holds its folder's flock until its teardown script ran. The flock is
        // taken only for a pending script past its grace, so only when no review holds the folder; a
        // review choosing a checkout folder at that very moment takes the next one.
        if young || matches!(lock::try_exclusive(Path::new(folder)), Ok(None)) {
            continue;
        }
        let run_id = entry["run_id"].as_str().unwrap_or_default();
        found.push(json!({
            "id": format!("pending:{folder}"),
            "kind": "pending_teardown",
            "title": format!("{} · teardown script didn't run", run_name(state, run_id)),
            "detail": format!("{} · its review stopped and nothing ran it for {folder}", entry["script"].as_str().unwrap_or_default()),
            "at": fsx::local_time(at as i64),
            "run_id": run_id,
            "repo": entry["repo"],
            "pr": entry["pr"],
        }));
    }
    let time = |item: &Value| item["at"].as_str().and_then(fsx::parse_time);
    found.sort_by_key(|item| std::cmp::Reverse(time(item)));
    found
}

/// How many items stuck lists, for whooper status's stuck, from the reviews status read; it reads no
/// asks and starts no ps, so status stays as fast.
pub fn stuck_count(state: &Path, reviews: &[Object]) -> usize {
    stuck(state, reviews).len()
}

/// A running item for row: what it is, its ID, and what it does, with when it started.
fn running_item(kind: &str, id: String, title: String, detail: String, row: &Row) -> Value {
    json!({
        "id": id,
        "kind": kind,
        "title": title,
        "detail": detail,
        "pid": row.pid,
        "started_at": fsx::local_time(jiff::Timestamp::now().as_second() - row.age),
    })
}

/// The asks of run, each record by its number, read once for all of its processes.
fn asks_of(state: &Path, run_id: &str) -> HashMap<u64, Value> {
    fsx::entries(&state.join("runs").join(run_id).join("asks"))
        .into_iter()
        .filter_map(|path| {
            let n = fsx::name_of(&path).strip_suffix(".json")?.parse().ok()?;
            Some((n, fsx::read_json(&path)?))
        })
        .collect()
}

/// A question's first line, cut to 80 characters, as an ask's row shows it.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}

/// The running items, whooper run first, then its round, then the rest oldest first: each process in
/// rows that a record in state names (see the module's doc). provider_idle is [ask]
/// provider_idle_minutes, after which an ask's host on a provider exits.
fn running(state: &Path, rows: &[Row], provider_idle: f64) -> Vec<Value> {
    let now = fsx::now();
    let now_ms = kept::now_ms();
    let run_pid = lock::pid_in(&state.join("run.lock"));
    let round_pid = lock::pid_in(&state.join("round.lock"));
    let locks: HashMap<i64, String> = fsx::entries(&state.join("locks"))
        .into_iter()
        .filter_map(|l| {
            let run = fsx::read_text(&l.join("run_id"))?.trim().to_string();
            Some((lock::pid_in(&l)?, run))
        })
        .collect();
    let records = kept::all(state);
    let pending: Vec<Value> = cleanups::pending_list(state)
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    let mut asks: HashMap<String, HashMap<u64, Value>> = HashMap::new();
    let mut found: Vec<(u8, i64, Value)> = vec![];
    for row in rows {
        let Some((sub, args)) = row.whooper() else {
            continue;
        };
        let pid = row.pid;
        let item = match sub {
            "run" if run_pid == Some(pid) => {
                let detail = if state.join("paused").exists() {
                    "Paused: no new rounds start".to_string()
                } else {
                    fsx::read_text(&state.join("next-round"))
                        .and_then(|t| t.trim().parse::<i64>().ok())
                        .map(|at| {
                            format!(
                                "Next round {}",
                                status::short_time(&fsx::local_time(at), &now)
                            )
                        })
                        .unwrap_or_default()
                };
                let item = running_item("run", "run".into(), "whooper run".into(), detail, row);
                found.push((0, 0, item));
                continue;
            }
            "round" if round_pid == Some(pid) => {
                let record = fsx::read_json(&state.join("round.lock").join("round.json"))
                    .unwrap_or_default();
                let reviewing: Vec<&str> = record["reviewing"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|pr| pr.rsplit('/').next().unwrap_or(pr))
                    .collect();
                let detail = match reviewing[..] {
                    [] => crate::check::step_words(record["step"].as_str().unwrap_or_default())
                        .to_string(),
                    _ => format!("Reviewing {}", reviewing.join(", ")),
                };
                let item = running_item("round", "round".into(), "Round".into(), detail, row);
                found.push((1, 0, item));
                continue;
            }
            "review" if locks.contains_key(&pid) => {
                let run_id = &locks[&pid];
                let run = state.join("runs").join(run_id);
                let detail = if locks_folder_finishing(state, pid) {
                    "Finishing: teardown and cleanup".to_string()
                } else {
                    crate::watch::words(&crate::watch::read(&run.join(status::PROGRESS)), &now)
                        .unwrap_or_else(|| "Starting".into())
                };
                let mut item = running_item(
                    "review",
                    format!("review:{run_id}"),
                    format!("Review · {}", run_name(state, run_id)),
                    detail,
                    row,
                );
                item["run_id"] = json!(run_id);
                if let Some(place) = run_place(state, run_id) {
                    item["place"] = json!(place);
                }
                item
            }
            "ask" => {
                let Some(run_id) = args.first().filter(|r| status::is_run_id(r)) else {
                    continue;
                };
                let records = asks
                    .entry(run_id.to_string())
                    .or_insert_with(|| asks_of(state, run_id));
                let host = args.iter().position(|a| *a == "--host");
                if let Some(thread) = host.and_then(|at| args.get(at + 1)) {
                    let asks = state.join("runs").join(run_id).join("asks");
                    let info = fsx::read_json(&asks.join(format!("{thread}.host.json")));
                    if info.is_none_or(|i| i["pid"].as_i64() != Some(pid)) {
                        continue;
                    }
                    let mut item = running_item(
                        "host",
                        format!("host:{run_id}/{thread}"),
                        format!("Ask host · {}", run_name(state, run_id)),
                        "Holds the conversation's session on its provider".into(),
                        row,
                    );
                    item["run_id"] = json!(run_id);
                    item["ends"] = json!(format!("after {} idle min", fsx::number(provider_idle)));
                    item
                } else {
                    let Some((n, record)) = records
                        .iter()
                        .find(|(_, r)| r["status"] == "asking" && r["pid"].as_i64() == Some(pid))
                    else {
                        continue;
                    };
                    let thread = record["thread"].as_u64().unwrap_or(*n);
                    let root = records.get(&thread).unwrap_or(record);
                    let angle = |r: &Value| r["swarm"]["angle"].as_str().map(str::to_string);
                    let angle = angle(record).or_else(|| angle(root));
                    let fix = angle.as_deref() == Some("fixes");
                    let (kind, title, detail) = match &angle {
                        _ if fix => (
                            "fix",
                            "Fix agent",
                            "Fixes the review's comments".to_string(),
                        ),
                        Some(_) => (
                            "ask",
                            "Swarm agent",
                            root["swarm"]["title"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        ),
                        None => (
                            "ask",
                            "Ask",
                            first_line(record["question"].as_str().unwrap_or_default()),
                        ),
                    };
                    let mut item = running_item(
                        kind,
                        format!("ask:{run_id}/{n}"),
                        format!("{title} · {}", run_name(state, run_id)),
                        detail,
                        row,
                    );
                    item["run_id"] = json!(run_id);
                    item
                }
            }
            "sandbox-keeper" => {
                let Some(id) = args.first().filter(|a| !a.starts_with("--")) else {
                    continue;
                };
                let Some(record) = records.iter().find(|r| kept::str(r, "id") == *id) else {
                    continue;
                };
                let int = |key: &str| record.get(key).and_then(Value::as_i64).unwrap_or_default();
                let left = (int("active_at") + int("keep_ms"))
                    .min(int("expires_at") - kept::LEFT_MARGIN.as_millis() as i64)
                    - now_ms;
                let ends = if record.get("deleting") == Some(&json!(true)) {
                    "deleting now".to_string()
                } else if !kept::users(record).is_empty() {
                    "in use".to_string()
                } else if left < 60_000 {
                    "deletes within a minute".to_string()
                } else {
                    format!("deletes in {} min", left / 60_000)
                };
                let name = match record.get("pr").and_then(Value::as_i64) {
                    Some(pr) => {
                        let repo = kept::str(record, "repo");
                        format!("{}#{pr}", repo.rsplit('/').next().unwrap_or(repo))
                    }
                    None => kept::str(record, "repo").to_string(),
                };
                let mut item = running_item(
                    "keeper",
                    format!("keeper:{id}"),
                    format!(
                        "Sandbox keeper · {name} {} sandbox",
                        kept::str(record, "kind")
                    ),
                    String::new(),
                    row,
                );
                item["ends"] = json!(ends);
                item["place"] = json!(kept::str(record, "provider"));
                item
            }
            "clean" => {
                let at = args.iter().position(|a| *a == "--run");
                let Some(run_id) = at.and_then(|at| args.get(at + 1)) else {
                    continue;
                };
                if !status::is_run_id(run_id) || !state.join("runs").join(run_id).is_dir() {
                    continue;
                }
                // Two passes of REAP_LIMIT, with at most 10 seconds between them (clean::reap).
                let limit = 2 * crate::review::env_place::REAP_LIMIT.as_secs() as i64 + 10;
                let mut item = running_item(
                    "reaper",
                    format!("pid:{pid}"),
                    format!("Provider cleanup · {}", run_name(state, run_id)),
                    "Deletes the stopped review's environments".into(),
                    row,
                );
                item["run_id"] = json!(run_id);
                item["ends"] = json!(format!("within {} s", (limit - row.age).max(1)));
                if let Some(place) = run_place(state, run_id) {
                    item["place"] = json!(place);
                }
                item
            }
            "cleanup" if args.first() == Some(&"--pending") => {
                let folder = args[1..].join(" ");
                let Some(entry) = pending.iter().find(|e| e["folder"] == folder.as_str()) else {
                    continue;
                };
                let run_id = entry["run_id"].as_str().unwrap_or_default();
                let mut item = running_item(
                    "teardown_watcher",
                    format!("pid:{pid}"),
                    format!("Teardown watcher · {}", run_name(state, run_id)),
                    format!("Runs the teardown script once nothing holds {folder}"),
                    row,
                );
                item["run_id"] = json!(run_id);
                item["ends"] = json!("once its review lets the folder go");
                item
            }
            // A sync whooper run or its round started, or another that marked itself this state's,
            // as one the page starts (sync::mark).
            "sync"
                if [run_pid, round_pid].contains(&Some(row.ppid))
                    || crate::sync::marked(state, pid) =>
            {
                let detail = match args.iter().position(|a| *a == "--run") {
                    Some(at) => format!(
                        "Checking {}'s head",
                        args.get(at + 1)
                            .map_or_else(String::new, |r| run_name(state, r))
                    ),
                    None => "Checking the listed PRs on GitHub".into(),
                };
                running_item("sync", format!("pid:{pid}"), "Sync".into(), detail, row)
            }
            "sandbox" if args.first() == Some(&"run") => {
                let Some(record) = records.iter().find(|r| {
                    kept::users(r)
                        .iter()
                        .any(|u| u["pid"].as_i64() == Some(pid))
                }) else {
                    continue;
                };
                let command = match args.iter().position(|a| *a == "--") {
                    Some(at) => args[at + 1..].join(" "),
                    None => args[1..].join(" "),
                };
                let mut item = running_item(
                    "sandbox_run",
                    format!("pid:{pid}"),
                    format!("Sandbox run · {}", kept::str(record, "repo")),
                    command,
                    row,
                );
                item["place"] = json!(kept::str(record, "provider"));
                item
            }
            _ => continue,
        };
        found.push((2, -row.age, item));
    }
    found.sort_by_key(|(order, age, _)| (*order, *age));
    found.into_iter().map(|(_, _, item)| item).collect()
}

/// Whether the PR lock pid holds says its review only finishes (status::FINISHING): its findings are
/// written, and its teardown script and cleanup run.
fn locks_folder_finishing(state: &Path, pid: i64) -> bool {
    fsx::entries(&state.join("locks"))
        .iter()
        .any(|l| lock::pid_in(l) == Some(pid) && l.join(status::FINISHING).exists())
}

/// What a round's sweep would remove (clean::left_in_state), each with its size, and the kept
/// sandboxes' records no keeper in rows holds, which the next round's sweep starts one for.
fn left_behind(state: &Path, rows: &[Row]) -> Vec<Value> {
    let left = crate::clean::left_in_state(state, false);
    let shown = |path: &Path| {
        path.strip_prefix(state)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    let mut found: Vec<Value> = left
        .folders
        .iter()
        .map(|(folder, bytes)| {
            json!({"id": format!("folder:{}", shown(folder)), "kind": "folder", "title": shown(folder), "bytes": bytes})
        })
        .chain(left.locks.iter().map(|(lock, bytes)| {
            json!({"id": format!("lock:{}", shown(lock)), "kind": "lock", "title": shown(lock), "bytes": bytes})
        }))
        .collect();
    if left.markers > 0 {
        found.push(json!({
            "id": "markers",
            "kind": "marker",
            "title": format!("{} whose ask no longer runs", fsx::plural(left.markers, "fix-agent marker", "fix-agent markers")),
        }));
    }
    for record in keeperless(state, rows) {
        let id = kept::str(&record, "id");
        found.push(json!({
            "id": format!("sandbox:{id}"),
            "kind": "sandbox_record",
            "title": format!("{}/{id}.json, a {} sandbox on {} with no keeper", kept::DIR, kept::str(&record, "kind"), kept::str(&record, "provider")),
        }));
    }
    found
}

/// The kept sandboxes' records no keeper in rows holds, leaving out the placeholders of sandboxes
/// still opening (kept::OPENING), which have no keeper yet.
fn keeperless(state: &Path, rows: &[Row]) -> Vec<Object> {
    let keepers: HashSet<&str> = rows
        .iter()
        .filter_map(|row| match row.whooper()? {
            ("sandbox-keeper", args) => args.first().copied(),
            _ => None,
        })
        .collect();
    kept::all(state)
        .into_iter()
        .filter(|record| {
            let id = kept::str(record, "id");
            !id.starts_with(kept::OPENING) && !keepers.contains(id)
        })
        .collect()
}

/// What the Processes tab shows: stuck, running, and left_behind (see the module's doc).
pub fn list(whooper: &crate::config::Whooper) -> Result<Value> {
    let state = &whooper.state;
    let rows = ps();
    let repos = crate::config::Reviewed::of(&whooper.values);
    let reviews = status::recent_reviews(state, &repos)?;
    Ok(json!({
        "stuck": stuck(state, &reviews),
        "running": running(state, &rows, whooper.limits.provider_idle),
        "left_behind": left_behind(state, &rows),
    }))
}

/// What whooper processes --stop does with a running item (see stopping).
#[derive(Debug, PartialEq)]
enum Stopping {
    /// Stops the review of the run, as whooper stop does.
    Review(String),
    /// Stops ask n of the run, as whooper ask <run-id> --stop <n> does.
    Ask(String, String),
    /// Stops the process tree of pid while ps says it runs command, such as whooper-sync; what names
    /// it in the line printed.
    Process {
        pid: i64,
        command: &'static str,
        what: String,
    },
    /// Deletes the kept sandbox with this ID now, unless a live process uses it.
    Sandbox(String),
}

/// What --stop does for the item with id, given the item running lists now with that ID, or None;
/// else why it refuses, as the page's feedback line shows it.
fn stopping(id: &str, item: Option<&Value>) -> std::result::Result<Stopping, String> {
    let Some(item) = item else {
        return Err(format!("{id} is not running now, so nothing was stopped"));
    };
    let title = item["title"].as_str().unwrap_or_default();
    let pid = item["pid"].as_i64().unwrap_or_default();
    match item["kind"].as_str().unwrap_or_default() {
        "review" => Ok(Stopping::Review(
            item["run_id"].as_str().unwrap_or_default().to_string(),
        )),
        "ask" | "fix" => {
            let (run_id, n) = id
                .strip_prefix("ask:")
                .and_then(|rest| rest.rsplit_once('/'))
                .ok_or_else(|| format!("{id} names no ask"))?;
            Ok(Stopping::Ask(run_id.to_string(), n.to_string()))
        }
        "sync" => Ok(Stopping::Process {
            pid,
            command: "whooper-sync",
            what: "the sync".into(),
        }),
        "sandbox_run" => Ok(Stopping::Process {
            pid,
            command: "whooper-sandbox",
            what: format!(
                "whooper sandbox run {}",
                item["detail"].as_str().unwrap_or_default()
            ),
        }),
        "keeper" => Ok(Stopping::Sandbox(
            id.strip_prefix("keeper:").unwrap_or_default().to_string(),
        )),
        "run" => Err(
            "whooper run runs while Prompting Time runs Whooper, so nothing was stopped; use Pause to start no new rounds"
                .into(),
        ),
        "round" => Err(
            "a round ends on its own once its reviews end, so nothing was stopped; use Pause to start no new rounds, or Stop on a review"
                .into(),
        ),
        _ => Err(format!(
            "{title} ends on its own, {}, so nothing was stopped",
            item["ends"].as_str().unwrap_or("soon")
        )),
    }
}

/// whooper processes --stop <id>: stops the running item list shows with id now (stopping), and
/// prints what it did on one line.
fn stop(whooper: &crate::config::Whooper, id: &str) -> Result<()> {
    let state = &whooper.state;
    let listed = running(state, &ps(), whooper.limits.provider_idle);
    let item = listed.iter().find(|i| i["id"] == id);
    let stopping = match stopping(id, item) {
        Ok(stopping) => stopping,
        Err(why) => crate::fail!("whooper-processes: {why}"),
    };
    match stopping {
        Stopping::Review(run_id) => println!("{}", crate::work::stop(state, &run_id)?),
        Stopping::Ask(run_id, n) => {
            let run = status::run_dir(state, &run_id, "whooper-processes")?;
            crate::ask::stop_ask(&run, &run_id, &n, false)?;
        }
        Stopping::Process { pid, command, what } => {
            // Once more just before the signal, so a process ID the system gave another process
            // since is never signalled.
            if !lock::runs(pid, command) {
                crate::fail!(
                    "whooper-processes: process {pid} no longer runs {what}, so nothing was stopped"
                );
            }
            // A process in a group of its own, as whooper run starts its syncs, stops with its
            // group; one in another's group, such as a check's whooper sandbox run in a step's
            // shell, by its own tree only.
            let group = unsafe { libc::getpgid(pid as i32) };
            if group == pid as i32 {
                crate::proc::stop_tree(group);
            } else {
                crate::proc::stop_process(pid as i32);
            }
            if lock::runs(pid, command) {
                crate::fail!("whooper-processes: stopped {what}, process {pid}, but it still runs");
            }
            println!("stopped {what}, process {pid}");
        }
        Stopping::Sandbox(sandbox) => {
            let Some(record) = kept::read(state, &sandbox) else {
                crate::fail!("whooper-processes: the sandbox {sandbox} is gone already");
            };
            let kind = kept::str(&record, "kind").to_string();
            let users = kept::users(&record);
            if let Some(user) = users.first() {
                let what = user["what"].as_str().filter(|w| !w.is_empty());
                crate::fail!(
                    "whooper-processes: the {kind} sandbox {sandbox} is in use by {}, so it wasn't deleted; its keeper deletes it once that ends and [review] sandbox_keep_minutes pass",
                    what.map_or_else(
                        || format!("process {}", user["pid"]),
                        |w| format!("{w}, process {}", user["pid"])
                    )
                );
            }
            if !kept::delete_now(state, &sandbox, "you deleted it from the Processes tab") {
                crate::fail!(
                    "whooper-processes: the {kind} sandbox {sandbox} came into use or went, so it wasn't deleted"
                );
            }
            let line = format!(
                "deleted the {kind} sandbox {sandbox} on {}",
                kept::str(&record, "provider")
            );
            kept::log(state, &format!("whooper processes: {line}"));
            println!("{line}");
        }
    }
    Ok(())
}

/// What --clear removed, as one line for the page's feedback line.
fn cleared_line(swept: &crate::clean::Swept, keepers: usize) -> String {
    let size = |found: &[(std::path::PathBuf, u64)]| {
        crate::clean::size(found.iter().map(|(_, bytes)| bytes).sum())
    };
    let mut parts = vec![];
    if !swept.locks.is_empty() {
        parts.push(format!(
            "{}, {}",
            fsx::plural(swept.locks.len(), "stale PR lock", "stale PR locks"),
            size(&swept.locks)
        ));
    }
    if !swept.folders.is_empty() {
        parts.push(format!(
            "{}, {}",
            fsx::plural(swept.folders.len(), "scratch folder", "scratch folders"),
            size(&swept.folders)
        ));
    }
    if swept.markers > 0 {
        parts.push(fsx::plural(
            swept.markers,
            "fix-agent marker",
            "fix-agent markers",
        ));
    }
    let mut line = match parts.is_empty() {
        true => String::new(),
        false => format!("removed {}", parts.join("; ")),
    };
    if keepers > 0 {
        if !line.is_empty() {
            line += "; ";
        }
        line += &format!(
            "started a keeper for {}, which deletes each once it is due",
            fsx::plural(keepers, "sandbox record", "sandbox records")
        );
    }
    if let Some(first) = swept.unremoved.first() {
        if !line.is_empty() {
            line += "; ";
        }
        line += &format!(
            "couldn't remove {}, such as {}; the next round tries again",
            fsx::plural(swept.unremoved.len(), "folder", "folders"),
            first.display()
        );
    }
    match line.is_empty() {
        true => "nothing was left behind".into(),
        false => line,
    }
}

/// whooper processes --clear: removes what left_behind lists, as a round's sweep would, and starts a
/// keeper for each kept sandbox's record with no keeper; prints what it did on one line.
fn clear(state: &Path) -> Result<()> {
    let records = keeperless(state, &ps());
    let mut swept = crate::clean::left_in_state(state, true);
    for folder in &mut swept.unremoved {
        if let Ok(shown) = folder.strip_prefix(state) {
            *folder = shown.to_path_buf();
        }
    }
    for record in &records {
        kept::spawn(state, &[kept::str(record, "id").to_string()]);
    }
    println!("{}", cleared_line(&swept, records.len()));
    Ok(())
}

/// whooper processes [--json] | --stop <id> | --clear: prints list, as JSON with --json, else a line
/// an item; or stops one running item (stop), or removes what was left behind (clear).
pub fn command(as_json: bool, stop_id: Option<&str>, clear_all: bool) -> Result<()> {
    let whooper = crate::config::Whooper::load()?;
    if let Some(id) = stop_id {
        return stop(&whooper, id);
    }
    if clear_all {
        return clear(&whooper.state);
    }
    let listed = list(&whooper)?;
    if as_json {
        println!("{}", fsx::pretty(&listed));
        return Ok(());
    }
    for (part, name) in [
        ("stuck", "Stuck"),
        ("running", "Running"),
        ("left_behind", "Left behind"),
    ] {
        let items = listed[part].as_array().cloned().unwrap_or_default();
        println!("{name} · {}", items.len());
        for item in items {
            let mut line = item["title"].as_str().unwrap_or_default().to_string();
            for key in ["detail", "place", "ends"] {
                if let Some(text) = item[key].as_str().filter(|t| !t.is_empty()) {
                    line += &format!(" · {text}");
                }
            }
            if let Some(bytes) = item["bytes"].as_u64() {
                line += &format!(" · {}", crate::clean::size(bytes));
            }
            println!("  {line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn row(pid: i64, ppid: i64, age: i64, command: &str) -> Row {
        Row {
            pid,
            ppid,
            age,
            command: command.into(),
        }
    }

    #[test]
    fn ps_lines_parse_into_rows_and_name_whoopers_commands() {
        let rows = parse_ps(
            "  101     1    1-02:03:04 /x/bin/whooper run\n\
             202   101       05:06 /x/bin/whooper-round\n\
             303   202       00:07 /usr/bin/git fetch origin\n\
             garbage\n",
        );
        assert_eq!(
            rows,
            [
                row(101, 1, 93_784, "/x/bin/whooper run"),
                row(202, 101, 306, "/x/bin/whooper-round"),
                row(303, 202, 7, "/usr/bin/git fetch origin"),
            ]
        );
        assert_eq!(rows[0].whooper(), Some(("run", vec![])));
        assert_eq!(rows[1].whooper(), Some(("round", vec![])));
        assert_eq!(rows[2].whooper(), None);
        let ask = row(1, 1, 0, "/x/whooper ask R --host 2");
        assert_eq!(ask.whooper(), Some(("ask", vec!["R", "--host", "2"])));
    }

    /// A state folder with a run of example-org/widgets#12, and the run's ID.
    fn state_with_run() -> (tempfile::TempDir, &'static str) {
        let state = tempfile::tempdir().unwrap();
        let run = "20310727T010246Z-12";
        let folder = state.path().join("runs").join(run);
        fs::create_dir_all(folder.join("asks")).unwrap();
        fs::write(
            folder.join("run.json"),
            json!({"repo": "example-org/widgets", "pr": 12, "place": {"provider": "cloud"}})
                .to_string(),
        )
        .unwrap();
        (state, run)
    }

    #[test]
    fn running_joins_each_process_to_the_record_that_names_it() {
        let (state, run) = state_with_run();
        let state = state.path();
        fs::create_dir_all(state.join("run.lock")).unwrap();
        fs::write(state.join("run.lock/pid"), "10\n").unwrap();
        fs::create_dir_all(state.join("round.lock")).unwrap();
        fs::write(state.join("round.lock/pid"), "11\n").unwrap();
        fs::write(
            state.join("round.lock/round.json"),
            json!({"step": "reviews", "reviewing": ["example-org/widgets#12"]}).to_string(),
        )
        .unwrap();
        let lock = state.join("locks/example-org-widgets-12");
        fs::create_dir_all(&lock).unwrap();
        fs::write(lock.join("pid"), "12\n").unwrap();
        fs::write(lock.join("run_id"), format!("{run}\n")).unwrap();
        let asks = state.join("runs").join(run).join("asks");
        fs::write(
            asks.join("1.json"),
            json!({"status": "asking", "pid": 13, "question": "Why?\nMore."}).to_string(),
        )
        .unwrap();
        fs::write(
            asks.join("2.json"),
            json!({"status": "asking", "pid": 14, "swarm": {"angle": "fixes", "title": "Fixes"}})
                .to_string(),
        )
        .unwrap();
        // A follow-up in the fix conversation: the root's angle says it is the fix agent.
        fs::write(
            asks.join("3.json"),
            json!({"status": "asking", "pid": 15, "thread": 2}).to_string(),
        )
        .unwrap();
        fs::write(
            asks.join("1.host.json"),
            json!({"pid": 20, "socket": "/s"}).to_string(),
        )
        .unwrap();
        fs::create_dir_all(state.join(kept::DIR)).unwrap();
        let far = kept::now_ms() + 3_600_000;
        fs::write(
            state.join(kept::DIR).join("box.json"),
            json!({"id": "box", "kind": "review", "provider": "cloud", "repo": "example-org/widgets", "pr": 12,
                   "active_at": kept::now_ms(), "keep_ms": 600_000, "expires_at": far, "users": []})
            .to_string(),
        )
        .unwrap();
        let rows = [
            row(20, 1, 50, "/x/whooper ask 20310727T010246Z-12 --host 1"),
            row(16, 1, 600, "/x/whooper sandbox-keeper box"),
            row(13, 1, 120, "/x/whooper ask 20310727T010246Z-12 Why?"),
            row(
                14,
                1,
                300,
                "/x/whooper ask 20310727T010246Z-12 --swarm fixes",
            ),
            row(
                15,
                1,
                30,
                "/x/whooper ask 20310727T010246Z-12 --thread 2 again",
            ),
            row(12, 11, 200, "/x/whooper review /s/item.json"),
            row(11, 10, 400, "/x/whooper round"),
            row(10, 1, 9_000, "/x/whooper run"),
            row(17, 10, 5, "/x/whooper sync --no-start"),
            // A sync the page started, which this state's sync folder names.
            row(18, 1, 5, "/x/whooper sync"),
            // Another state's: no record here names them.
            row(30, 1, 9_000, "/x/whooper run"),
            row(31, 1, 10, "/x/whooper review /t/item.json"),
            row(32, 1, 10, "/x/whooper ask 20310727T010246Z-99 Hi"),
            row(33, 1, 10, "/x/whooper sandbox-keeper other"),
            row(34, 1, 10, "/x/whooper status"),
            // While this state's sync holds its lock.
            row(35, 1, 10, "/x/whooper sync"),
        ];
        fs::create_dir_all(crate::sync::folder(state).join("pids")).unwrap();
        fs::write(crate::sync::folder(state).join("pids/18"), "").unwrap();
        let _held = lock::try_exclusive(&crate::sync::folder(state))
            .unwrap()
            .unwrap();
        let listed = running(state, &rows, 30.0);
        let ids: Vec<&str> = listed.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "run",
                "round",
                "keeper:box",
                "ask:20310727T010246Z-12/2",
                "review:20310727T010246Z-12",
                "ask:20310727T010246Z-12/1",
                "host:20310727T010246Z-12/1",
                "ask:20310727T010246Z-12/3",
                "pid:17",
                "pid:18",
            ]
        );
        let by = |id: &str| listed.iter().find(|i| i["id"] == id).unwrap().clone();
        assert_eq!(by("round")["detail"], "Reviewing widgets#12");
        let review = by("review:20310727T010246Z-12");
        assert_eq!(review["kind"], "review");
        assert_eq!(review["title"], "Review · widgets#12");
        assert_eq!(review["place"], "cloud");
        assert_eq!(review["pid"], 12);
        assert_eq!(by("ask:20310727T010246Z-12/1")["kind"], "ask");
        assert_eq!(by("ask:20310727T010246Z-12/1")["detail"], "Why?");
        assert_eq!(by("ask:20310727T010246Z-12/2")["kind"], "fix");
        assert_eq!(by("ask:20310727T010246Z-12/3")["kind"], "fix");
        let keeper = by("keeper:box");
        assert_eq!(
            keeper["title"],
            "Sandbox keeper · widgets#12 review sandbox"
        );
        assert!(
            keeper["ends"].as_str().unwrap().starts_with("deletes in "),
            "{keeper}"
        );
        assert_eq!(by("pid:17")["kind"], "sync");
        let host = by("host:20310727T010246Z-12/1");
        assert_eq!(host["kind"], "host");
        assert_eq!(host["ends"], "after 30 idle min");
    }

    #[test]
    fn stuck_lists_unposted_and_stalled_reviews_and_teardowns_no_one_runs() {
        let (state, run) = state_with_run();
        let state = state.path();
        fs::write(
            state.join("runs").join(run).join("submit.json"),
            json!({"status": "posting", "fixes": {"head": "b2d718f0aa"}, "error": "HTTP 422: Can not approve your own pull request\nmore"})
                .to_string(),
        )
        .unwrap();
        let review = |run_id: &str, fields: Value| -> Object {
            let mut review = json!({"run_id": run_id, "repo": "example-org/widgets", "pr": 12, "hold": null, "outcome": "reviewed"});
            review
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            review.as_object().unwrap().clone()
        };
        let reviews = [
            review(run, json!({"unposted": true, "pr_state": "merged"})),
            // Marked done: it waits on no one.
            review(
                "20310727T000000Z-12",
                json!({"unposted": true, "hold": "done"}),
            ),
            review(
                "20310727T020000Z-13",
                json!({"pr": 13, "outcome": "running", "progress": {"label": "Agent", "stalled_since": "2031-07-27T02:10:00Z"}}),
            ),
            review(
                "20310727T030000Z-14",
                json!({"pr": 14, "outcome": "running", "progress": {"label": "Agent", "stalled_since": null}}),
            ),
        ];
        let cleanups = state.join("cleanups");
        fs::create_dir_all(cleanups.join("pending")).unwrap();
        fs::write(
            cleanups.join("c1.json"),
            json!({"id": "c1", "kind": "review", "repo": "example-org/widgets", "pr": 12, "run_id": run,
                   "script": "/config/teardown.sh", "why": "exited 3", "at": "2031-07-27T10:00:00Z", "env": [["PASSWORD", "x"]]})
            .to_string(),
        )
        .unwrap();
        // One pending past its grace whose folder no process holds, and one just left.
        let folder = state.join("checkout");
        fs::create_dir_all(&folder).unwrap();
        let entry = json!({"folder": folder, "run_id": run, "repo": "example-org/widgets", "pr": 12, "script": "/config/teardown.sh"});
        let old = cleanups.join("pending/old.json");
        fs::write(&old, entry.to_string()).unwrap();
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        fs::write(cleanups.join("pending/young.json"), entry.to_string()).unwrap();

        let found = stuck(state, &reviews);
        let ids: Vec<&str> = found.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 4, "{ids:?}");
        let by = |id: &str| {
            found
                .iter()
                .find(|i| i["id"] == id)
                .unwrap_or_else(|| panic!("{id} in {ids:?}"))
        };
        let unposted = by(&format!("unposted:{run}"));
        assert_eq!(
            unposted["title"],
            "widgets#12 · fixes pushed, review not posted"
        );
        assert_eq!(
            unposted["detail"],
            "GitHub: HTTP 422: Can not approve your own pull request · pushed b2d718f"
        );
        assert_eq!(unposted["pr_open"], false);
        assert_eq!(
            by("stalled:20310727T020000Z-13")["title"],
            "widgets#13 · review stalled"
        );
        let failed = by("cleanup:c1");
        assert_eq!(failed["title"], "widgets#12 · review teardown failed");
        assert_eq!(failed["detail"], "/config/teardown.sh exited 3");
        assert!(failed["cleanup"].get("env").is_none());
        assert_eq!(
            by(&format!("pending:{}", folder.display()))["kind"],
            "pending_teardown"
        );
        assert_eq!(stuck_count(state, &reviews), 4);

        // While a review holds the folder, its teardown script still runs.
        let _held = lock::try_exclusive(&folder).unwrap().unwrap();
        assert_eq!(stuck_count(state, &reviews), 3);
    }

    #[test]
    fn stop_stops_what_was_started_deletes_a_keepers_sandbox_and_refuses_what_ends_on_its_own() {
        let item = |kind: &str, extra: Value| {
            let mut item = json!({"kind": kind, "title": "T", "pid": 7});
            item.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            item
        };
        let run = "20310727T010246Z-12";
        assert_eq!(
            stopping("review:R", Some(&item("review", json!({"run_id": run})))),
            Ok(Stopping::Review(run.into()))
        );
        for kind in ["ask", "fix"] {
            assert_eq!(
                stopping(&format!("ask:{run}/3"), Some(&item(kind, json!({})))),
                Ok(Stopping::Ask(run.into(), "3".into()))
            );
        }
        assert_eq!(
            stopping("pid:7", Some(&item("sync", json!({})))),
            Ok(Stopping::Process {
                pid: 7,
                command: "whooper-sync",
                what: "the sync".into()
            })
        );
        assert_eq!(
            stopping(
                "pid:7",
                Some(&item("sandbox_run", json!({"detail": "make test"})))
            ),
            Ok(Stopping::Process {
                pid: 7,
                command: "whooper-sandbox",
                what: "whooper sandbox run make test".into()
            })
        );
        assert_eq!(
            stopping("keeper:box", Some(&item("keeper", json!({})))),
            Ok(Stopping::Sandbox("box".into()))
        );
        let refused = |id: &str, item: Option<&Value>| stopping(id, item).unwrap_err();
        assert!(refused("run", Some(&item("run", json!({})))).contains("use Pause"));
        assert!(refused("round", Some(&item("round", json!({})))).contains("ends on its own"));
        for kind in ["host", "reaper", "teardown_watcher"] {
            let why = refused("pid:7", Some(&item(kind, json!({"ends": "within 28 s"}))));
            assert_eq!(
                why,
                "T ends on its own, within 28 s, so nothing was stopped"
            );
        }
        assert_eq!(
            refused("pid:8", None),
            "pid:8 is not running now, so nothing was stopped"
        );
    }

    #[test]
    fn clear_says_what_it_removed_and_which_keepers_it_started() {
        let swept = crate::clean::Swept {
            locks: vec![("/s/locks/a".into(), 4096), ("/s/locks/b".into(), 4096)],
            folders: vec![("/s/runs/r/tmp".into(), 2 * 1024 * 1024)],
            markers: 1,
            ..Default::default()
        };
        assert_eq!(
            cleared_line(&swept, 1),
            "removed 2 stale PR locks, 8 KB; 1 scratch folder, 2 MB; 1 fix-agent marker; started a keeper for 1 sandbox record, which deletes each once it is due"
        );
        let none = crate::clean::Swept::default();
        assert_eq!(cleared_line(&none, 0), "nothing was left behind");
        let stuck = crate::clean::Swept {
            unremoved: vec!["runs/r1/tmp".into(), "runs/r2/tmp".into()],
            ..Default::default()
        };
        assert_eq!(
            cleared_line(&stuck, 0),
            "couldn't remove 2 folders, such as runs/r1/tmp; the next round tries again"
        );
        assert_eq!(
            cleared_line(&none, 2),
            "started a keeper for 2 sandbox records, which deletes each once it is due"
        );
    }

    #[test]
    fn left_behind_lists_a_dead_lock_and_a_sandbox_record_with_no_keeper() {
        let (state, _) = state_with_run();
        let state = state.path();
        let lock = state.join("locks/example-org-widgets-12");
        fs::create_dir_all(lock.join("work")).unwrap();
        fs::write(lock.join("pid"), "999999999\n").unwrap();
        fs::create_dir_all(state.join(kept::DIR)).unwrap();
        for id in ["kept", "alone"] {
            fs::write(
                state.join(kept::DIR).join(format!("{id}.json")),
                json!({"id": id, "kind": "check", "provider": "cloud"}).to_string(),
            )
            .unwrap();
        }
        let rows = [row(5, 1, 10, "/x/whooper sandbox-keeper kept")];
        let left = left_behind(state, &rows);
        let ids: Vec<&str> = left.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["lock:locks/example-org-widgets-12", "sandbox:alone"]);
        assert_eq!(left[0]["kind"], "lock");
        assert!(left[0]["bytes"].as_u64().is_some());
    }
}
