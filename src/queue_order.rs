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
//! waits each time a slot frees; the holds, the daily limit, the [schedule] hours, and which round
//! starts a review stay as they were, so a review that waits for the next round still starts after
//! the running round's.

use std::path::Path;

use serde_json::json;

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
    fsx::write_file(
        &state.join(FILE),
        &(fsx::pretty(&json!({ "prs": prs })) + "\n"),
        false,
    )?;
    Ok(())
}

/// Takes prs off the order, as once their reviews start. Reads without the lock first, so a round
/// whose user set no order writes nothing.
pub fn forget(state: &Path, prs: &[String]) -> Result<()> {
    if !read(state).iter().any(|p| prs.contains(p)) {
        return Ok(());
    }
    let _lock = fsx::folder_lock(state)?;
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
}

/// whooper queue move: puts pr at place among the reviews that wait to start, queued, the PRs whooper
/// status lists in queued, in order, which it reads under the state folder's lock, and saves them all
/// as the order. Fails when pr, or the PR it goes before, does not wait.
pub fn move_pr(
    state: &Path,
    pr: &str,
    place: &Place,
    queued: impl FnOnce() -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    std::fs::create_dir_all(state)?;
    let _lock = fsx::folder_lock(state)?;
    let mut prs = queued()?;
    let waits = |p: &str| prs.iter().any(|q| q == p);
    if !waits(pr) {
        fail!(
            "whooper queue move: {pr} has no review waiting to start; whooper status lists those under queued"
        );
    }
    if let Place::Before(other) = place
        && !waits(other)
    {
        fail!(
            "whooper queue move: {other} has no review waiting to start, so {pr} can't go before it"
        );
    }
    // Before itself leaves it where it is.
    if !matches!(place, Place::Before(other) if other == pr) {
        prs.retain(|p| p != pr);
        let at = match place {
            Place::Top => 0,
            Place::Bottom => prs.len(),
            Place::Before(other) => prs.iter().position(|p| p == other).unwrap_or(0),
        };
        prs.insert(at, pr.to_string());
    }
    save(state, &prs)?;
    Ok(prs)
}

/// What whooper queue move prints: with json, {"pr", "queued"}, queued being the order it saved; else
/// a line, "moved owner/repo#12 to the top of the queue".
pub fn moved_text(pr: &str, place: &Place, saved: &[String], json: bool) -> String {
    if json {
        return fsx::pretty(&json!({ "pr": pr, "queued": saved }));
    }
    match place {
        Place::Top => format!("moved {pr} to the top of the queue"),
        Place::Bottom => format!("moved {pr} to the bottom of the queue"),
        Place::Before(other) => format!("moved {pr} ahead of {other}"),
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

    #[test]
    fn a_move_saves_the_whole_queue_with_the_move_and_drops_what_left_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        save(state, &names(&["gone#9", "a#2"])).unwrap();
        let queued = || Ok(names(&["a#1", "a#2", "a#3", "a#4"]));
        let saved = move_pr(state, "a#4", &Place::Before("a#2".into()), queued).unwrap();
        assert_eq!(saved, names(&["a#1", "a#4", "a#2", "a#3"]));
        assert_eq!(read(state), saved);
        let queued = || Ok(saved.clone());
        move_pr(state, "a#3", &Place::Top, queued).unwrap();
        assert_eq!(read(state), names(&["a#3", "a#1", "a#4", "a#2"]));
        let queued = || Ok(read(state));
        move_pr(state, "a#3", &Place::Bottom, queued).unwrap();
        assert_eq!(read(state), names(&["a#1", "a#4", "a#2", "a#3"]));
    }

    #[test]
    fn a_move_of_or_before_a_pr_that_does_not_wait_fails_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        save(state, &names(&["a#2", "a#1"])).unwrap();
        let queued = || Ok(names(&["a#1", "a#2"]));
        let e = move_pr(state, "a#7", &Place::Top, queued).err().unwrap();
        assert!(
            e.message.contains("a#7 has no review waiting"),
            "{}",
            e.message
        );
        let e = move_pr(state, "a#1", &Place::Before("a#7".into()), queued)
            .err()
            .unwrap();
        assert!(
            e.message.contains("a#7 has no review waiting"),
            "{}",
            e.message
        );
        assert_eq!(read(state), names(&["a#2", "a#1"]));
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
