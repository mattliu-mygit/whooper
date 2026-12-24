//! The order the user set for the reviews that wait to start: whooper queue move, which the page's
//! drag and Move to top call, keeps it in <state>/queue-order.json as {"prs": ["owner/repo#12", ...]},
//! the first to start first.
//!
//! The rounds and whooper status order the reviews that wait by it (arrange): first the reviews the
//! user asked for that the list leaves out (crate::select::asked_by_user), such as a rerun pressed
//! after the last move, which start next as without a list; then the list's PRs, in its order; then
//! the rest, in Whooper's usual order. A move saves the whole queue as whooper status gives it, with
//! the move applied, so the list holds only PRs that wait: that drops what finished or left the queue
//! since. A round takes a PR off once it starts its review, and whooper start and whooper rerun take
//! off the PRs they start, so those start next.
//!
//! The order only orders what would start. A running review goes on; a round starts the first that
//! waits each time a slot frees; the holds and the [schedule] hours stay as they were. A move keeps a
//! review in its round, with one exception: a review that waits for the next round, moved among the
//! running round's queue joins that round at its new place (pull), as Start now would start it,
//! unless something holds it back (held), in which case the move fails and says why. A review the
//! running round holds never moves out of it to a later round: a move past the round's last review
//! leaves it last in the round.

use std::path::Path;

use serde_json::json;

use crate::config::Schedule;
use crate::fail;
use crate::fsx::{self, Object, Result};

/// The file in the state folder that holds the order.
pub const FILE: &str = "queue-order.json";

/// The PRs in the order the user set, first to start first; empty when the user set none.
pub fn read(state: &Path) -> Vec<String> {
    fsx::read_json(&state.join(FILE))
        .and_then(|v| v["prs"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(String::from))
        .collect()
}

/// Saves prs as the order, or deletes the file once none is left. The caller holds the state folder's
/// lock, which whooper queue move and the rounds write under, so neither loses the other's change.
fn save(state: &Path, prs: &[String]) -> Result<()> {
    if prs.is_empty() {
        match std::fs::remove_file(state.join(FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => return Ok(()),
        }
    }
    eevee_os::fs::write_atomic(
        &state.join(FILE),
        (fsx::pretty(&json!({ "prs": prs })) + "\n").as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// Takes prs off the order, as once their reviews start. Reads without the lock first, so a round
/// whose user set no order writes nothing.
pub fn forget(state: &Path, prs: &[String]) -> Result<()> {
    if !read(state).iter().any(|p| prs.contains(p)) {
        return Ok(());
    }
    let _lock = crate::lock::folder(state)?;
    let mut order = read(state);
    order.retain(|p| !prs.contains(p));
    save(state, &order)
}

/// items in the order the user set (see the module's comment), keeping their order among the items
/// it leaves equal; of gives each item's PR, owner/repo#12, and whether the user asked for its review.
/// Without an order, items come back as they are.
pub fn arrange<T>(order: &[String], items: Vec<T>, of: impl Fn(&T) -> (String, bool)) -> Vec<T> {
    if order.is_empty() {
        return items;
    }
    let mut keyed: Vec<((u8, usize), T)> = items
        .into_iter()
        .map(|item| {
            let (pr, asked) = of(&item);
            let key = match order.iter().position(|p| *p == pr) {
                Some(at) => (1, at),
                None if asked => (0, 0),
                None => (2, 0),
            };
            (key, item)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, item)| item).collect()
}

/// Work items in the order the user set, as arrange orders them, reading whether the user asked for
/// each from its record (crate::round::asked).
pub fn arrange_items(state: &Path, order: &[String], items: Vec<Object>) -> Vec<Object> {
    arrange(order, items, |item| {
        (crate::round::pr_of(item), crate::round::asked(state, item))
    })
}

/// Where whooper queue move puts a PR.
pub enum Place {
    Top,
    Bottom,
    Before(String),
    After(String),
}

/// A review that waits to start, as whooper status lists it in queued: its PR, owner/repo#12; which
/// round starts it, this-round or next-round; and its work item.
pub struct Waiting {
    pub pr: String,
    pub when: &'static str,
    pub item: Object,
}

/// What whooper queue move did: the order it saved, and the work item of the review it pulled into the
/// running round, which whooper run is then asked to take (crate::round::start_now).
pub struct Moved {
    pub saved: Vec<String>,
    pub pulled: Option<Object>,
}

/// whooper queue move: puts pr at place among the reviews that wait to start, queued, as whooper
/// status lists them in order, which it reads under the state folder's lock, and saves them all as
/// the order. Fails when pr, or the PR it goes before or after, does not wait.
///
/// When pr waits for a later round and place is among the running round's queue, at its top while
/// the round's queue holds a review, or before or after one it holds, the move pulls pr into the
/// running round: it asks for pr to start now (crate::work::ask_start), which the round takes into
/// its queue (crate::round::add_user_work) and then orders by the saved order, so pr starts at the
/// place it was moved to. Before that, held says what would hold pr back, and the move fails, saving
/// nothing, with "pr can't start this round: why".
pub fn move_pr(
    state: &Path,
    pr: &str,
    place: &Place,
    schedule: &Schedule,
    queued: impl FnOnce() -> Result<Vec<Waiting>>,
) -> Result<Moved> {
    std::fs::create_dir_all(state)?;
    let _lock = crate::lock::folder(state)?;
    let waiting = queued()?;
    let find = |p: &str| waiting.iter().find(|w| w.pr == p);
    let Some(moved) = find(pr) else {
        fail!(
            "whooper queue move: {pr} has no review waiting to start; whooper status lists those under queued"
        );
    };
    let next_to = match place {
        Place::Before(other) | Place::After(other) => match find(other) {
            Some(other) => Some(other),
            None => fail!(
                "whooper queue move: {other} has no review waiting to start, so {pr} can't go {} it",
                if matches!(place, Place::Before(_)) {
                    "before"
                } else {
                    "after"
                }
            ),
        },
        _ => None,
    };
    let into_round = match place {
        Place::Top => waiting.iter().any(|w| w.when == "this-round"),
        Place::Bottom => false,
        Place::Before(_) | Place::After(_) => next_to.is_some_and(|w| w.when == "this-round"),
    };
    let pulled = (moved.when != "this-round" && into_round).then(|| moved.item.clone());
    if pulled.is_some()
        && let Some(why) = held(state, moved, &waiting, schedule, &fsx::now())
    {
        fail!("whooper queue move: {pr} can't start this round: {why}");
    }
    let mut prs: Vec<String> = waiting.iter().map(|w| w.pr.clone()).collect();
    // Before or after itself leaves it where it is.
    if !matches!(place, Place::Before(other) | Place::After(other) if other == pr) {
        prs.retain(|p| p != pr);
        let at = match place {
            Place::Top => 0,
            Place::Bottom => prs.len(),
            Place::Before(other) => prs.iter().position(|p| p == other).unwrap_or(0),
            Place::After(other) => prs.iter().position(|p| p == other).map_or(0, |at| at + 1),
        };
        prs.insert(at, pr.to_string());
    }
    save(state, &prs)?;
    if let Some(item) = &pulled {
        crate::work::ask_start(state, item, true)?;
    }
    Ok(Moved { saved: prs, pulled })
}

/// whooper unqueue: takes the ref's PR's review that waits to start off the queue, as whooper status
/// lists it in queued, under the state folder's lock: it leaves the recheck list, with an ask to start
/// it now, the order the user set, and the running round's queue (crate::round::unqueue). It holds
/// nothing back: the next poll, sync, or request may queue the PR again. Waits for the running round
/// to drop it, so whooper status agrees once it ends. Fails when the PR has no review waiting to
/// start, as one that runs.
pub fn unqueue(
    state: &Path,
    r: &str,
    queued: impl FnOnce() -> Result<Vec<Waiting>>,
) -> Result<String> {
    let pr = crate::work::PrRef::resolve(state, r, "whooper-unqueue")?.name();
    std::fs::create_dir_all(state)?;
    {
        let _lock = crate::lock::folder(state)?;
        let Some(waiting) = queued()?.into_iter().find(|w| w.pr == pr) else {
            fail!(
                "whooper-unqueue: {pr} has no review waiting to start; whooper status lists those under queued"
            );
        };
        crate::work::unlist(state, &waiting.item)?;
        if waiting.when == "this-round" {
            crate::round::unqueue(state, &waiting.item)?;
        }
        let mut prs = read(state);
        if prs.contains(&pr) {
            prs.retain(|p| *p != pr);
            save(state, &prs)?;
        }
    }
    crate::round::wait_dropped(state, &pr);
    Ok(format!(
        "took {pr}'s review off the queue; the next poll, sync, or request may queue it again"
    ))
}

/// Why moved, a review that waits for a later round, can't join the running round now, or None when
/// nothing holds it: Whooper is paused; the running round is one of the [schedule]'s, not one whooper
/// run started for the reviews the user asked for, and now is outside the schedule's days or hours; or
/// a PR below it in its stack waits for a later round, since a stack's PRs start bottom first. waiting
/// is the whole queue.
fn held(
    state: &Path,
    moved: &Waiting,
    waiting: &[Waiting],
    schedule: &Schedule,
    now: &jiff::Zoned,
) -> Option<String> {
    if state.join("paused").exists() {
        return Some("Whooper is paused".into());
    }
    let round = fsx::read_json(&state.join("round.lock").join("round.json"));
    let user_round = round.is_some_and(|r| r["user"] == true);
    if !user_round && let Some(why) = outside_hours(schedule, now) {
        return Some(why);
    }
    // A stack by the PRs it names, as select::queue_order groups them: a started review's item has
    // its entries' heads and states refreshed, so whole entries differ between two of its PRs.
    let stack = |item: &Object| {
        item.get("stack")
            .and_then(|s| s["prs"].as_array())
            .map(|prs| {
                prs.iter()
                    .map(|p| (p["repo"].clone(), p["pr"].clone()))
                    .collect::<Vec<_>>()
            })
    };
    let position = |item: &Object| item.get("stack").and_then(|s| s["position"].as_i64());
    if let (Some(prs), Some(at)) = (stack(&moved.item), position(&moved.item)) {
        let below = waiting.iter().find(|w| {
            w.when != "this-round"
                && w.pr != moved.pr
                && stack(&w.item).as_ref() == Some(&prs)
                && position(&w.item).is_some_and(|p| p < at)
        });
        if let Some(below) = below {
            return Some(format!(
                "{}, below it in its stack, waits for a later round, and a stack's PRs start bottom first",
                below.pr
            ));
        }
    }
    None
}

/// Why now is outside the [schedule], "outside review hours (10:00–18:00)" or "outside review days
/// (mon, tue, wed, thu, fri)", or None within it.
fn outside_hours(schedule: &Schedule, now: &jiff::Zoned) -> Option<String> {
    let at = now.datetime();
    if crate::config::next_round(schedule, at) <= at {
        return None;
    }
    let today = crate::config::DAYS[at.date().weekday().to_monday_zero_offset() as usize];
    Some(if schedule.days.iter().any(|d| d == today) {
        format!(
            "outside review hours ({}–{})",
            schedule.start.strftime("%H:%M"),
            schedule.end.strftime("%H:%M")
        )
    } else {
        format!("outside review days ({})", schedule.days.join(", "))
    })
}

/// What whooper queue move prints: with json, {"pr", "queued", "pulled"}, queued being the order it
/// saved and pulled whether pr joined the running round; else a line, "moved owner/repo#12 to the top
/// of the queue", or "moved owner/repo#12 into the running round, ahead of owner/repo#13".
pub fn moved_text(pr: &str, place: &Place, moved: &Moved, json: bool) -> String {
    let pulled = moved.pulled.is_some();
    if json {
        return fsx::pretty(&json!({ "pr": pr, "queued": moved.saved, "pulled": pulled }));
    }
    let into = if pulled {
        " into the running round,"
    } else {
        ""
    };
    match place {
        Place::Top if pulled => {
            format!("moved {pr} into the running round, at the top of its queue")
        }
        Place::Top => format!("moved {pr} to the top of the queue"),
        Place::Bottom => format!("moved {pr} to the bottom of the queue"),
        Place::Before(other) => format!("moved {pr}{into} ahead of {other}"),
        Place::After(other) => format!("moved {pr}{into} after {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn without_an_order_items_keep_their_order() {
        let items = vec![("a#1", false), ("a#2", true)];
        assert_eq!(arrange(&[], items.clone(), |i| (i.0.into(), i.1)), items);
    }

    #[test]
    fn asked_items_off_the_order_go_first_then_the_order_then_the_rest() {
        // a#4 arrived after the move and the user asked for it; a#5 arrived on its own.
        let items = vec![
            ("a#1", false),
            ("a#5", false),
            ("a#2", false),
            ("a#4", true),
            ("a#3", false),
        ];
        let got = arrange(&names(&["a#3", "a#1", "a#2"]), items, |i| (i.0.into(), i.1));
        let got: Vec<&str> = got.iter().map(|i| i.0).collect();
        assert_eq!(got, ["a#4", "a#3", "a#1", "a#2", "a#5"]);
    }

    /// The queue of whooper status: each PR of example-org/repo by number, with its round.
    fn queue(list: &[(i64, &'static str)]) -> Vec<Waiting> {
        list.iter()
            .map(|&(pr, when)| Waiting {
                pr: format!("example-org/repo#{pr}"),
                when,
                item: serde_json::json!({"repo": "example-org/repo", "pr": pr, "head_sha": "h", "kind": "first_review"})
                    .as_object()
                    .unwrap()
                    .clone(),
            })
            .collect()
    }

    fn pr(n: i64) -> String {
        format!("example-org/repo#{n}")
    }

    fn prs(list: &[i64]) -> Vec<String> {
        list.iter().map(|&n| pr(n)).collect()
    }

    /// Every day, all day.
    fn always() -> Schedule {
        Schedule {
            interval_minutes: 15,
            start: jiff::civil::time(0, 0, 0, 0),
            end: jiff::civil::time(23, 59, 0, 0),
            days: crate::config::DAYS.iter().map(|d| d.to_string()).collect(),
        }
    }

    fn asked(state: &Path, n: i64) -> bool {
        state
            .join(format!("start-now/example-org-repo-{n}.json"))
            .exists()
    }

    #[test]
    fn a_move_saves_the_whole_queue_with_the_move_and_drops_what_left_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        save(state, &names(&["gone#9", "example-org/repo#2"])).unwrap();
        let rounds = [
            (1, "next-round"),
            (2, "next-round"),
            (3, "next-round"),
            (4, "next-round"),
        ];
        let moved = move_pr(state, &pr(4), &Place::Before(pr(2)), &always(), || {
            Ok(queue(&rounds))
        })
        .unwrap();
        assert_eq!(moved.saved, prs(&[1, 4, 2, 3]));
        assert!(moved.pulled.is_none());
        assert_eq!(read(state), moved.saved);
        move_pr(state, &pr(3), &Place::Top, &always(), || Ok(queue(&rounds))).unwrap();
        assert_eq!(read(state), prs(&[3, 1, 2, 4]));
        move_pr(state, &pr(3), &Place::Bottom, &always(), || {
            Ok(queue(&rounds))
        })
        .unwrap();
        assert_eq!(read(state), prs(&[1, 2, 4, 3]));
        move_pr(state, &pr(1), &Place::After(pr(4)), &always(), || {
            Ok(queue(&rounds))
        })
        .unwrap();
        assert_eq!(read(state), prs(&[2, 3, 4, 1]));
        // No round runs, so nothing joins one.
        assert!(!state.join("start-now").exists());
    }

    #[test]
    fn a_later_rounds_review_moved_among_the_running_rounds_queue_joins_that_round() {
        let rounds = [
            (1, "this-round"),
            (2, "this-round"),
            (3, "next-round"),
            (4, "next-round"),
        ];
        for (place, saved) in [
            (Place::Before(pr(2)), [1, 4, 2, 3]),
            (Place::After(pr(2)), [1, 2, 4, 3]),
            (Place::Top, [4, 1, 2, 3]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let moved =
                move_pr(dir.path(), &pr(4), &place, &always(), || Ok(queue(&rounds))).unwrap();
            assert_eq!(moved.saved, prs(&saved));
            assert_eq!(moved.pulled.unwrap()["pr"], 4);
            assert!(asked(dir.path(), 4));
            // It starts at its place, even when a sync queued it to wait for its PR to settle.
            let mark = fsx::read_json(&dir.path().join("start-now/example-org-repo-4.json"));
            assert_eq!(mark.unwrap()[crate::settle::SKIPS], true);
            assert!(!asked(dir.path(), 3));
        }
        // Within its own round, or to the bottom, it stays in its round.
        let dir = tempfile::tempdir().unwrap();
        for place in [Place::Before(pr(3)), Place::Bottom] {
            let moved =
                move_pr(dir.path(), &pr(4), &place, &always(), || Ok(queue(&rounds))).unwrap();
            assert!(moved.pulled.is_none());
        }
        // A review the running round holds, moved past its round's last, stays in the round.
        let moved = move_pr(dir.path(), &pr(1), &Place::Before(pr(3)), &always(), || {
            Ok(queue(&rounds))
        })
        .unwrap();
        assert_eq!(moved.saved, prs(&[2, 1, 3, 4]));
        assert!(moved.pulled.is_none());
        assert!(!dir.path().join("start-now").exists());
    }

    #[test]
    fn a_review_something_holds_back_does_not_join_the_running_round_and_the_move_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        save(state, &prs(&[1, 2, 3])).unwrap();
        let rounds = [(1, "this-round"), (2, "next-round"), (3, "next-round")];
        let refused = |n: i64, schedule: &Schedule| {
            move_pr(state, &pr(n), &Place::Top, schedule, || Ok(queue(&rounds)))
                .err()
                .unwrap()
                .message
        };
        std::fs::write(state.join("paused"), "").unwrap();
        assert!(refused(2, &always()).ends_with("can't start this round: Whooper is paused"));
        std::fs::remove_file(state.join("paused")).unwrap();
        // Every day but today.
        let today = fsx::now().weekday().to_monday_zero_offset() as usize;
        let never = Schedule {
            days: always()
                .days
                .into_iter()
                .enumerate()
                .filter(|(i, _)| *i != today)
                .map(|(_, d)| d)
                .collect(),
            ..always()
        };
        let why = refused(2, &never);
        assert!(
            why.contains("can't start this round: outside review days ("),
            "{why}"
        );
        // A round whooper run started for the reviews the user asked for starts it whatever the hours.
        std::fs::create_dir_all(state.join("round.lock")).unwrap();
        std::fs::write(state.join("round.lock/round.json"), r#"{"user": true}"#).unwrap();
        let moved = move_pr(state, &pr(2), &Place::Top, &never, || Ok(queue(&rounds))).unwrap();
        assert!(moved.pulled.is_some());
        assert_eq!(read(state), prs(&[2, 1, 3]));
        // The refused moves saved nothing and asked for nothing.
        assert!(!asked(state, 3));
    }

    #[test]
    fn a_stacks_pr_joins_the_running_round_only_after_the_prs_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut rounds = queue(&[(1, "this-round"), (5, "next-round"), (6, "next-round")]);
        let stack = serde_json::json!({"prs": [{"repo": "example-org/repo", "pr": 5}, {"repo": "example-org/repo", "pr": 6}]});
        for (w, position) in rounds[1..].iter_mut().zip([1, 2]) {
            let mut s = stack.clone();
            s["position"] = position.into();
            // A started review's item had its stack's entries refreshed, as base_change::refresh does,
            // and its re-review copies them, so the two lists differ but in the PRs they name.
            if position == 2 {
                s["prs"][0]["head_sha"] = "refreshed".into();
                s["prs"][0]["state"] = "MERGED".into();
            }
            w.item.insert("stack".into(), s);
        }
        let e = move_pr(dir.path(), &pr(6), &Place::Top, &always(), move || {
            Ok(rounds)
        })
        .err()
        .unwrap();
        assert_eq!(
            e.message,
            format!(
                "whooper queue move: {} can't start this round: {}, below it in its stack, waits for a later round, and a stack's PRs start bottom first",
                pr(6),
                pr(5)
            )
        );
    }

    #[test]
    fn outside_hours_names_the_hours_on_a_review_day_and_the_days_on_another() {
        let mut schedule = always();
        schedule.start = jiff::civil::time(10, 0, 0, 0);
        schedule.end = jiff::civil::time(18, 0, 0, 0);
        schedule.days = names(&["mon", "tue", "wed", "thu", "fri"]);
        // 2031-08-01 is a Friday; 2031-08-02 a Saturday.
        let at = |when: &str| when.parse::<jiff::Zoned>().unwrap();
        assert_eq!(
            outside_hours(&schedule, &at("2031-08-01T12:00:00-07:00[-07:00]")),
            None
        );
        assert_eq!(
            outside_hours(&schedule, &at("2031-08-01T19:00:00-07:00[-07:00]")).as_deref(),
            Some("outside review hours (10:00–18:00)")
        );
        assert_eq!(
            outside_hours(&schedule, &at("2031-08-02T12:00:00-07:00[-07:00]")).as_deref(),
            Some("outside review days (mon, tue, wed, thu, fri)")
        );
    }

    #[test]
    fn a_move_of_or_next_to_a_pr_that_does_not_wait_fails_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        save(state, &prs(&[2, 1])).unwrap();
        let rounds = [(1, "next-round"), (2, "next-round")];
        let e = move_pr(state, &pr(7), &Place::Top, &always(), || Ok(queue(&rounds)))
            .err()
            .unwrap();
        assert!(
            e.message.contains("#7 has no review waiting"),
            "{}",
            e.message
        );
        let e = move_pr(state, &pr(1), &Place::After(pr(7)), &always(), || {
            Ok(queue(&rounds))
        })
        .err()
        .unwrap();
        assert!(
            e.message.ends_with(
                "#7 has no review waiting to start, so example-org/repo#1 can't go after it"
            ),
            "{}",
            e.message
        );
        assert_eq!(read(state), prs(&[2, 1]));
    }

    #[test]
    fn forget_takes_prs_off_and_deletes_the_file_once_empty() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        forget(state, &names(&["a#1"])).unwrap();
        assert!(!state.join(FILE).exists());
        save(state, &names(&["a#1", "a#2"])).unwrap();
        forget(state, &names(&["a#1"])).unwrap();
        assert_eq!(read(state), names(&["a#2"]));
        forget(state, &names(&["a#2"])).unwrap();
        assert!(!state.join(FILE).exists());
    }

    #[test]
    fn a_file_without_a_list_reads_as_no_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "not json").unwrap();
        assert!(read(dir.path()).is_empty());
    }
}
