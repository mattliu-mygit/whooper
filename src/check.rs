//! whooper check, the page's Check now: a whole round now, whatever the [schedule] hours and a pause. It
//! asks whooper run for the round (crate::round::CHECK_NOW), so the round is whooper run's, as a
//! scheduled one is, and Stop and Restart treat it the same. It then follows the round's round.json as
//! the round syncs, fetches, polls, and starts reviews, saying each step on its error output, and once
//! the round started the reviews that may start now, prints what it started, without waiting for them to
//! end. While a round already runs it starts none and follows that one instead.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::fsx::{self, Result, plural};
use crate::{lock, round};

/// How long whooper check waits, while no round runs, for whooper run to start the round it asked for.
/// whooper run looks every 200 ms, but an ask's teardown script can hold it a few seconds.
const TAKE_WAIT: Duration = Duration::from_secs(10);

/// How often whooper check reads round.json.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// What the round that runs is doing now: None while no round runs, Some(None) while its round.json
/// can't be read yet, as just after it took round.lock.
fn running(state: &Path) -> Option<Option<Value>> {
    round::round_runs(state).then(|| {
        fsx::read_json(&state.join("round.lock").join("round.json")).filter(Value::is_object)
    })
}

/// The last whole round that ended, from last-round.json.
fn last_round(state: &Path) -> Option<Value> {
    fsx::read_json(&state.join("last-round.json")).filter(Value::is_object)
}

/// The words the page and whooper check say for a round's step.
fn step_words(step: &str) -> &'static str {
    match step {
        "sync" => "Checking GitHub…",
        "fetch" => "Fetching requests…",
        "poll" => "Reading Slack…",
        _ => "Starting reviews…",
    }
}

/// whooper check.
pub fn check(state: &Path) -> Result<()> {
    let asked = jiff::Timestamp::now().as_second();
    let already = running(state).is_some();
    if !already {
        if lock::holder(&state.join("run.lock"), "whooper-run").is_none() {
            crate::fail!(
                "whooper-check: whooper run is not running, so no round starts; Start in Prompting Time, or bin/whooper run, starts it"
            );
        }
        fsx::write_file(&state.join(round::CHECK_NOW), &format!("{asked}\n"), false)?;
    }
    let mut deadline = Instant::now() + TAKE_WAIT;
    // The round whooper check follows, as round.json last said it.
    let mut followed: Option<Value> = None;
    let mut said = String::new();
    loop {
        match running(state) {
            Some(Some(record))
                // Without the ask, a round of the reviews the user queued, which would not sync or
                // poll, is waited out; whooper run takes the ask once it ends.
                if followed.is_some() || already || record["user"] != true =>
            {
                let _ = std::fs::remove_file(state.join(round::CHECK_NOW));
                let step = record["step"].as_str().unwrap_or("reviews").to_string();
                if step != said {
                    eprintln!("{}", step_words(&step));
                    said = step.clone();
                }
                if step == "reviews" {
                    return finish(state, &record, already);
                }
                followed = Some(record);
            }
            Some(_) => deadline = Instant::now() + TAKE_WAIT,
            None => {
                if let Some(record) = &followed {
                    // The round ended: last-round.json says how, once it is this round's.
                    let last = last_round(state)
                        .filter(|l| l["started_at"] == record["started_at"])
                        .unwrap_or_else(|| record.clone());
                    return finish(state, &last, already);
                }
                // A round that started and ended between two looks.
                if let Some(last) = last_round(state)
                    .filter(|l| !already && l["started_at"].as_i64() >= Some(asked))
                {
                    return finish(state, &last, already);
                }
                if already {
                    crate::fail!(
                        "whooper-check: the round that ran ended as whooper check looked at it; Check now again checks now"
                    );
                }
                if Instant::now() > deadline {
                    let _ = std::fs::remove_file(state.join(round::CHECK_NOW));
                    crate::fail!(
                        "whooper-check: whooper run did not start the round within {} seconds; a whooper run from before whooper check does not look for its ask, so Restart in Prompting Time, or bin/whooper restart, updates it",
                        TAKE_WAIT.as_secs()
                    );
                }
            }
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Prints what the round started, from record, its round.json once it started the reviews that may
/// start now, or its last-round.json once it ended; fails, saying why, when the round failed or was
/// stopped before it started them.
fn finish(state: &Path, record: &Value, already: bool) -> Result<()> {
    match record["result"].as_str() {
        Some("poll_failed") => {
            let why = round_reason(state, &record["started_at"])
                .unwrap_or_else(|| "a poll step failed".into());
            crate::fail!("whooper-check: {why}; whooper run tries again next round");
        }
        Some("interrupted") if record["reviews"].as_array().is_none_or(Vec::is_empty) => {
            crate::fail!("whooper-check: the round was stopped before it started any review");
        }
        _ => {}
    }
    let words = Starts::of(record).words();
    if !already {
        println!("{}", capitalized(&words));
    } else if record["user"] == true {
        println!(
            "A round of the reviews you queued was already running, so nothing was checked: {words}"
        );
    } else {
        println!("A round was already running: {words}");
    }
    Ok(())
}

/// Why the round that started at started ended, as rounds.jsonl gives it.
fn round_reason(state: &Path, started: &Value) -> Option<String> {
    fsx::read_text(&state.join("rounds.jsonl"))?
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|r| r["started_at"] == *started)
        .and_then(|r| r["reason"].as_str().map(str::to_string))
}

fn capitalized(words: &str) -> String {
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// How the reviews a round selected started, from its round.json or last-round.json.
#[derive(Debug, Default, PartialEq)]
struct Starts {
    /// Running now, or already ended.
    started: usize,
    /// In the round's queue, for a free slot.
    waiting: usize,
    /// Off the queue until their PR had no activity for [sync] settle_minutes (src/settle.rs).
    settling: usize,
    /// Merged or closed on GitHub, so nothing to review.
    not_started: usize,
    /// Held for the next round by a cause that stops every review.
    next_round: usize,
}

impl Starts {
    fn of(record: &Value) -> Starts {
        let count = |key: &str| record[key].as_array().map_or(0, Vec::len);
        let outcomes = |wanted: &[&str]| {
            record["reviews"].as_array().map_or(0, |reviews| {
                reviews
                    .iter()
                    .filter(|r| wanted.iter().any(|w| r["outcome"] == *w))
                    .count()
            })
        };
        Starts {
            started: count("reviewing") + outcomes(&["reviewed", "failed", "interrupted"]),
            waiting: count("queued"),
            settling: count("settling"),
            not_started: outcomes(&["not_reviewed"]),
            next_round: outcomes(&["waiting"]),
        }
    }

    /// Such as "2 reviews started, 1 queued until its PR settles", or "nothing new to review".
    fn words(&self) -> String {
        let mut parts = vec![];
        if self.started > 0 {
            parts.push(format!(
                "{} started",
                plural(self.started, "review", "reviews")
            ));
        }
        if self.waiting > 0 {
            parts.push(format!(
                "{} for a free slot",
                plural(self.waiting, "waits", "wait")
            ));
        }
        if self.settling > 0 {
            parts.push(if self.settling == 1 {
                "1 queued until its PR settles".to_string()
            } else {
                format!("{} queued until their PRs settle", self.settling)
            });
        }
        if self.not_started > 0 {
            parts.push(format!(
                "{} not started: merged or closed on GitHub",
                self.not_started
            ));
        }
        if self.next_round > 0 {
            parts.push(format!(
                "{} for the next round",
                plural(self.next_round, "waits", "wait")
            ));
        }
        if parts.is_empty() {
            return "nothing new to review".into();
        }
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn says_how_the_selected_reviews_started() {
        let record = json!({"reviewing": ["a#1", "a#2"], "queued": [], "settling": ["a#3"],
                            "reviews": [{"pr": "a#4", "outcome": "not_reviewed"}]});
        assert_eq!(
            Starts::of(&record).words(),
            "2 reviews started, 1 queued until its PR settles, 1 not started: merged or closed on GitHub"
        );
        // last-round.json, after the round ended: every review is in reviews.
        let ended = json!({"reviews": [{"pr": "a#1", "outcome": "reviewed"}, {"pr": "a#2", "outcome": "waiting"},
                                       {"pr": "a#5", "outcome": "waiting"}], "settling": ["a#3", "a#4"]});
        assert_eq!(
            Starts::of(&ended).words(),
            "1 review started, 2 queued until their PRs settle, 2 wait for the next round"
        );
        assert_eq!(
            Starts::of(&json!({"reviewing": ["a#1"], "queued": ["a#2"]})).words(),
            "1 review started, 1 waits for a free slot"
        );
        assert_eq!(Starts::of(&json!({})).words(), "nothing new to review");
    }
}
