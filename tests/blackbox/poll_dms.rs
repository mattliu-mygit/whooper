//! Black-box tests of the poll's DMs: one Slack search finds the DMs and group DMs that link
//! something, a DM from a person counts without a mention, a stack link queues each PR of the stack, and
//! a linked Slack message is read for its PR links.

use std::fs;
use std::path::Path;

use crate::common::*;
use crate::runs::fake_github_and_slack;
use serde_json::{Value, json};

const ME: &str = "U0000000000";

fn ts_ago(seconds: i64) -> String {
    format!("{}.000100", jiff::Timestamp::now().as_second() - seconds)
}

/// Has the fake search find rows: (channel, channel name, ts, the match's DATA).
fn search_finds(w: &Whooper, rows: &[(&str, &str, &str, Value)]) {
    let sql: String = rows
        .iter()
        .map(|(channel, name, ts, data)| {
            format!(
                "INSERT INTO SEARCH_MESSAGE (CHANNEL_ID, CHANNEL_NAME, TS, DATA) VALUES ('{channel}', '{name}', '{ts}', '{}');\n",
                data.to_string().replace('\'', "''")
            )
        })
        .collect();
    fs::write(w.fakes.join("search.sql"), sql).unwrap();
}

fn dm(user: &str, text: &str) -> Value {
    json!({"type": "im", "user": user, "username": "alex", "text": text})
}

fn items_of(w: &Whooper) -> Vec<i64> {
    let path = w.ok(&["poll"]);
    read_json(Path::new(path.trim()))["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["pr"].as_i64().unwrap())
        .collect()
}

fn prompt_of(w: &Whooper) -> String {
    let prompt = fs::read_dir(w.state.join("poll"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".prompt.md"))
        .unwrap();
    fs::read_to_string(prompt).unwrap()
}

fn calls(w: &Whooper) -> String {
    fs::read_to_string(w.fakes.join("slackdump-calls")).unwrap()
}

#[test]
fn a_dm_from_a_person_that_links_a_pr_is_an_ask_without_a_mention() {
    let w = Whooper::new();
    let ts = ts_ago(60);
    let url = "https://github.com/example-org/example-repo/pull/7";
    let answer = json!({"asks": [{"ts": ts, "pr_urls": [url], "reason": "Alex asked in a DM."}], "not_asks": []});
    fake_github_and_slack(&w, &[pr(7, &[], vec![])], json!([]), answer);
    search_finds(
        &w,
        &[(
            "D0000000001",
            "U1",
            &ts,
            dm("U1", &format!("can you look at <{url}>?")),
        )],
    );
    w.ok(&["fetch"]);
    let path = w.ok(&["poll"]);
    let items = read_json(Path::new(path.trim()));
    let item = &items["items"][0];
    assert_eq!(item["pr"], 7);
    assert_eq!(item["slack"]["tagged_user"], true);
    assert_eq!(
        item["slack"]["permalink"],
        format!(
            "https://example.slack.com/archives/D0000000001/p{}",
            ts.replace('.', "")
        )
    );
    let prompt = prompt_of(&w);
    assert!(prompt.contains("\"dm\": true"), "{prompt}");
    let search = calls(&w)
        .lines()
        .find(|l| l.starts_with("search"))
        .unwrap()
        .to_string();
    assert!(
        search.starts_with("search messages -workspace example -no-channel-users -o "),
        "{search}"
    );
    assert!(search.contains(" is:dm has:link after:20"), "{search}");
}

#[test]
fn bots_the_users_own_posts_older_dms_and_channels_never_reach_the_agent() {
    let w = Whooper::new();
    let pr_text = "https://github.com/example-org/example-repo/pull/7";
    fake_github_and_slack(
        &w,
        &[pr(7, &[], vec![])],
        json!([]),
        json!({"asks": [], "not_asks": []}),
    );
    let (bot, own, old, channel) = (ts_ago(60), ts_ago(50), ts_ago(3 * 86400), ts_ago(40));
    search_finds(
        &w,
        &[
            // A notifier bot's DM: Slack's search gives a bot's post no user.
            (
                "D0000000002",
                "U2",
                &bot,
                json!({"type": "im", "user": "", "username": "notifier",
                       "text": format!("Alex approved your PR <{pr_text}>")}),
            ),
            ("D0000000001", "U1", &own, dm(ME, pr_text)),
            ("D0000000001", "U1", &old, dm("U1", pr_text)),
            ("C0000000009", "general", &channel, dm("U1", pr_text)),
        ],
    );
    w.ok(&["fetch"]);
    assert!(items_of(&w).is_empty());
    let prompt = prompt_of(&w);
    for ts in [&bot, &own, &old, &channel] {
        assert!(!prompt.contains(ts.as_str()), "{ts}: {prompt}");
    }
}

#[test]
fn a_stack_link_queues_each_pr_of_the_stack() {
    let w = Whooper::new();
    let ts = ts_ago(60);
    let stack = "https://github.com/example-org/example-repo/stack/5";
    let answer = json!({"asks": [{"ts": ts, "pr_urls": [stack], "reason": "Alex asked for the stack."}], "not_asks": []});
    fake_github_and_slack(
        &w,
        &[pr(7, &[], vec![]), pr(8, &[], vec![])],
        json!([]),
        answer,
    );
    search_finds(
        &w,
        &[(
            "D0000000001",
            "U1",
            &ts,
            dm("U1", &format!("stack here: {stack}")),
        )],
    );
    fs::write(
        w.fakes.join("stack.json"),
        json!({"pull_requests": [{"number": 7}, {"number": 8}]}).to_string(),
    )
    .unwrap();
    w.fake("gh", &format!("case \"$*\" in\n  \"api repos/example-org/example-repo/stacks/5\") cat \"${{0%/*}}/stack.json\" ;;\n  \"search prs \"*) ;;\n{GH_PULL_REQUESTS}  *) exit 1 ;;\nesac"));
    w.ok(&["fetch"]);
    let mut found = items_of(&w);
    found.sort();
    assert_eq!(found, [7, 8]);
}

#[test]
fn a_linked_slack_message_in_the_workspace_is_read_for_its_prs() {
    let w = Whooper::new();
    let ts = ts_ago(60);
    let linked = "1900000000.000200";
    let link = format!(
        "https://example.slack.com/archives/C0000000002/p{}",
        linked.replace('.', "")
    );
    let answer = json!({"asks": [{"ts": ts, "pr_urls": [], "reason": "Alex asked for another look."}], "not_asks": []});
    fake_github_and_slack(&w, &[pr(9, &[], vec![])], json!([]), answer);
    search_finds(
        &w,
        &[(
            "D0000000001",
            "U1",
            &ts,
            dm("U1", &format!("can you take another look here: <{link}>")),
        )],
    );
    fs::write(
        w.fakes.join("dump-C0000000002.json"),
        json!({"messages": [{"ts": linked, "user": "U3",
            "text": "PTAL https://github.com/example-org/example-repo/pull/9 and http://github.com/other-org/r/pull/1"}]})
        .to_string(),
    )
    .unwrap();
    w.ok(&["fetch"]);
    assert_eq!(items_of(&w), [9]);
    let read = calls(&w)
        .lines()
        .find(|l| l.ends_with(" C0000000002"))
        .unwrap()
        .to_string();
    assert!(
        read.contains("-time-from 2030-03-17T17:46:39 -time-to 2030-03-17T17:46:41"),
        "{read}"
    );
}

#[test]
fn a_linked_thread_reply_is_read_from_a_dump_of_its_thread() {
    // A dump of the channel for a span of time holds only the replies sent within it, so a reply days
    // after its thread's first post is read from a dump of the thread.
    let w = Whooper::new();
    let ts = ts_ago(60);
    let (thread, reply) = ("1900000000.000200", "1900400000.000300");
    let link = format!(
        "https://example.slack.com/archives/C0000000002/p{}?thread_ts={thread}&amp;cid=C0000000002",
        reply.replace('.', "")
    );
    let answer = json!({"asks": [{"ts": ts, "pr_urls": [], "reason": "Alex asked for another look."}], "not_asks": []});
    fake_github_and_slack(&w, &[pr(9, &[], vec![])], json!([]), answer);
    search_finds(
        &w,
        &[(
            "D0000000001",
            "U1",
            &ts,
            dm("U1", &format!("can you take another look here: <{link}>")),
        )],
    );
    fs::write(
        w.fakes.join(format!("dump-C0000000002-{thread}.json")),
        json!({"channel_id": "C0000000002", "thread_ts": thread, "messages": [
            {"ts": thread, "thread_ts": thread, "user": "U3", "text": "the first post"},
            {"ts": reply, "thread_ts": thread, "user": "U3",
             "text": "PTAL https://github.com/example-org/example-repo/pull/9"}]})
        .to_string(),
    )
    .unwrap();
    w.ok(&["fetch"]);
    assert_eq!(items_of(&w), [9]);
    let read = calls(&w)
        .lines()
        .find(|l| l.contains("C0000000002"))
        .unwrap()
        .to_string();
    assert!(read.ends_with(&format!(" C0000000002:{thread}")), "{read}");
    assert!(!read.contains("-time-"), "{read}");
}

#[test]
fn a_link_to_a_message_in_another_workspace_is_ignored() {
    let w = Whooper::new();
    let ts = ts_ago(60);
    fake_github_and_slack(&w, &[], json!([]), json!({"asks": [], "not_asks": []}));
    search_finds(
        &w,
        &[(
            "D0000000001",
            "U1",
            &ts,
            dm(
                "U1",
                "look here: https://other.slack.com/archives/C0000000002/p1900000000000200",
            ),
        )],
    );
    w.ok(&["fetch"]);
    assert!(items_of(&w).is_empty());
    assert!(!prompt_of(&w).contains(&ts));
    assert!(!calls(&w).contains("C0000000002"), "{}", calls(&w));
}

#[test]
fn a_failed_search_fails_the_poll_and_keeps_the_cursor() {
    let w = Whooper::new();
    fake_github_and_slack(&w, &[], json!([]), json!({"asks": [], "not_asks": []}));
    w.fake(
        "slackdump",
        &format!(
            "[ \"$1\" = search ] && {{ echo 'search: not_allowed_token_type' >&2; exit 1; }}\n{FAKE_SLACKDUMP}"
        ),
    );
    w.ok(&["fetch"]);
    fs::create_dir_all(w.state.join("poll")).unwrap();
    fs::write(w.state.join("poll/cursor"), "1900000000\n").unwrap();
    let out = w.run(&["poll"]);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("the slackdump search for DMs failed: search: not_allowed_token_type"),
        "{said}"
    );
    assert_eq!(
        fs::read_to_string(w.state.join("poll/cursor")).unwrap(),
        "1900000000\n"
    );
}

#[test]
fn a_dm_from_a_bot_user_never_reaches_the_agent_and_the_bot_list_is_read_once_a_day() {
    let w = Whooper::new();
    let pr_text = "https://github.com/example-org/example-repo/pull/7";
    fake_github_and_slack(
        &w,
        &[pr(7, &[], vec![])],
        json!([]),
        json!({"asks": [], "not_asks": []}),
    );
    // A notifier app posts as its own bot user: a plain user ID, no bot_id.
    let ts = ts_ago(60);
    search_finds(
        &w,
        &[(
            "D0000000003",
            "U0000000BOT",
            &ts,
            dm("U0000000BOT", &format!("Alex approved your PR <{pr_text}>")),
        )],
    );
    fs::write(
        w.fakes.join("users.json"),
        json!([{"id": "U0000000BOT", "name": "notifier", "is_bot": true, "deleted": false},
               {"id": "U1", "name": "alex", "is_bot": false, "deleted": false}])
        .to_string(),
    )
    .unwrap();
    w.ok(&["fetch"]);
    assert!(items_of(&w).is_empty());
    assert!(!prompt_of(&w).contains(&ts));
    // A second poll the same day reads the saved list.
    assert!(items_of(&w).is_empty());
    let lists = |w: &Whooper| {
        calls(w)
            .lines()
            .filter(|l| l.starts_with("list users"))
            .count()
    };
    assert_eq!(lists(&w), 1);
    let saved = read_json(&w.state.join("poll/bots.json"));
    assert_eq!(saved["ids"], json!(["U0000000BOT"]));
    // A day later the list is read again; when that fails, the old list serves.
    let mut old = saved.clone();
    old["read_at"] = json!(saved["read_at"].as_i64().unwrap() - 86400);
    fs::write(w.state.join("poll/bots.json"), old.to_string()).unwrap();
    w.fake(
        "slackdump",
        &format!(
            "[ \"$1\" = list ] && {{ echo \"$*\" >> \"${{0%/*}}/slackdump-calls\"; echo 'list: rate limited' >&2; exit 1; }}\n{FAKE_SLACKDUMP}"
        ),
    );
    let out = w.run(&["poll"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("so the bot list of"));
    assert_eq!(lists(&w), 2);
    // With no list to fall back on, the poll fails like a failed slackdump.
    fs::remove_file(w.state.join("poll/bots.json")).unwrap();
    let out = w.run(&["poll"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("slackdump list users failed: list: rate limited")
    );
}
