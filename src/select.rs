//! Selecting the work a round starts: the newest poll's items and the recheck list's, without the work
//! already handled.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::decide::Hold;
use crate::fail;
use crate::fsx::{self, Object, Result, read_object, str_of};
use crate::lock;
use crate::work::{MAX_FAILURES, recheck_path, record_path, write_record};

/// What select_work decides: the work to start, each dropped item with why, and the recheck-list items
/// that no longer wait.
pub struct Selection {
    pub work: Vec<Object>,
    pub drops: Vec<(Object, String)>,
    pub finished: Vec<Object>,
}

/// Splits the poll's items and the recheck list's into work to start and items already handled.
///
/// An item is dropped when Whooper doesn't review its repo for it (crate::config::Reviewed, asked_for), or
/// its record is done, has
/// failed MAX_FAILURES times, or is running while a live whooper review holds the PR's lock. A record
/// that says running while none does is that of a review that ended without writing how, as after a
/// SIGKILL: it becomes failed, with one more failure. A record that says retry, which whooper rerun
/// writes, lets its item through whatever earlier reviews did.
///
/// The user's intent holds first (crate::decide::hold), whatever the record says: while the user
/// parked the PR, every item of the PR is dropped, and a recheck-list item stays listed, so the review
/// comes back once the user unparks it; an item at the head the user marked the PR done or removed it
/// at is dropped, and new commits bring the PR back.
///
/// A recheck-list item no longer waits once the poll lists its PR, since the poll carries the head the
/// PR has now, once its record is done or has failed MAX_FAILURES times, once its PR is merged or
/// closed (closed maps such PRs' URLs to their state, from the fetch's look), or once the user marked
/// the PR done or removed it at the item's head.
///
/// The work comes in the order a round starts it (queue_class): what the user asked for first, then
/// GitHub review requests, then the rest of the recheck list, then Slack asks; while the user set an
/// order (crate::queue_order), it decides first.
///
/// With write false it changes nothing, for whooper status: a running record whose review is gone
/// counts as failed once more without being rewritten.
pub fn select_work(
    state: &Path,
    items: &[Object],
    rechecks: &[Object],
    repos: &crate::config::Reviewed,
    closed: &std::collections::HashMap<String, String>,
    write: bool,
) -> Result<Selection> {
    let key = |i: &Object| (i.get("repo").cloned(), i.get("pr").cloned());
    let listed: Vec<_> = items.iter().map(key).collect();
    // A poll's item replaces the recheck list's for its PR, so a request's place in its stack, the
    // base it reviews against, and Review anyway's force_full carry over to the poll's item at the
    // same head.
    let items: Vec<Object> = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(request) = rechecks
                .iter()
                .find(|r| key(r) == key(&item) && r.get("head_sha") == item.get("head_sha"))
            {
                for field in ["stack", "base_sha", crate::base_change::FIELD, "force_full"] {
                    if let Some(value) = request.get(field).filter(|v| !v.is_null()) {
                        item.insert(field.into(), value.clone());
                    }
                }
            }
            // The poll's item is asked for no later than a list's item for its PR that still waits.
            if let Some(listed) = rechecks.iter().find(|r| key(r) == key(&item)) {
                crate::work::keep_earliest(&mut item, listed);
            }
            item
        })
        .collect();
    let items = items.as_slice();
    let (mut finished, waiting): (Vec<Object>, Vec<Object>) = rechecks
        .iter()
        .cloned()
        .partition(|r| listed.contains(&key(r)));
    // The PRs the user asked for on the recheck list, at whatever head: a poll's item for one, which
    // replaces the list's item, as after the author pushed, is asked for too.
    let requested: Vec<_> = rechecks
        .iter()
        .filter(|r| asked_for(r, read_object(&record_path(state, r)).as_ref()))
        .map(key)
        .collect();
    let (mut work, mut drops) = (vec![], vec![]);
    let all = items
        .iter()
        .map(|i| (i, false))
        .chain(waiting.iter().map(|r| (r, true)));
    for (item, from_list) in all {
        let path = record_path(state, item);
        let mut record = read_object(&path);
        if record
            .as_ref()
            .is_some_and(|r| str_of(r, "status") == Some("running"))
            && lock::holder(
                state,
                &crate::work::lock_path(state, item),
                "whooper-review",
            )
            .is_none()
        {
            if write {
                write_record(state, item, "failed")?;
                record = read_object(&path);
            } else if let Some(r) = record.as_mut() {
                let failures = r.get("failures").and_then(Value::as_i64).unwrap_or(0);
                r.insert("status".into(), "failed".into());
                r.insert("failures".into(), (failures + 1).into());
            }
        }
        let status = record.as_ref().and_then(|r| str_of(r, "status"));
        let failures = record
            .as_ref()
            .and_then(|r| r.get("failures"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let repo = str_of(item, "repo").unwrap_or("");
        let url = format!("https://github.com/{repo}/pull/{}", item["pr"]);
        let hold = crate::decide::hold_at(
            state,
            repo,
            item["pr"].as_i64().unwrap_or(0),
            str_of(item, "head_sha").unwrap_or_default(),
        );
        let mut reason = None;
        if let Some(state_on_github) = closed.get(&url).filter(|_| from_list) {
            reason = Some(format!("{} on GitHub", state_on_github.to_lowercase()));
            finished.push(item.clone());
        } else if hold == Hold::Parked {
            reason = Some("parked by you".into());
        } else if matches!(hold, Hold::Done | Hold::Removed) {
            reason = Some(if hold == Hold::Done {
                "marked done by you at this head".into()
            } else {
                "taken off the list by you at this head".into()
            });
            if from_list {
                finished.push(item.clone());
            }
        } else if !repos.includes(
            repo,
            asked_for(item, record.as_ref()) || requested.contains(&key(item)),
        ) {
            reason = Some(format!("the config has no [repos.\"{repo}\"] table"));
        } else if status == Some("running") {
            reason = Some("running at this head".into());
        } else if status == Some("retry") {
            // The user asked for this review, so the failure limit does not hold it.
        } else if record.is_some() && (status == Some("done") || failures >= MAX_FAILURES) {
            reason = Some(if status == Some("done") {
                "done at this head".into()
            } else {
                format!("failed {failures} times at this head")
            });
            if from_list {
                finished.push(item.clone());
            }
        } else if from_list && status == Some("stale") && crate::request::runs_once(item) {
            // whooper review marked the head stale at its end and listed nothing at the new head.
            reason = Some(
                "reviewed at this head; new commits came after, and the request runs once".into(),
            );
            finished.push(item.clone());
        }
        match reason {
            Some(reason) => drops.push((item.clone(), reason)),
            None => work.push((queue_class(item, from_list, status), item.clone())),
        }
    }
    Ok(Selection {
        work: crate::queue_order::arrange_items(
            state,
            &crate::queue_order::read(state),
            queue_order(work),
        ),
        drops,
        finished,
    })
}

/// Whether the user asked for item's review: its source is a whooper request, or its record, whose
/// status is status, says retry, as whooper rerun, Review anyway, and a request write it.
pub fn asked_by_user(item: &Object, status: Option<&str>) -> bool {
    str_of(item, "source") == Some("request") || status == Some("retry")
}

/// Whether someone asked for item's review, rather than its PR only requesting the user's review on
/// GitHub: the user (asked_by_user, or a record at its head that says so, which outlasts a failed
/// review) or a colleague in a Slack ask. While [review] auto_environment
/// is "asked", only such a review sets up a repo without a [repos] table (crate::config::Reviewed).
pub fn asked_for(item: &Object, record: Option<&Object>) -> bool {
    let status = record.and_then(|r| str_of(r, "status"));
    asked_by_user(item, status)
        || str_of(item, "source") == Some("slack_ask")
        || record.is_some_and(|r| r.get(crate::work::ASKED) == Some(&Value::Bool(true)))
}

/// Where an item goes in the order a round starts its work: 0 for what the user asked for, a whooper
/// request or a record that says retry (whooper rerun, Review anyway, or a request at this head); 1 for
/// a GitHub review request the poll lists; 2 for the rest of the recheck list; 3 for the poll's Slack
/// asks and anything else.
fn queue_class(item: &Object, from_list: bool, status: Option<&str>) -> u8 {
    if asked_by_user(item, status) {
        0
    } else if !from_list && str_of(item, "source") == Some("github_request") {
        1
    } else if from_list {
        2
    } else {
        3
    }
}

/// The work in queue_class's order, keeping the order select read the items in within a class, except
/// that the PRs of one request's stack start bottom first, together where the stack's first PR was:
/// the recheck list holds them by PR number.
fn queue_order(work: Vec<(u8, Object)>) -> Vec<Object> {
    let stack_of = |item: &Object| {
        item.get("stack")
            .and_then(|s| s["prs"].as_array())
            .map(|prs| {
                prs.iter()
                    .map(|p| (p["repo"].clone(), p["pr"].clone()))
                    .collect::<Vec<_>>()
            })
    };
    let mut keyed: Vec<((u8, usize, i64), Object)> = work
        .iter()
        .enumerate()
        .map(|(i, (class, item))| {
            let stack = stack_of(item);
            let group = stack
                .as_ref()
                .and_then(|s| {
                    work[..i]
                        .iter()
                        .position(|(c, other)| c == class && stack_of(other).as_ref() == Some(s))
                })
                .unwrap_or(i);
            let position = item
                .get("stack")
                .and_then(|s| s["position"].as_i64())
                .unwrap_or(0);
            ((*class, group, position), item.clone())
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, item)| item).collect()
}

/// Takes out of selection's work each item at a head whose PR's change is the one the PR's newest
/// review read, as after a rebase that changed no code, and carries that review forward to the head
/// (crate::rebase): the item is dropped, saying which review still applies, and a recheck-list item no
/// longer waits. The other items stay work, also when git could not compare the changes.
fn carry_rebased(state: &Path, rechecks: &[Object], selection: &mut Selection) -> Result<()> {
    let (at, moves): (Vec<usize>, Vec<crate::rebase::Move>) = selection
        .work
        .iter()
        .enumerate()
        .filter_map(|(i, item)| crate::rebase::candidate(state, item).map(|m| (i, m)))
        .unzip();
    if moves.is_empty() {
        return Ok(());
    }
    let carried = crate::rebase::carry_forward(state, &moves, "select")?;
    for ((i, m), same) in at.iter().zip(&moves).zip(carried).rev() {
        if same != Some(true) {
            continue;
        }
        let item = selection.work.remove(*i);
        if rechecks.contains(&item) {
            selection.finished.push(item.clone());
        }
        selection
            .drops
            .push((item, crate::rebase::still_applies(&m.run)));
    }
    Ok(())
}

/// The URLs of the PRs whooper-fetch's look at the recheck list (poll/recheck-prs.json) found merged
/// or closed, with their state.
fn closed_prs(state: &Path) -> std::collections::HashMap<String, String> {
    let looked_up =
        fsx::read_json(&state.join("poll").join("recheck-prs.json")).unwrap_or(Value::Null);
    looked_up
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["state"] != "OPEN")
        .map(|p| {
            (
                p["url"].as_str().unwrap_or("").to_string(),
                p["state"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// Selects from items, the poll's, and the recheck list's items that keep, as select_work does,
/// carries rebased reviews forward, says what it dropped, and takes the finished items, with their
/// start-now files (crate::work::ask_start), off the list.
/// It holds the sync lock and the list folder's lock, which list_again writes under too, so a mark
/// written meanwhile waits for the deletes instead of being deleted with the item it replaces.
fn select_from(
    state: &Path,
    items: &[Object],
    keep: impl Fn(&Object) -> bool,
    repos: &crate::config::Reviewed,
) -> Result<Selection> {
    // A sync queues reviews and carries reviews forward, which decides what this selects, so the
    // two never overlap.
    let _sync = crate::sync::lock(state)?;
    let closed = closed_prs(state);
    let list = state.join("rechecks");
    fs::create_dir_all(&list)?;
    let _lock = crate::lock::folder(&list)?;
    let rechecks: Vec<Object> = fsx::entries(&list)
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| read_object(p))
        .filter(|item| keep(item))
        .collect();
    let mut selection = select_work(state, items, &rechecks, repos, &closed, true)?;
    carry_rebased(state, &rechecks, &mut selection)?;
    for (item, reason) in &selection.drops {
        eprintln!(
            "whooper-select: dropped {}#{} {}: {reason}",
            str_of(item, "repo").unwrap_or(""),
            item["pr"],
            str_of(item, "kind").unwrap_or("")
        );
    }
    for item in &selection.finished {
        let _ = fs::remove_file(recheck_path(state, item));
        let _ = fs::remove_file(crate::work::start_path(state, item));
    }
    Ok(selection)
}

/// What a round would select of the recheck list now, with no poll, for whooper status: select_work's
/// work and drops, read without the sync lock or the list folder's lock, which a round or a sync may
/// hold for seconds, and writing nothing. It leaves out carry_rebased, which runs git: an item whose
/// head only rebased the PR shows until the round drops it. None when a read fails.
pub fn preview_listed(state: &Path, repos: &crate::config::Reviewed) -> Option<Selection> {
    let rechecks: Vec<Object> = fsx::entries(&state.join("rechecks"))
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| read_object(p))
        .collect();
    select_work(state, &[], &rechecks, repos, &closed_prs(state), false).ok()
}

/// whooper select: the work items to start, one JSON object per line, from the newest poll output and
/// the recheck list, which loses the entries that no longer wait.
pub fn select(state: &Path, repos: &crate::config::Reviewed) -> Result<Vec<Object>> {
    let poll = state.join("poll");
    let Some(newest) = newest_poll(&poll) else {
        fail!("whooper-select: no poll output in {}", poll.display())
    };
    let Some(items) = poll_output(&newest) else {
        fail!("whooper-select: {} holds no poll output", newest.display())
    };
    Ok(select_from(state, &items, |_| true, repos)?.work)
}

/// The newest poll output in poll: outputs are named by their UTC start time, so the last name is the
/// newest.
pub fn newest_poll(poll: &Path) -> Option<std::path::PathBuf> {
    fsx::entries(poll).into_iter().rfind(|p| {
        let name = fsx::name_of(p);
        name.ends_with("Z.json") && name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// The items of the poll output at path, or None when it holds none.
pub fn poll_output(path: &Path) -> Option<Vec<Object>> {
    let output = fsx::read_object(path)?;
    Some(
        output
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| i.as_object().cloned())
            .collect(),
    )
}

/// Whether the user asked for the recheck list's item to start now and no review of it started since:
/// its record at its head says retry, as whooper rerun, Review anyway, and whooper request --queue
/// write it, and a review's start replaces; or a manual sync or whooper start asked for it
/// (crate::work::start_asked), which lifts no hold.
pub fn start_waits(state: &Path, item: &Object) -> bool {
    read_object(&record_path(state, item)).is_some_and(|r| str_of(&r, "status") == Some("retry"))
        || crate::work::start_asked(state, item)
}

/// The recheck list's items the user asked to start now (start_waits), and those whose wait for their
/// PR to settle came to its end (crate::settle::due). A round started for the user (whooper round
/// --user) reviews only these, and a round that runs adds them to its queue (crate::round). It needs no
/// poll output.
pub fn select_user(state: &Path, repos: &crate::config::Reviewed) -> Result<Vec<Object>> {
    let now = jiff::Timestamp::now().as_second();
    let keep = |item: &Object| start_waits(state, item) || crate::settle::due(item, now);
    Ok(select_from(state, &[], keep, repos)?.work)
}

/// What a round would start now of the recheck list's items that keep, with no poll: its work, and
/// each item it drops with why, as a manual sync and whooper start ask before they start them.
pub fn select_listed(
    state: &Path,
    repos: &crate::config::Reviewed,
    keep: impl Fn(&Object) -> bool,
) -> Result<Selection> {
    select_from(state, &[], keep, repos)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;
    use eevee_os::spawn::Spawn;

    fn repos() -> crate::config::Reviewed {
        crate::config::Reviewed {
            table: json!({"example-org/example-repo": {}, "sample-org/plain-repo": {}})
                .as_object()
                .unwrap()
                .clone(),
            unlisted: None,
        }
    }

    fn work_item(kind: &str, head: &str) -> Object {
        json!({"kind": kind, "repo": "example-org/example-repo", "pr": 12, "head_sha": head,
               "base_ref": "master", "source": "reviewed_by_user", "slack": null, "reason": "r"})
        .as_object()
        .unwrap()
        .clone()
    }

    fn item() -> Object {
        work_item("first_review", "head3")
    }

    fn with(item: &Object, fields: Value) -> Object {
        let mut out = item.clone();
        out.extend(fields.as_object().unwrap().clone());
        out
    }

    /// A recheck-list item: PR 12, which only a Slack ask brought in, as submit lists it on finding its
    /// head moved to head3.
    fn listed_again() -> Object {
        with(
            &item(),
            json!({"source": "slack_ask", "reason": "Alex asked for a review.",
                   "slack": {"ts": "1943194837.000100", "tagged_user": true,
                             "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"}}),
        )
    }

    struct State(tempfile::TempDir);

    impl State {
        fn new() -> State {
            State(tempfile::tempdir().unwrap())
        }

        fn path(&self) -> &Path {
            self.0.path()
        }

        fn record_in(
            &self,
            pr_dir: &str,
            name: &str,
            status: &str,
            failures: i64,
            started_at: &str,
        ) {
            let path = self.path().join("prs").join(pr_dir).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let record = json!({"status": status, "failures": failures, "started_at": started_at});
            fs::write(path, record.to_string()).unwrap();
        }

        fn record(&self, name: &str, status: &str, failures: i64) {
            self.record_in(
                "example-org-example-repo-12",
                name,
                status,
                failures,
                "2031-08-01T16:00:00Z",
            );
        }

        /// Makes the run run_id of item.
        fn make_run(&self, run_id: &str, item: &Object) -> PathBuf {
            let run = self.path().join("runs").join(run_id);
            fs::create_dir_all(&run).unwrap();
            let ran = with(item, json!({"run_id": run_id, "agent": "claude"}));
            fs::write(run.join("run.json"), Value::Object(ran).to_string()).unwrap();
            run
        }

        fn select(&self, items: &[Object], rechecks: &[Object]) -> Selection {
            self.select_at(items, rechecks, &HashMap::new())
        }

        fn select_at(
            &self,
            items: &[Object],
            rechecks: &[Object],
            closed: &HashMap<String, String>,
        ) -> Selection {
            select_work(self.path(), items, rechecks, &repos(), closed, true).unwrap()
        }

        fn selected(&self, item: &Object) -> bool {
            let s = self.select(std::slice::from_ref(item), &[]);
            assert_eq!(s.work.len() + s.drops.len(), 1);
            !s.work.is_empty()
        }
    }

    type Got = (Vec<Object>, Vec<(Object, String)>, Vec<Object>);

    fn got(s: Selection) -> Got {
        (s.work, s.drops, s.finished)
    }

    fn dropped(item: &Object, why: &str) -> Vec<(Object, String)> {
        vec![(item.clone(), why.to_string())]
    }

    #[test]
    fn an_item_without_a_record_is_work() {
        assert!(State::new().selected(&item()));
    }

    #[test]
    fn a_repo_the_config_does_not_list_is_dropped() {
        let unlisted = with(&item(), json!({"repo": "example-org/unlisted-repo"}));
        assert_eq!(
            got(State::new().select(std::slice::from_ref(&unlisted), &[])),
            (
                vec![],
                dropped(
                    &unlisted,
                    "the config has no [repos.\"example-org/unlisted-repo\"] table"
                ),
                vec![]
            )
        );
    }

    #[test]
    fn a_repo_the_config_does_not_list_is_work_while_reviews_write_environments() {
        let unlisted = with(&item(), json!({"repo": "example-org/unlisted-repo"}));
        let state = State::new();
        let repos = crate::config::Reviewed {
            unlisted: Some(crate::config::AutoEnvironment::All),
            ..repos()
        };
        let s = select_work(
            state.path(),
            std::slice::from_ref(&unlisted),
            &[],
            &repos,
            &HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(got(s), (vec![unlisted], vec![], vec![]));
    }

    #[test]
    fn a_repo_the_config_does_not_list_is_work_only_when_asked_for_by_default() {
        let unlisted = |source: &str, pr: i64| {
            with(
                &item(),
                json!({"repo": "example-org/unlisted-repo", "pr": pr, "source": source}),
            )
        };
        let (plain, slack, request) = (
            unlisted("github_request", 1),
            unlisted("slack_ask", 2),
            unlisted("request", 3),
        );
        let state = State::new();
        let repos = crate::config::Reviewed {
            unlisted: Some(crate::config::AutoEnvironment::Asked),
            ..repos()
        };
        let s = select_work(
            state.path(),
            &[plain.clone(), slack.clone(), request.clone()],
            &[],
            &repos,
            &HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(
            s.drops,
            vec![(
                plain.clone(),
                "the config has no [repos.\"example-org/unlisted-repo\"] table".to_string()
            )]
        );
        assert_eq!(s.work, vec![request, slack]);
        // A rerun the user asked for, whose record says retry, is asked for too.
        crate::work::write_record(state.path(), &plain, "retry").unwrap();
        let s = select_work(
            state.path(),
            std::slice::from_ref(&plain),
            &[],
            &repos,
            &HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(s.work, vec![plain.clone()]);
        // It stays asked for once its review failed, so the next round retries it.
        crate::work::write_record(state.path(), &plain, "running").unwrap();
        crate::work::write_record(state.path(), &plain, "failed").unwrap();
        let s = select_work(
            state.path(),
            std::slice::from_ref(&plain),
            &[],
            &repos,
            &HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(s.work, vec![plain.clone()]);
        // A poll's item at a new head is asked for while the list holds a request of its PR.
        let moved = with(&plain, json!({"head_sha": "head4"}));
        let request = with(&plain, json!({"source": "request"}));
        let s = select_work(
            state.path(),
            std::slice::from_ref(&moved),
            &[request],
            &repos,
            &HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(s.work, vec![moved]);
    }

    #[test]
    fn a_record_at_this_head_and_kind_decides() {
        for (status, failures, want) in [
            ("done", 0, false),
            // No live whooper review holds the PR's lock, so the review that wrote it is gone.
            ("running", 0, true),
            ("failed", 2, true),
            ("failed", 3, false),
            ("stale", 0, true),
        ] {
            let state = State::new();
            state.record("head3.first_review.json", status, failures);
            assert_eq!(state.selected(&item()), want, "{status} {failures}");
        }
    }

    #[test]
    fn a_request_run_once_whose_pr_got_new_commits_during_its_review_is_finished_not_reviewed_again()
     {
        // whooper review marks the reviewed head stale and, for a request run once, lists nothing at
        // the new head, so the request's item at the reviewed head must leave the list.
        let state = State::new();
        state.record("head3.first_review.json", "stale", 0);
        let request = with(
            &item(),
            json!({"source": "request", crate::request::REREVIEW: false}),
        );
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&request))),
            (
                vec![],
                dropped(
                    &request,
                    "reviewed at this head; new commits came after, and the request runs once"
                ),
                vec![request.clone()]
            )
        );
        // Asked with --rereview, a stale head is still work, as for any listed item.
        let rereview = with(&request, json!({crate::request::REREVIEW: true}));
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&rereview))).0,
            vec![rereview.clone()]
        );
    }

    #[test]
    fn a_running_record_whose_review_is_gone_counts_as_a_failure() {
        let state = State::new();
        let lock = state.path().join("locks/example-org-example-repo-12");
        let mut gone = std::process::Command::new("true").spawn_locked().unwrap();
        gone.wait().unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn_locked()
            .unwrap();
        let path = state
            .path()
            .join("prs/example-org-example-repo-12/head3.first_review.json");
        for holder in [None, Some(gone.id()), Some(other.id())] {
            let _ = fs::remove_dir_all(&lock);
            if let Some(pid) = holder {
                fs::create_dir_all(&lock).unwrap();
                fs::write(lock.join("pid"), format!("{pid}\n")).unwrap();
            }
            state.record("head3.first_review.json", "running", 1);
            assert_eq!(
                got(state.select(&[item()], &[])),
                (vec![item()], vec![], vec![])
            );
            let record = fsx::read_json(&path).unwrap();
            assert_eq!(record["status"], "failed", "{holder:?}");
            assert_eq!(record["failures"], 2);
            assert_eq!(record["started_at"], "2031-08-01T16:00:00Z");
        }
        other.kill().unwrap();
        other.wait().unwrap();
        // The failure counts toward the limit as any other: the head's third failure drops the item and
        // takes it off the recheck list.
        let listed = listed_again();
        state.record("head3.first_review.json", "running", 2);
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (
                vec![],
                dropped(&listed, "failed 3 times at this head"),
                vec![listed]
            )
        );
    }

    #[test]
    fn a_running_record_a_live_review_holds_is_dropped() {
        let state = State::new();
        let holder = state.path().join("bin/whooper");
        fs::create_dir_all(holder.parent().unwrap()).unwrap();
        fs::write(&holder, "#!/bin/sh\nsleep 30\n").unwrap();
        std::os::unix::fs::PermissionsExt::set_mode(
            &mut fs::metadata(&holder).unwrap().permissions(),
            0o755,
        );
        fs::set_permissions(&holder, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut live = std::process::Command::new(&holder)
            .arg("review")
            .spawn_locked()
            .unwrap();
        let lock = state.path().join("locks/example-org-example-repo-12");
        fs::create_dir_all(&lock).unwrap();
        fs::write(lock.join("pid"), format!("{}\n", live.id())).unwrap();
        state.record("head3.first_review.json", "running", 1);
        let s = state.select(&[item()], &[]);
        live.kill().unwrap();
        live.wait().unwrap();
        assert_eq!(
            got(s),
            (vec![], dropped(&item(), "running at this head"), vec![])
        );
    }

    #[test]
    fn a_record_for_another_head_kind_or_pr_does_not_match() {
        let state = State::new();
        state.record("head2.first_review.json", "done", 0);
        state.record("head3.recheck.json", "done", 0);
        state.record_in(
            "example-org-example-repo-1",
            "head3.first_review.json",
            "done",
            0,
            "2031-08-01T16:00:00Z",
        );
        assert!(state.selected(&item()));
    }

    #[test]
    fn an_unreadable_record_counts_as_none() {
        // Such as one cut short by a crash before write_record wrote through a temporary file.
        for text in ["", "{\"status\": \"do", "[]"] {
            let state = State::new();
            let path = state
                .path()
                .join("prs/example-org-example-repo-12/head3.first_review.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            assert_eq!(
                got(state.select(&[item()], &[])),
                (vec![item()], vec![], vec![]),
                "{text}"
            );
        }
    }

    #[test]
    fn a_recheck_list_item_whose_pr_github_reports_merged_or_closed_leaves_the_list() {
        let state = State::new();
        let [merged, closed, still_open] =
            [13, 14, 15].map(|number| with(&listed_again(), json!({"pr": number})));
        let states: HashMap<String, String> = [
            (
                "https://github.com/example-org/example-repo/pull/13",
                "MERGED",
            ),
            (
                "https://github.com/example-org/example-repo/pull/14",
                "CLOSED",
            ),
        ]
        .into_iter()
        .map(|(u, s)| (u.to_string(), s.to_string()))
        .collect();
        let all = [merged.clone(), closed.clone(), still_open.clone()];
        assert_eq!(
            got(state.select_at(&[], &all, &states)),
            (
                vec![still_open],
                vec![
                    (merged.clone(), "merged on GitHub".into()),
                    (closed.clone(), "closed on GitHub".into())
                ],
                vec![merged.clone(), closed]
            )
        );
        // Not even a rerun reviews a merged PR.
        state.record_in(
            "example-org-example-repo-13",
            "head3.first_review.json",
            "retry",
            0,
            "2031-08-01T16:00:00Z",
        );
        assert_eq!(
            got(state.select_at(&[], std::slice::from_ref(&merged), &states)),
            (vec![], dropped(&merged, "merged on GitHub"), vec![merged])
        );
    }

    #[test]
    fn no_daily_limit_holds_a_recheck_list_item_however_many_reviews_its_pr_had_today() {
        let state = State::new();
        for head in ["head0", "head1", "head2", "head4", "head5"] {
            state.record(&format!("{head}.first_review.json"), "done", 0);
        }
        let listed = listed_again();
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (vec![listed], vec![], vec![])
        );
        assert!(state.selected(&item()));
    }

    #[test]
    fn a_recheck_list_item_is_work_until_a_review_at_its_head_is_done_or_gives_up() {
        let listed = listed_again();
        for (record, selected, finished) in [
            (None, true, false),
            (Some(("running", 0)), true, false),
            (Some(("failed", 2)), true, false),
            (Some(("failed", 3)), false, true),
            (Some(("done", 0)), false, true),
        ] {
            let state = State::new();
            if let Some((status, failures)) = record {
                state.record("head3.first_review.json", status, failures);
            }
            let s = state.select(&[], std::slice::from_ref(&listed));
            let want = |yes: bool| if yes { vec![listed.clone()] } else { vec![] };
            assert_eq!(s.work, want(selected), "{record:?}");
            assert_eq!(s.finished, want(finished), "{record:?}");
        }
    }

    #[test]
    fn the_poll_listing_the_pr_finishes_its_recheck_list_item() {
        // Such as a new ask for the PR, which the poll lists at the head the PR has now.
        let (polled, listed) = (work_item("first_review", "head4"), listed_again());
        assert_eq!(
            got(State::new().select(std::slice::from_ref(&polled), std::slice::from_ref(&listed))),
            (vec![polled], vec![], vec![listed])
        );
    }

    #[test]
    fn a_rerun_is_work_whatever_earlier_reviews_at_its_head_did() {
        let state = State::new();
        for head in ["head0", "head1", "head2"] {
            state.record(&format!("{head}.first_review.json"), "stale", 0);
        }
        state.record("head3.first_review.json", "retry", 3);
        let listed = listed_again();
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (vec![listed.clone()], vec![], vec![])
        );
        // A poll that lists the PR finishes the list's item, and the poll's item at that head is the work.
        assert_eq!(
            got(state.select(&[item()], std::slice::from_ref(&listed))),
            (vec![item()], vec![], vec![listed.clone()])
        );
        // Once the review starts, its record counts as any other: here it failed a fourth time.
        state.record("head3.first_review.json", "failed", 4);
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (
                vec![],
                dropped(&listed, "failed 4 times at this head"),
                vec![listed]
            )
        );
    }

    #[test]
    fn a_pr_done_or_removed_at_a_head_holds_back_that_head_until_new_commits() {
        use crate::intent::Intent;
        let state = State::new();
        let listed = listed_again();
        let standing = with(&item(), json!({"source": "github_request"}));
        let mut new_ask = listed.clone();
        new_ask["slack"]["ts"] = json!("1943198437.000200");
        let (repo, pr) = ("example-org/example-repo", 12);
        for (intent, why) in [
            (
                Intent::Done {
                    head: "head3".into(),
                    at: 1,
                },
                "marked done by you at this head",
            ),
            (
                Intent::Removed {
                    head: "head3".into(),
                    at: 1,
                },
                "taken off the list by you at this head",
            ),
        ] {
            crate::intent::write(state.path(), repo, pr, &intent).unwrap();
            // A GitHub request, a Slack ask, or a new Slack post at that head, and a record that says
            // retry, as one the user queued and then took off, are held back.
            state.record("head3.first_review.json", "retry", 0);
            for polled in [standing.clone(), listed.clone(), new_ask.clone()] {
                assert_eq!(
                    got(state.select(std::slice::from_ref(&polled), &[])),
                    (vec![], dropped(&polled, why), vec![])
                );
            }
            // The recheck list's item at that head leaves the list.
            assert_eq!(
                got(state.select(&[], std::slice::from_ref(&listed))),
                (vec![], dropped(&listed, why), vec![listed.clone()])
            );
            // New commits are another head, which the intent does not hold.
            let newer = with(&standing, json!({"head_sha": "head4"}));
            assert_eq!(
                got(state.select(std::slice::from_ref(&newer), &[])),
                (vec![newer], vec![], vec![])
            );
            // Cleared, as --undo and whooper rerun leave it, nothing is held back.
            crate::intent::clear(state.path(), repo, pr).unwrap();
            assert_eq!(
                got(state.select(std::slice::from_ref(&standing), &[])),
                (vec![standing.clone()], vec![], vec![])
            );
        }
    }

    #[test]
    fn a_parked_pr_holds_back_every_review_of_it_until_unparked() {
        let state = State::new();
        let listed = listed_again();
        state.make_run("20310801T150000Z-12", &listed);
        let (repo, pr) = ("example-org/example-repo", 12);
        crate::intent::write(
            state.path(),
            repo,
            pr,
            &crate::intent::Intent::Parked { at: 1 },
        )
        .unwrap();
        let standing = with(&item(), json!({"source": "github_request"}));
        let mut new_ask = listed.clone();
        new_ask["slack"]["ts"] = json!("1943198437.000200");
        // Unlike a removal, a new request holds back too: new commits or a new Slack post.
        for polled in [
            standing.clone(),
            listed.clone(),
            new_ask,
            with(&standing, json!({"head_sha": "head4"})),
        ] {
            assert_eq!(
                got(state.select(std::slice::from_ref(&polled), &[])),
                (vec![], dropped(&polled, "parked by you"), vec![])
            );
        }
        // The recheck list's item for the PR stays on the list for after the unpark.
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (vec![], dropped(&listed, "parked by you"), vec![])
        );
        // A record that says retry does not get past it: whooper rerun unparks the PR first.
        state.record("head3.first_review.json", "retry", 0);
        assert_eq!(
            got(state.select(std::slice::from_ref(&standing), &[])),
            (vec![], dropped(&standing, "parked by you"), vec![])
        );
        state.record("head3.first_review.json", "failed", 1);
        // Unparked, as park --undo leaves it, nothing is held back.
        crate::intent::clear(state.path(), repo, pr).unwrap();
        assert_eq!(
            got(state.select(&[], std::slice::from_ref(&listed))),
            (vec![listed.clone()], vec![], vec![])
        );
    }

    #[test]
    fn failures_add_up_across_runs_and_done_keeps_the_run_start() {
        let state = State::new();
        let path = state
            .path()
            .join("prs/example-org-example-repo-12/head3.first_review.json");
        let read = || fsx::read_json(&path).unwrap();
        write_record(state.path(), &item(), "running").unwrap();
        let first = read()["started_at"].clone();
        assert_eq!(read()["failures"], 0);
        write_record(state.path(), &item(), "failed").unwrap();
        assert_eq!(
            read(),
            json!({"status": "failed", "failures": 1, "started_at": first})
        );
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write_record(state.path(), &item(), "running").unwrap();
        let second = read()["started_at"].clone();
        assert_ne!(second, first);
        assert_eq!(read()["failures"], 1);
        write_record(state.path(), &item(), "done").unwrap();
        assert_eq!(
            read(),
            json!({"status": "done", "failures": 1, "started_at": second})
        );
        // select reads the same record.
        assert!(state.select(&[item()], &[]).work.is_empty());
    }

    #[test]
    fn write_record_waits_for_the_pr_folders_lock() {
        let state = State::new();
        let folder = state.path().join("prs/example-org-example-repo-12");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("head3.first_review.json");
        let root = state.path().to_path_buf();
        let writer;
        {
            // Another writer, such as submit marking the head stale, holds the folder's lock and writes
            // the record meanwhile; this write waits, then counts from what it wrote.
            let _held = crate::lock::folder(&folder).unwrap();
            writer = std::thread::spawn(move || write_record(&root, &item(), "failed").unwrap());
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert!(!writer.is_finished());
            fs::write(
                &path,
                r#"{"status": "running", "failures": 1, "started_at": "2031-08-01T16:00:00+00:00"}"#,
            )
            .unwrap();
        }
        writer.join().unwrap();
        assert_eq!(
            fsx::read_json(&path).unwrap(),
            json!({"status": "failed", "failures": 2, "started_at": "2031-08-01T16:00:00+00:00"})
        );
        // Written through a temporary file, which leaves nothing beside the record.
        let names: Vec<String> = fsx::entries(&folder)
            .iter()
            .map(|p| fsx::name_of(p))
            .collect();
        assert_eq!(names, ["head3.first_review.json"]);
    }

    #[test]
    fn an_unreadable_record_starts_over() {
        let state = State::new();
        let path = state
            .path()
            .join("prs/example-org-example-repo-12/head3.first_review.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"status": "runn"#).unwrap();
        write_record(state.path(), &item(), "failed").unwrap();
        let record = fsx::read_json(&path).unwrap();
        assert_eq!(record["status"], "failed");
        assert_eq!(record["failures"], 1);
        assert!(record["started_at"].as_str().is_some());
    }
}
