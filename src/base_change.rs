//! A queued review's base, refreshed from GitHub just before the review fetches it.
//!
//! A work item keeps the base branch (base_ref) it was queued with, and a PR in a stack that whooper
//! request queued also keeps its parent PR's head (base_sha), which the review fetches as its base so
//! the diff holds only the PR's own changes. When the parent merges and GitHub deletes its branch,
//! GitHub moves the child PR onto the branch the parent merged into, usually the trunk, and a fetch of
//! the old branch would fail. refresh points the item at the base GitHub has now, from the round's look
//! at the PR right before its review starts (crate::sync::look), or the review's own look after its
//! fetch failed. The item keeps what changed as base_change, which the review's prompt and page show.
//!
//! The parent's head the item keeps is the one it had when the item was queued. A parent that got
//! commits since, as when a stack is restacked, leaves it behind: refresh then points the item at the
//! parent's head GitHub has now, so the diff from the merge base still holds only the PR's own changes.

use serde_json::{Value, json};

use crate::fsx::{Object, str_of};

/// The work item's field that says how refresh changed its base: {from, to, parent, merged, base_sha,
/// note}, parent and merged as owner/repo#123 or null, and parent_moved, true when the base is the
/// same branch and only its parent PR's head moved, with pinned, the parent's head before it moved,
/// which the review diffs from instead when the PR's head doesn't have the new one yet, setting
/// base_sha to it and kept_pin.
pub const FIELD: &str = "base_change";

/// A PR GitHub merged from the branch a review was queued against: its number, its last head, and the
/// branch it merged into.
#[derive(Clone)]
pub struct Merged {
    pub pr: i64,
    pub head: String,
    pub into: String,
}

/// A PR's base as GitHub has it now: its base branch and that branch's commit, the repo's trunk, the
/// open PR whose head branch the base is (its parent in a stack) with that PR's head, and the newest PR
/// merged from the branch the review was queued against.
///
/// base_oid is GitHub's baseRefOid, a snapshot GitHub takes when the PR's own head moves, so it can lag
/// the base branch; parent_head is the parent PR's head as GitHub has it now.
#[derive(Clone)]
pub struct BaseNow {
    pub base_ref: String,
    pub base_oid: Option<String>,
    pub trunk: Option<String>,
    pub parent: Option<i64>,
    pub parent_head: Option<String>,
    pub merged: Option<Merged>,
}

fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Points item at its base as GitHub has it now and returns the note the review shows when the base
/// branch changed since the item was queued, such as "Base changed since queued: #4510 merged, now
/// based on master".
///
/// The review then fetches a base other than the trunk by commit, base_sha, so a branch GitHub deletes
/// between this look and the fetch does not break the fetch. At an unchanged base, base_sha is the
/// parent PR's head now, else the base branch's commit; an item that already has a base_sha keeps it
/// unless its parent's head moved since, which refresh notes, such as "Parent #11 moved since queued:
/// now at abc1234". After the base changed, base_sha is the last head of the PR merged from the
/// old base into the new one, when GitHub merged one, since GitHub squash-merges leave that PR's
/// changes in the new base under other commits: in a stack main ← #1 ← #2, once #1 is squash-merged,
/// the merge base of #2 with main is older than #1's changes, while the merge base with #1's last head
/// leaves only #2's. Else it is the new parent's head, or the new base's commit. A PR in a stack gets its new parent in the
/// stack's list, and the merged PR is marked merged there.
pub fn refresh(item: &mut Object, now: &BaseNow) -> Option<String> {
    let old = str_of(item, "base_ref").unwrap_or_default().to_string();
    if now.base_ref.is_empty() {
        return None;
    }
    let repo = str_of(item, "repo").unwrap_or_default().to_string();
    let name = |n: i64| format!("{repo}#{n}");
    if now.base_ref == old {
        if now.trunk.as_deref() == Some(old.as_str()) {
            return None;
        }
        let parent = now
            .parent
            .zip(now.parent_head.as_deref().filter(|h| is_sha(h)));
        let Some(pinned) = str_of(item, "base_sha")
            .filter(|s| is_sha(s))
            .map(String::from)
        else {
            if let Some(sha) = parent
                .map(|(_, h)| h)
                .or(now.base_oid.as_deref().filter(|o| is_sha(o)))
            {
                item.insert("base_sha".into(), json!(sha));
            }
            return None;
        };
        let (n, head) = parent.filter(|(_, h)| *h != pinned)?;
        let note = format!("Parent #{n} moved since queued: now at {}", &head[..7]);
        // A base change an earlier refresh noted still says where the base came from.
        let from = item
            .get(FIELD)
            .and_then(|c| c.get("from"))
            .and_then(Value::as_str)
            .unwrap_or(&old)
            .to_string();
        item.insert("base_sha".into(), json!(head));
        item.insert(
            FIELD.into(),
            json!({"from": from, "to": old, "parent": name(n), "merged": null, "base_sha": head,
                   "parent_moved": true, "pinned": pinned, "note": note}),
        );
        return Some(note);
    }
    let me = format!("{repo}#{}", item["pr"]);
    let merged = now
        .merged
        .as_ref()
        .filter(|m| m.into == now.base_ref && is_sha(&m.head));
    let base_sha = merged.map(|m| m.head.clone()).or_else(|| {
        now.parent
            .and(now.parent_head.clone())
            .or(now.base_oid.clone())
            .filter(|o| is_sha(o))
    });
    item.insert("base_ref".into(), json!(now.base_ref));
    match &base_sha {
        Some(sha) => item.insert("base_sha".into(), json!(sha)),
        None => item.remove("base_sha"),
    };
    if let Some(prs) = item
        .get_mut("stack")
        .and_then(|s| s.get_mut("prs"))
        .and_then(Value::as_array_mut)
    {
        for p in prs.iter_mut() {
            let this = format!("{}#{}", p["repo"].as_str().unwrap_or_default(), p["pr"]);
            if this == me {
                p["base_ref"] = json!(now.base_ref);
                p["parent"] = json!(now.parent.map(name));
            } else if merged.is_some_and(|m| this == name(m.pr)) {
                p["state"] = json!("merged");
            }
        }
    }
    let to = match now.parent {
        Some(n) => format!("#{n} ({})", now.base_ref),
        None => now.base_ref.clone(),
    };
    let note = match merged {
        Some(m) => format!(
            "Base changed since queued: #{} merged, now based on {to}",
            m.pr
        ),
        None => format!("Base changed since queued: was {old}, now based on {to}"),
    };
    item.insert(
        FIELD.into(),
        json!({"from": old, "to": now.base_ref, "parent": now.parent.map(name),
               "merged": merged.map(|m| name(m.pr)), "base_sha": base_sha, "note": note}),
    );
    Some(note)
}

/// The line a review's prompt gives for an item whose base refresh changed: what changed and what the
/// merge base is taken from; None for any other item.
pub fn prompt_line(item: &Object) -> Option<String> {
    let change = item.get(FIELD)?.as_object()?;
    let to = str_of(change, "to")?;
    let from = str_of(change, "from").unwrap_or_default();
    let merged = str_of(change, "merged");
    if change.get("parent_moved") == Some(&json!(true))
        && let (Some(parent), Some(sha)) = (str_of(change, "parent"), str_of(change, "base_sha"))
    {
        // The review kept the parent's head from when it was queued (review.rs), as the PR isn't
        // restacked on the parent's amended head yet.
        if change.get("kept_pin") == Some(&json!(true)) {
            return Some(format!(
                "\n- Its parent {parent} was amended or rebased after Whooper queued it, and this PR isn't restacked on it yet. The merge base above is taken from {parent}'s head when queued, {sha}: the diff holds only this PR's own changes. Review those; {parent}'s changes are its own review's."
            ));
        }
        return Some(format!(
            "\n- Its parent {parent} got new commits after Whooper queued it. The merge base above is taken from {parent}'s head now, {sha}: the diff holds only this PR's own changes. Review those; {parent}'s changes are its own review's."
        ));
    }
    let mut text = match merged {
        Some(m) => format!(
            "\n- Its base changed after Whooper queued it: its parent {m} merged into {to}, and GitHub now bases this PR on {to}."
        ),
        None => format!("\n- Its base changed after Whooper queued it: from {from} to {to}."),
    };
    if let Some(parent) = str_of(change, "parent") {
        text.push_str(&format!(
            " {to} is the head branch of {parent}, its parent now."
        ));
    }
    match (merged, str_of(change, "base_sha")) {
        (Some(m), Some(sha)) => text.push_str(&format!(
            " The merge base above is taken from {m}'s last head, {sha}: the diff holds only this PR's own changes. Review those; {m}'s changes were its own review's."
        )),
        (None, Some(sha)) => text.push_str(&format!(
            " The merge base above is taken from {to} at {sha}, as GitHub had it when the review started."
        )),
        _ => {}
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn child() -> Object {
        json!({"repo": "o/r", "pr": 2, "head_sha": sha('c'), "base_ref": "one", "base_sha": sha('a'),
               "stack": {"position": 2, "size": 2, "prs": [
                   {"repo": "o/r", "pr": 1, "base_ref": "main", "head_ref": "one", "state": "open", "parent": null},
                   {"repo": "o/r", "pr": 2, "base_ref": "one", "head_ref": "two", "state": "open", "parent": "o/r#1"}]}})
        .as_object()
        .cloned()
        .unwrap()
    }

    fn now(base: &str, parent: Option<i64>, merged: Option<Merged>) -> BaseNow {
        BaseNow {
            base_ref: base.into(),
            base_oid: Some(sha('d')),
            trunk: Some("main".into()),
            parent,
            parent_head: None,
            merged,
        }
    }

    #[test]
    fn a_merged_parent_moves_the_base_to_the_trunk_and_diffs_from_the_parents_last_head() {
        let mut item = child();
        let merged = Merged {
            pr: 1,
            head: sha('b'),
            into: "main".into(),
        };
        let note = refresh(&mut item, &now("main", None, Some(merged)));
        assert_eq!(
            note.as_deref(),
            Some("Base changed since queued: #1 merged, now based on main")
        );
        assert_eq!(
            (&item["base_ref"], &item["base_sha"]),
            (&json!("main"), &json!(sha('b')))
        );
        let prs = &item["stack"]["prs"];
        assert_eq!(
            (&prs[0]["state"], &prs[1]["parent"]),
            (&json!("merged"), &Value::Null)
        );
        let line = prompt_line(&item).unwrap();
        assert!(line.contains("its parent o/r#1 merged into main"), "{line}");
        assert!(
            line.contains(&format!("o/r#1's last head, {}", sha('b'))),
            "{line}"
        );
    }

    #[test]
    fn a_base_moved_to_another_pr_diffs_from_that_prs_head() {
        let mut item = child();
        let note = refresh(&mut item, &now("zero", Some(7), None));
        assert_eq!(
            note.as_deref(),
            Some("Base changed since queued: was one, now based on #7 (zero)")
        );
        assert_eq!(
            (&item["base_ref"], &item["base_sha"]),
            (&json!("zero"), &json!(sha('d')))
        );
        assert_eq!(item["stack"]["prs"][1]["parent"], json!("o/r#7"));
    }

    #[test]
    fn an_unchanged_base_keeps_its_commit_and_pins_one_it_lacks_off_the_trunk() {
        let mut item = child();
        assert_eq!(refresh(&mut item, &now("one", Some(1), None)), None);
        assert_eq!(item["base_sha"], json!(sha('a')));
        item.remove("base_sha");
        refresh(&mut item, &now("one", Some(1), None));
        assert_eq!(item["base_sha"], json!(sha('d')));
        let mut on_trunk = child();
        on_trunk.insert("base_ref".into(), json!("main"));
        on_trunk.remove("base_sha");
        refresh(&mut on_trunk, &now("main", None, None));
        assert!(!on_trunk.contains_key("base_sha"));
        assert!(!on_trunk.contains_key(FIELD));
    }

    #[test]
    fn a_parent_that_moved_since_queued_moves_the_base_sha_to_its_head_now_and_notes_it() {
        let mut item = child();
        let mut look = now("one", Some(1), None);
        look.parent_head = Some(sha('b'));
        assert_eq!(
            refresh(&mut item, &look).as_deref(),
            Some("Parent #1 moved since queued: now at bbbbbbb")
        );
        assert_eq!(
            (&item["base_ref"], &item["base_sha"]),
            (&json!("one"), &json!(sha('b')))
        );
        assert_eq!(item[FIELD]["parent"], json!("o/r#1"));
        let line = prompt_line(&item).unwrap();
        assert!(
            line.contains(&format!("o/r#1's head now, {}", sha('b'))),
            "{line}"
        );
        // Unchanged since: nothing to say.
        assert_eq!(refresh(&mut item, &look), None);
        // An item without a base_sha takes the parent's head over GitHub's snapshot of the base.
        item.remove("base_sha");
        item.remove(FIELD);
        look.parent_head = Some(sha('e'));
        assert_eq!(refresh(&mut item, &look), None);
        assert_eq!(item["base_sha"], json!(sha('e')));
        assert!(!item.contains_key(FIELD));
    }
}
