//! Finding the user's review work: the GitHub fetch (fetch), the Slack poll (poll), and the work items
//! they make (poll_items).
//!
//! The fetch writes <state>/poll/github.json, every open PR in the configured orgs whose review
//! requests name the user, as queries/pr.graphql returns it, and <state>/poll/recheck-prs.json, the
//! recheck list's PRs that search did not find, which select drops when merged or closed.
//!
//! The poll reads the ask channel with slackdump through the user's Slack web login, from
//! <state>/poll/cursor (the last 24 hours without one), and the DMs to the user with one slackdump
//! search, and the agent the config's [jobs] poll names judges which posts ask the user for a review.
//! Its answer is checked against the posts; the PRs they link, the PRs of the stacks they link, and
//! those of the Slack messages they link are fetched, and the items go to
//! <state>/poll/<UTC start time>.json. The cursor moves to the poll's start only after the output is
//! written. Read-only toward GitHub and Slack.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use jiff::{Timestamp, tz::TimeZone};
use regex::Regex;
use serde_json::{Value, json};

use crate::config::{self, Whooper, table};
use crate::fail;
use crate::fsx::{self, Exit, Object, Result, str_of};
use crate::proc::{self, Ended};
use eevee_os::spawn::Spawn;

/// An untagged team ask leaves a PR to whoever else reviewed it in the last 8 hours.
const CLAIM_HOURS: i64 = 8;
/// The most PRs GitHub returns for one search, and the highest --limit gh takes.
const SEARCH_LIMIT: usize = 1000;
/// How long before its cursor a poll keeps the DMs Slack's search finds. Slack's search lists a message
/// a minute or two after it was sent, so a DM sent just before one poll's start can be missing from
/// that poll's search and older than the next poll's cursor; the next poll still finds it. A DM in the
/// overlap is judged by both polls, and the record of its PR's review keeps a second from starting.
const DM_OVERLAP: i64 = 600;
/// How many days poll/bots.json, the workspace's bot users, serves before a poll lists users again.
const BOTS_DAYS: i64 = 1;
/// The rows of slackdump search's database that dm_posts reads, DATA as JSON text.
const SEARCH_ROWS: &str = "SELECT CHANNEL_ID, CHANNEL_NAME, TS, CAST(DATA AS TEXT) AS DATA FROM SEARCH_MESSAGE ORDER BY TS";

fn is_ts(text: &str) -> bool {
    text.len() == 17
        && text.as_bytes()[10] == b'.'
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 10 || b.is_ascii_digit())
}

/// A message's text with the text of any message it shares.
fn text_of(m: &Value) -> String {
    let mut texts = vec![m["text"].as_str().unwrap_or("").to_string()];
    for a in m["attachments"].as_array().into_iter().flatten() {
        if let Some(t) = a["text"].as_str().filter(|t| !t.is_empty()) {
            texts.push(t.to_string());
        }
    }
    texts.join("\n")
}

/// The posts and thread replies of a channel slackdump dumped that are new since oldest, a Unix time:
/// posted or last edited at or after it. The dump starts a day before oldest, so replies and edits under
/// older posts come along. Each keeps its ts, the ts of the post it replies to (thread_ts), its sender,
/// whether a bot wrote it, its text with the text of any message it shares, and its reactions' names.
pub fn slack_posts(dump: &Value, oldest: i64) -> Vec<Value> {
    let new = |m: &Value| {
        let edited = m["edited"]["ts"].as_str().unwrap_or("");
        [m["ts"].as_str().unwrap_or(""), edited]
            .iter()
            .any(|t| is_ts(t) && t[..10].parse::<i64>().unwrap_or(0) >= oldest)
    };
    let post = |m: &Value, thread: Option<&str>| {
        let mut p = Object::new();
        p.insert("ts".into(), m["ts"].clone());
        if let Some(thread) = thread {
            p.insert("thread_ts".into(), json!(thread));
        }
        let user = m["user"].as_str().unwrap_or("");
        p.insert("user".into(), json!(user));
        let bot = m["bot_id"].as_str().is_some_and(|b| !b.is_empty())
            || m["subtype"] == "bot_message"
            || user == "USLACKBOT";
        p.insert("bot".into(), json!(bot));
        p.insert("text".into(), json!(text_of(m)));
        let reactions: Vec<Value> = m["reactions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["name"].clone())
            .collect();
        p.insert("reactions".into(), Value::Array(reactions));
        Value::Object(p)
    };
    let mut posts = vec![];
    for m in dump["messages"].as_array().into_iter().flatten() {
        let Some(ts) = m["ts"].as_str().filter(|t| is_ts(t)) else {
            continue;
        };
        if new(m) {
            posts.push(post(m, None));
        }
        for r in m["slackdump_thread_replies"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let rts = r["ts"].as_str().unwrap_or("");
            if rts != ts && is_ts(rts) && new(r) {
                posts.push(post(r, Some(ts)));
            }
        }
    }
    posts
}

/// The DMs and group DMs to user that Slack's search found, as rows of slackdump's SEARCH_MESSAGE table
/// (CHANNEL_ID, CHANNEL_NAME, TS, and DATA, the search match as JSON), each once, sent at or after
/// since. Each is a post as slack_posts gives one, with `dm` true and its `channel`, and no reactions,
/// which a search match lacks. Left out are posts in channels, the user's own, bots', and posts that
/// link nothing Links counts. A search match carries no bot_id or subtype (slackdump keeps only the
/// fields of slack-go's SearchMessage), and an app that posts as its own bot user, as notifier bots
/// do, gives it a plain user ID, so a post is a bot's when its user is in bots, the workspace's bot
/// users (bot_ids), or it has no user, as Slack's search gives a bot_message. A user not in bots is a
/// person.
pub fn dm_posts(
    rows: &[Value],
    since: i64,
    user: &str,
    bots: &HashSet<String>,
    links: &Links,
) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut posts = vec![];
    for row in rows {
        let (channel, ts) = (str_of_value(&row["CHANNEL_ID"]), str_of_value(&row["TS"]));
        let dm =
            channel.starts_with('D') || str_of_value(&row["CHANNEL_NAME"]).starts_with("mpdm-");
        let m: Value = serde_json::from_str(str_of_value(&row["DATA"])).unwrap_or(Value::Null);
        let poster = m["user"].as_str().unwrap_or("");
        let bot = poster.is_empty()
            || bots.contains(poster)
            || m["bot_id"].as_str().is_some_and(|b| !b.is_empty())
            || m["subtype"] == "bot_message"
            || poster == "USLACKBOT";
        if !dm
            || bot
            || poster == user
            || !is_ts(ts)
            || ts[..10].parse::<i64>().unwrap_or(0) < since
            || !seen.insert((channel, ts))
        {
            continue;
        }
        let text = text_of(&m);
        if !links.any(&text) {
            continue;
        }
        let mut p = Object::new();
        p.insert("ts".into(), json!(ts));
        // A reply's permalink names its thread.
        let thread = links
            .posts(m["permalink"].as_str().unwrap_or(""))
            .into_iter()
            .find_map(|l| l.thread);
        if let Some(thread) = thread.filter(|t| t != ts) {
            p.insert("thread_ts".into(), json!(thread));
        }
        p.insert("user".into(), json!(poster));
        p.insert("bot".into(), json!(false));
        p.insert("text".into(), json!(text));
        p.insert("reactions".into(), json!([]));
        p.insert("dm".into(), json!(true));
        p.insert("channel".into(), json!(channel));
        posts.push(Value::Object(p));
    }
    posts
}

fn str_of_value(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// The links in Slack text that may reach a gh or slackdump command. Slack text is untrusted, so only
/// these do: plain pull request URLs and GitHub stack URLs in one of orgs, each number at most 9
/// digits, and links to a message in the configured Slack workspace.
pub struct Links {
    pr: Regex,
    orgs: Vec<String>,
    post: Option<Regex>,
}

/// A Slack message a link names: its channel, its ts, and for a thread reply the ts of the thread's
/// first post.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlackLink {
    pub channel: String,
    pub ts: String,
    pub thread: Option<String>,
}

impl Links {
    /// workspace_url is [slack] workspace_url, such as https://example.slack.com; empty, no message
    /// link counts.
    pub fn new(orgs: &[String], workspace_url: &str) -> Links {
        let names: Vec<String> = orgs.iter().map(|o| regex::escape(o)).collect();
        let workspace = workspace_url.trim_end_matches('/');
        Links {
            pr: Regex::new(&format!(
                r"https?://(github\.com/(?:{})/[A-Za-z0-9._-]+/pull/([1-9][0-9]*))",
                names.join("|")
            ))
            .unwrap(),
            orgs: orgs.to_vec(),
            post: (!workspace.is_empty()).then(|| {
                Regex::new(&format!(
                    r"{}/archives/([A-Z0-9]{{1,20}})/p([0-9]{{10}})([0-9]{{6}})(?:\?[^\s|>]*?thread_ts=([0-9]{{10}}\.[0-9]{{6}}))?",
                    regex::escape(workspace)
                ))
                .unwrap()
            }),
        }
    }

    /// The pull request links in text, without their scheme.
    pub fn prs<'t>(&self, text: &'t str) -> Vec<&'t str> {
        self.pr
            .captures_iter(text)
            .filter(|c| c[2].len() <= 9)
            .map(|c| c.get(1).unwrap().as_str())
            .collect()
    }

    /// The GitHub stacks text links in orgs, as owner/repo and the stack's number.
    pub fn stacks(&self, text: &str) -> Vec<(String, i64)> {
        crate::request::parse_stack_links(text)
            .into_iter()
            .filter(|(repo, _)| {
                self.orgs
                    .iter()
                    .any(|o| repo.split('/').next() == Some(o.as_str()))
            })
            .collect()
    }

    /// The messages in the workspace that text links.
    pub fn posts(&self, text: &str) -> Vec<SlackLink> {
        let Some(post) = &self.post else {
            return vec![];
        };
        let mut found: Vec<SlackLink> = vec![];
        for c in post.captures_iter(text) {
            let link = SlackLink {
                channel: c[1].to_string(),
                ts: format!("{}.{}", &c[2], &c[3]),
                thread: c.get(4).map(|t| t.as_str().to_string()),
            };
            if !found.contains(&link) {
                found.push(link);
            }
        }
        found
    }

    /// Whether text links a pull request, a stack, or a message these count.
    pub fn any(&self, text: &str) -> bool {
        !self.prs(text).is_empty() || !self.stacks(text).is_empty() || !self.posts(text).is_empty()
    }
}

/// The review asks a poll run reported, and a note for each ask or URL it dropped. posts are the ask
/// channel's posts new since oldest and the DMs to the user (dm_posts), and answer the run's {asks,
/// not_asks}. Fails when the run left out a post, not the user's, that links a PR, a stack, or a
/// message (Links) and mentions the user or came in a DM. An ask keeps only the PR and stack URLs its
/// post links in orgs, and the messages it links in the workspace, which poll reads; whether the post
/// mentions the user and has :eyes: is read from the post, and a DM counts as mentioning the user.
pub fn read_asks(
    posts: &[Value],
    answer: &Value,
    oldest: i64,
    channel: &str,
    user: &str,
    slack_url: &str,
    links: &Links,
) -> std::result::Result<(Vec<Value>, Vec<String>), String> {
    let by_ts: HashMap<&str, &Value> = posts
        .iter()
        .map(|p| (p["ts"].as_str().unwrap_or(""), p))
        .collect();
    let mention = Regex::new(&format!(r"<@{}[|>]", regex::escape(user))).unwrap();
    let addressed =
        |p: &Value| p["dm"] == true || mention.is_match(p["text"].as_str().unwrap_or(""));
    let list = |key: &str| answer[key].as_array().cloned().unwrap_or_default();
    let answered: HashSet<String> = list("asks")
        .iter()
        .chain(list("not_asks").iter())
        .filter_map(|a| a["ts"].as_str().map(str::to_string))
        .collect();
    let missed: Vec<&str> = posts
        .iter()
        .filter(|p| {
            let ts = p["ts"].as_str().unwrap_or("");
            !answered.contains(ts)
                && addressed(p)
                && links.any(p["text"].as_str().unwrap_or(""))
                && p["user"].as_str() != Some(user)
        })
        .map(|p| p["ts"].as_str().unwrap_or(""))
        .collect();
    if !missed.is_empty() {
        return Err(format!(
            "the poll run left out posts that mention {user} or came in a DM and link a PR, a stack, or a message: {}",
            missed.join(", ")
        ));
    }
    // Each stack link written as https://github.com/<owner>/<repo>/stack/<n>, so http:// and /stacks/
    // compare equal.
    let stack_url = |(repo, n): &(String, i64)| format!("https://github.com/{repo}/stack/{n}");
    let (mut asks, mut problems) = (vec![], vec![]);
    for ask in list("asks") {
        let ts = ask["ts"].as_str().unwrap_or("");
        let Some(post) = by_ts.get(ts) else {
            problems.push(format!(
                "dropped ask '{ts}': not a post in the channel since {oldest} or a DM"
            ));
            continue;
        };
        let text = post["text"].as_str().unwrap_or("");
        let linked: HashSet<String> = links
            .prs(text)
            .into_iter()
            .map(|l| format!("https://{l}"))
            .chain(links.stacks(text).iter().map(stack_url))
            .collect();
        let wanted: Vec<String> = ask["pr_urls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|u| match links.stacks(u).first() {
                Some(stack) => stack_url(stack),
                None => u.to_string(),
            })
            .collect();
        let urls: Vec<&String> = wanted.iter().filter(|u| linked.contains(*u)).collect();
        for url in wanted.iter().filter(|u| !linked.contains(*u)) {
            problems.push(format!("dropped PR URL '{url}' from ask {ts}"));
        }
        let posts: Vec<Value> = links
            .posts(text)
            .into_iter()
            .map(|l| json!({"channel": l.channel, "ts": l.ts, "thread_ts": l.thread}))
            .collect();
        if urls.is_empty() && posts.is_empty() {
            problems.push(format!("dropped ask {ts}: no PR URL left"));
            continue;
        }
        let at = post["channel"].as_str().unwrap_or(channel);
        let mut permalink = format!("{slack_url}/archives/{at}/p{}", ts.replace('.', ""));
        if let Some(thread) = post["thread_ts"].as_str() {
            permalink.push_str(&format!("?thread_ts={thread}&cid={at}"));
        }
        let reactions = post["reactions"].as_array().cloned().unwrap_or_default();
        asks.push(json!({
            "ts": ts,
            "permalink": permalink,
            "tagged_user": addressed(post),
            "pr_urls": urls,
            "linked_posts": posts,
            "has_eyes": reactions.iter().any(|r| r == "eyes"),
            "reason": ask["reason"],
        }));
    }
    Ok((asks, problems))
}

/// A GraphQL connection's nodes. Fails when the query's page size cut some off.
pub fn nodes(connection: &Value) -> std::result::Result<Vec<Value>, String> {
    let list = connection["nodes"].as_array().cloned().unwrap_or_default();
    let total = connection["totalCount"].as_u64().unwrap_or(0) as usize;
    if total > list.len() {
        return Err(format!("{total} nodes exceed one page of {}", list.len()));
    }
    Ok(list)
}

/// The user's submitted reviews of pr, ordered by submission. A pending review is not submitted, and a
/// thread reply, which GitHub records as a COMMENTED review with no body and one comment that replies
/// to another, is no review.
pub fn user_reviews(pr: &Value, login: &str) -> std::result::Result<Vec<Value>, String> {
    let mut mine: Vec<Value> = nodes(&pr["reviews"])?
        .into_iter()
        .filter(|r| {
            let comments = &r["comments"];
            let reply = r["state"] == "COMMENTED"
                && r["body"].as_str().unwrap_or("").is_empty()
                && comments["totalCount"] == 1
                && !comments["nodes"][0]["replyTo"].is_null();
            r["author"]["login"] == login && r["state"] != "PENDING" && !reply
        })
        .collect();
    mine.sort_by(|a, b| {
        a["submittedAt"]
            .as_str()
            .unwrap_or("")
            .cmp(b["submittedAt"].as_str().unwrap_or(""))
    });
    Ok(mine)
}

/// Whether someone other than the PR's author and bot accounts submitted a review of pr at or after
/// since.
fn human_reviewed_since(pr: &Value, since: Timestamp) -> std::result::Result<bool, String> {
    let author = &pr["author"]["login"];
    Ok(nodes(&pr["reviews"])?.iter().any(|r| {
        r["state"] != "PENDING"
            && r["author"]["__typename"] != "Bot"
            && &r["author"]["login"] != author
            && r["submittedAt"]
                .as_str()
                .and_then(fsx::parse_time)
                .is_some_and(|t| t >= since)
    }))
}

fn work_item(pr: &Value, source: &str, reason: &Value, slack: Value, asked_at: i64) -> Value {
    json!({
        "kind": "first_review",
        "repo": pr["repository"]["nameWithOwner"],
        "pr": pr["number"],
        "head_sha": pr["headRefOid"],
        "base_ref": pr["baseRefName"],
        "source": source,
        "slack": slack,
        "reason": reason,
        crate::work::ASKED_AT: asked_at,
    })
}

/// A Slack message's ts, such as 1795638986.723779, in whole Unix seconds.
fn ts_seconds(ts: &Value) -> Option<i64> {
    ts.as_str()?.split('.').next()?.parse().ok()
}

/// Gives each GitHub review request in items the asked_at of the previous poll's item for its PR at
/// the same head, so a request's ask is the poll that first found it there. A Slack ask's is its post's.
pub fn carry_asked(items: &mut [Value], previous: &[Object]) {
    for item in items.iter_mut() {
        if item["source"] != "github_request" {
            continue;
        }
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        if let Some(earlier) = previous.iter().find(|p| {
            ["repo", "pr", "head_sha", "source"]
                .iter()
                .all(|k| p.get(*k) == item.get(*k))
        }) {
            crate::work::keep_earliest(item, earlier);
        }
    }
}

/// The review work in GitHub's review requests and the Slack asks, one item per PR. Whooper reviews a
/// PR the user has not reviewed yet: a request by name for a PR the user already reviewed, or an ask
/// about one, makes no item. github_prs come from the fetch's search, slack_prs are the PRs the asks
/// link, and now dates the window in which an untagged team ask leaves a PR to whoever else reviewed it.
/// When sources overlap, a tagged ask wins because it carries the post, then a request by name, then an
/// untagged ask.
pub fn poll_items(
    login: &str,
    github_prs: &[Value],
    asks: &[Value],
    slack_prs: &[Value],
    now: Timestamp,
) -> std::result::Result<Vec<Value>, String> {
    let mut found = vec![];
    for pr in github_prs {
        let requested = nodes(&pr["reviewRequests"])?
            .iter()
            .any(|r| r["requestedReviewer"]["login"] == login);
        if requested && user_reviews(pr, login)?.is_empty() {
            let reason =
                format!("A GitHub review request names {login}, who has not reviewed this PR.");
            found.push(work_item(
                pr,
                "github_request",
                &json!(reason),
                Value::Null,
                now.as_second(),
            ));
        }
    }
    let by_url: HashMap<&str, &Value> = slack_prs
        .iter()
        .map(|p| (p["url"].as_str().unwrap_or(""), p))
        .collect();
    let since = now - jiff::SignedDuration::from_hours(CLAIM_HOURS);
    for ask in asks {
        for url in ask["pr_urls"].as_array().into_iter().flatten() {
            let Some(pr) = by_url.get(url.as_str().unwrap_or("")) else {
                continue;
            };
            if pr["state"] != "OPEN" || pr["author"]["login"] == login {
                continue;
            }
            let tagged = ask["tagged_user"] == true;
            if !tagged && (ask["has_eyes"] == true || human_reviewed_since(pr, since)?) {
                continue;
            }
            if !user_reviews(pr, login)?.is_empty() {
                continue;
            }
            let slack = json!({"ts": ask["ts"], "tagged_user": ask["tagged_user"], "permalink": ask["permalink"]});
            let asked = ts_seconds(&ask["ts"]).unwrap_or(now.as_second());
            found.push(work_item(pr, "slack_ask", &ask["reason"], slack, asked));
        }
    }
    let rank = |item: &Value| match &item["slack"] {
        Value::Null => {
            if item["source"] == "github_request" {
                1
            } else {
                3
            }
        }
        slack => {
            if slack["tagged_user"] == true {
                0
            } else {
                2
            }
        }
    };
    found.sort_by_key(rank);
    let mut seen = HashSet::new();
    Ok(found
        .into_iter()
        .filter(|i| {
            seen.insert((
                i["repo"].to_string(),
                i["pr"].to_string(),
                i["kind"].to_string(),
            ))
        })
        .collect())
}

/// The pull requests at urls as queries/pr.graphql returns them; a URL that names no PR is left out.
/// Fails when a lookup does, with gh's words.
pub fn pull_requests<'a>(urls: impl IntoIterator<Item = &'a str>) -> Result<Vec<Value>> {
    let urls: Vec<&str> = urls.into_iter().collect();
    let mut prs = vec![];
    for found in crate::gh::pull_requests(&urls)? {
        match found {
            Ok(pr) => prs.extend(pr),
            Err(why) => return Err(Exit::new(1, why)),
        }
    }
    Ok(prs)
}

/// whooper fetch: writes poll/github.json and poll/recheck-prs.json.
pub fn fetch(whooper: &Whooper) -> Result<()> {
    let poll = whooper.state.join("poll");
    fs::create_dir_all(&poll)?;
    let mut urls = BTreeSet::new();
    for org in &whooper.orgs {
        let out = Command::new("gh")
            .args([
                "search",
                "prs",
                &format!("user-review-requested:{}", whooper.login),
                "--owner",
                org,
                "--state",
                "open",
                "--limit",
                &SEARCH_LIMIT.to_string(),
                "--json",
                "url",
                "--jq",
                ".[].url",
            ])
            .stderr(Stdio::inherit())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn_locked()
            .and_then(std::process::Child::wait_with_output)?;
        proc::check()?;
        if !out.status.success() {
            return Err(Exit::new(out.status.code().unwrap_or(1), ""));
        }
        let found: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        if found.len() >= SEARCH_LIMIT {
            eprintln!(
                "whooper-fetch: the search for PRs that request {}'s review in {org} found 1,000 PRs, the most GitHub returns for one search, so it may have left some out",
                whooper.login
            );
        }
        urls.extend(found.into_iter().filter(|u| !u.is_empty()));
    }
    let github = pull_requests(urls.iter().map(String::as_str))?;
    // The search lists open PRs only, so a listed PR it found is open, and only the others need a look.
    // A failed lookup fails nothing: the PR stays listed, and the next round looks again.
    let found: HashSet<&str> = github.iter().filter_map(|p| p["url"].as_str()).collect();
    let listed: BTreeSet<String> = fsx::entries(&whooper.state.join("rechecks"))
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fsx::read_object(p))
        .map(|i| {
            format!(
                "https://github.com/{}/pull/{}",
                str_of(&i, "repo").unwrap_or(""),
                i.get("pr").cloned().unwrap_or(Value::Null)
            )
        })
        .collect();
    let missed: Vec<&str> = listed
        .iter()
        .map(String::as_str)
        .filter(|u| !found.contains(u))
        .collect();
    let mut looked_up = vec![];
    for (url, pr) in missed.iter().zip(crate::gh::pull_requests(&missed)?) {
        match pr {
            Ok(pr) => looked_up.extend(pr),
            Err(_) => eprintln!(
                "whooper-fetch: could not look up {url} on the recheck list, so it stays listed"
            ),
        }
    }
    eevee_os::fs::write_atomic(
        &poll.join("github.json"),
        fsx::pretty(&json!(github)).as_bytes(),
        0o600,
    )?;
    eevee_os::fs::write_atomic(
        &poll.join("recheck-prs.json"),
        fsx::pretty(&json!(looked_up)).as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// The Unix time at, in UTC, as format writes it.
fn utc(at: i64, format: &str) -> Result<String> {
    Ok(Timestamp::from_second(at)?
        .to_zoned(TimeZone::UTC)
        .strftime(format)
        .to_string())
}

/// Runs a slackdump command, its output in work/log: Ok(Err) with the log's last 3 lines when it fails.
/// slackdump dump keeps its database in a slackdump-<n> folder of TMPDIR that it deletes only when it
/// ends on its own, and a TERM, which it does not catch, ends it at once, as a round's stop of the poll
/// does; so TMPDIR is the poll's work folder, which the poll deletes as it ends.
fn slackdump(
    command: &mut Command,
    work: &Path,
    log: &str,
) -> Result<std::result::Result<(), String>> {
    let log = work.join(log);
    let out = fs::File::create(&log)?;
    let ok = command
        .env("TMPDIR", work)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .status_locked()?
        .success();
    proc::check()?;
    if ok {
        return Ok(Ok(()));
    }
    let text = fsx::read_text(&log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    Ok(Err(lines[lines.len().saturating_sub(3)..].join("\n")))
}

/// The IDs of the workspace's bot users, from poll/bots.json ({"read_at": <Unix time>, "ids": [...]})
/// while it is less than BOTS_DAYS old, else from slackdump list users, which takes about 15 seconds
/// and rewrites the file. When that fails, an older file serves, with a line on the error output, and
/// without one the poll fails.
fn bot_ids(poll: &Path, workspace: &str, work: &Path, now: i64) -> Result<HashSet<String>> {
    let path = poll.join("bots.json");
    let saved = fsx::read_json(&path).unwrap_or(Value::Null);
    let ids = |v: &Value| -> HashSet<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i.as_str().map(str::to_string))
            .collect()
    };
    if saved["read_at"]
        .as_i64()
        .is_some_and(|t| now - t < BOTS_DAYS * 86400)
    {
        return Ok(ids(&saved["ids"]));
    }
    // list users writes users-<team ID>.json in the folder it runs in, whatever file it is given.
    let folder = work.join("users");
    fs::create_dir_all(&folder)?;
    let mut list = Command::new("slackdump");
    list.args([
        "list",
        "users",
        "-workspace",
        workspace,
        "-format",
        "JSON",
        "-q",
    ])
    .current_dir(&folder);
    let listed = match slackdump(&mut list, work, "users.log")? {
        Ok(()) => fsx::entries(&folder)
            .into_iter()
            .find(|p| fsx::name_of(p).starts_with("users-") && fsx::name_of(p).ends_with(".json"))
            .and_then(|p| fsx::read_json(&p))
            .filter(Value::is_array)
            .ok_or_else(|| "it wrote no users-<team ID>.json".to_string()),
        Err(said) => Err(said),
    };
    match listed {
        Ok(users) => {
            let bots: Vec<&Value> = users
                .as_array()
                .into_iter()
                .flatten()
                .filter(|u| u["is_bot"] == true)
                .map(|u| &u["id"])
                .collect();
            eevee_os::fs::write_atomic(
                &path,
                fsx::pretty(&json!({"read_at": now, "ids": bots})).as_bytes(),
                0o600,
            )?;
            Ok(ids(&json!(bots)))
        }
        Err(said) if saved["ids"].is_array() => {
            eprintln!(
                "whooper-poll: slackdump list users failed, so the bot list of {} serves: {said}",
                path.display()
            );
            Ok(ids(&saved["ids"]))
        }
        Err(said) => fail!("whooper-poll: slackdump list users failed: {said}"),
    }
}

/// The rows slackdump search wrote to found/slackdump.sqlite, read with sqlite3, which macOS has.
/// slackdump leaves the database in WAL mode, which `-readonly` cannot open once slackdump has closed
/// it, and an immutable open would miss rows still in its WAL, so sqlite3 opens it as a writer would:
/// the database is in the poll's own temporary folder.
fn search_rows(found: &Path) -> Result<Vec<Value>> {
    let db = found.join("slackdump.sqlite");
    let read = proc::run_captured(
        Command::new("sqlite3")
            .arg("-json")
            .arg(&db)
            .arg(SEARCH_ROWS),
        None,
    )?;
    proc::check()?;
    if read.code != Some(0) {
        fail!(
            "whooper-poll: sqlite3 could not read {}: {}",
            db.display(),
            read.err.trim()
        );
    }
    if read.out.trim().is_empty() {
        return Ok(vec![]);
    }
    match serde_json::from_str(&read.out) {
        Ok(Value::Array(rows)) => Ok(rows),
        _ => fail!(
            "whooper-poll: sqlite3 listed {} as no JSON rows",
            db.display()
        ),
    }
}

/// The text of the message link names, Ok(Err) with why when slackdump fails or the dump lacks it. A
/// thread reply comes from a dump of its thread (slackdump's <channel>:<thread ts>, written to
/// <channel>-<thread ts>.json), since a dump of the channel for a time span holds only the replies sent
/// within it; any other message from a dump of its channel that holds only the second it was posted.
fn linked_text(
    workspace: &str,
    work: &Path,
    link: &SlackLink,
) -> Result<std::result::Result<String, String>> {
    let name = format!("post-{}-{}", link.channel, link.ts);
    let out = work.join(&name);
    let mut dump = Command::new("slackdump");
    dump.args(["dump", "-workspace", workspace, "-files=false"]);
    let file = match &link.thread {
        Some(thread) => {
            dump.arg("-o")
                .arg(&out)
                .arg(format!("{}:{thread}", link.channel));
            format!("{}-{thread}.json", link.channel)
        }
        None => {
            let second: i64 = link.ts[..10].parse().unwrap_or(0);
            dump.args([
                "-time-from",
                &utc(second - 1, "%Y-%m-%dT%H:%M:%S")?,
                "-time-to",
                &utc(second + 1, "%Y-%m-%dT%H:%M:%S")?,
                "-o",
            ])
            .arg(&out)
            .arg(&link.channel);
            format!("{}.json", link.channel)
        }
    };
    if let Err(said) = slackdump(&mut dump, work, &format!("{name}.log"))? {
        return Ok(Err(format!("slackdump failed: {said}")));
    }
    let dump = fsx::read_json(&out.join(file)).unwrap_or(Value::Null);
    Ok(slack_posts(&dump, 0)
        .into_iter()
        .find(|p| p["ts"] == link.ts.as_str())
        .map(|p| p["text"].as_str().unwrap_or("").to_string())
        .ok_or_else(|| "the dump lacks it".to_string()))
}

/// Turns each ask's links into the PRs it asks for: its PR URLs, each PR of a stack it links, as whooper
/// request reads a stack link, and the PR and stack links of each message it links in the workspace,
/// one level deep, read with slackdump. An ask left with no PR is dropped with a note, as are a stack
/// GitHub has no record of and a message slackdump cannot read, so the cursor still moves past them.
fn resolve_asks(asks: &mut Vec<Value>, links: &Links, workspace: &str, work: &Path) -> Result<()> {
    let mut stacks: HashMap<(String, i64), Vec<String>> = HashMap::new();
    let mut read: HashMap<SlackLink, String> = HashMap::new();
    for ask in asks.iter_mut() {
        let mut texts: Vec<String> = ask["pr_urls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect();
        for l in ask["linked_posts"].as_array().cloned().unwrap_or_default() {
            let link = SlackLink {
                channel: l["channel"].as_str().unwrap_or("").to_string(),
                ts: l["ts"].as_str().unwrap_or("").to_string(),
                thread: l["thread_ts"].as_str().map(str::to_string),
            };
            if !read.contains_key(&link) {
                let text = linked_text(workspace, work, &link)?.unwrap_or_else(|why| {
                    eprintln!(
                        "whooper-poll: could not read the message {} {} that ask {} links: {why}",
                        link.channel, link.ts, ask["ts"]
                    );
                    String::new()
                });
                read.insert(link.clone(), text);
            }
            texts.push(read[&link].clone());
        }
        let mut urls: Vec<String> = vec![];
        for text in &texts {
            urls.extend(links.prs(text).into_iter().map(|l| format!("https://{l}")));
            for stack in links.stacks(text) {
                if !stacks.contains_key(&stack) {
                    let prs = match crate::request::read_github_stack(&stack.0, stack.1)? {
                        Ok(refs) => refs
                            .iter()
                            .map(|r| format!("https://github.com/{}/pull/{}", r.repo, r.pr))
                            .collect(),
                        Err(note) => {
                            eprintln!("whooper-poll: {note}");
                            vec![]
                        }
                    };
                    stacks.insert(stack.clone(), prs);
                }
                urls.extend(stacks[&stack].iter().cloned());
            }
        }
        let mut seen = HashSet::new();
        urls.retain(|u| seen.insert(u.clone()));
        if urls.is_empty() {
            eprintln!("whooper-poll: dropped ask {}: no PR URL left", ask["ts"]);
        }
        ask["pr_urls"] = json!(urls);
    }
    asks.retain(|a| a["pr_urls"].as_array().is_some_and(|u| !u.is_empty()));
    Ok(())
}

fn load(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path)
        .map_err(|e| Exit::new(1, format!("whooper: cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| Exit::new(1, format!("whooper: {} is not JSON: {e}", path.display())))
}

/// whooper poll: lists the user's review work in poll/<UTC start time>.json and prints its path. A
/// config without [slack] reads no Slack: the work is the GitHub review requests whooper fetch saved.
pub fn poll(whooper: &Whooper) -> Result<()> {
    let poll = whooper.state.join("poll");
    fs::create_dir_all(&poll)?;
    let now = Timestamp::now();
    let started = now.as_second();
    let stamp = now
        .to_zoned(TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let slack = !table(&whooper.values, "slack").is_empty();
    let (asks, slack_prs) = if slack {
        let asks = slack_asks(whooper, &poll, &stamp, started)?;
        let urls: BTreeSet<String> = asks
            .iter()
            .flat_map(|a| a["pr_urls"].as_array().cloned().unwrap_or_default())
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect();
        (asks, pull_requests(urls.iter().map(String::as_str))?)
    } else {
        (vec![], vec![])
    };
    let github = load(&poll.join("github.json"))?;
    let mut items = poll_items(
        &whooper.login,
        github.as_array().map(Vec::as_slice).unwrap_or(&[]),
        &asks,
        &slack_prs,
        now,
    )
    .map_err(|e| Exit::new(1, format!("whooper: {e}")))?;
    let previous = crate::select::newest_poll(&poll)
        .and_then(|p| crate::select::poll_output(&p))
        .unwrap_or_default();
    carry_asked(&mut items, &previous);
    let out = poll.join(format!("{stamp}.json"));
    eevee_os::fs::write_atomic(
        &out,
        fsx::pretty(&json!({"items": items})).as_bytes(),
        0o600,
    )?;
    if slack {
        fs::write(poll.join("cursor"), format!("{started}\n"))?;
    }
    println!("{}", out.display());
    Ok(())
}

/// The review asks in the Slack ask channel and the user's DMs since poll/cursor, as the poll's agent
/// picks them from slackdump's posts; its prompt, answer, and transcript stay in poll as its record.
fn slack_asks(whooper: &Whooper, poll: &Path, stamp: &str, started: i64) -> Result<Vec<Value>> {
    let oldest = match fsx::read_text(&poll.join("cursor")) {
        Some(text) => match text.trim().parse::<i64>() {
            Ok(n) => n,
            Err(_) => fail!(
                "whooper-poll: {} holds no Unix time",
                poll.join("cursor").display()
            ),
        },
        None => started - 86400,
    };
    let work = tempfile::tempdir()?;
    let channel = whooper.get("slack", "ask_channel")?;
    let user = whooper.get("slack", "user_id")?;
    let workspace = whooper.get("slack", "slackdump_workspace")?;
    let slack_url = table(&whooper.values, "slack")
        .get("workspace_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let links = Links::new(&whooper.orgs, &slack_url);
    // slackdump reads from a day before the cursor, so the replies and edits that came since under older
    // posts come along. It takes its start time in UTC.
    let mut dump = Command::new("slackdump");
    dump.args([
        "dump",
        "-workspace",
        &workspace,
        "-files=false",
        "-time-from",
        &utc(oldest - 86400, "%Y-%m-%dT%H:%M:%S")?,
        "-o",
    ])
    .arg(work.path().join("slack"))
    .arg(&channel);
    if let Err(said) = slackdump(&mut dump, work.path(), "slackdump.log")? {
        fail!("whooper-poll: slackdump failed: {said}");
    }
    let mut posts = slack_posts(
        &load(&work.path().join("slack").join(format!("{channel}.json")))?,
        oldest,
    );
    // One search finds the DMs and group DMs that link something, rather than a dump of each DM. Slack
    // takes after:<day> as the days after it in the user's time zone, so it starts two UTC days before
    // the window, and dm_posts keeps what came since.
    let since = oldest - DM_OVERLAP;
    let query = format!(
        "is:dm has:link after:{}",
        utc(since - 2 * 86400, "%Y-%m-%d")?
    );
    let found = work.path().join("search");
    let mut search = Command::new("slackdump");
    search
        .args([
            "search",
            "messages",
            "-workspace",
            &workspace,
            "-no-channel-users",
            "-o",
        ])
        .arg(&found)
        .arg(&query);
    if let Err(said) = slackdump(&mut search, work.path(), "search.log")? {
        fail!("whooper-poll: the slackdump search for DMs failed: {said}");
    }
    let bots = bot_ids(poll, &workspace, work.path(), started)?;
    posts.extend(dm_posts(&search_rows(&found)?, since, &user, &bots, &links));
    let posts_text = fsx::pretty(&json!(posts));
    // The prompt, the answer, and the run's transcript stay next to the poll's output as its record.
    let prefix = poll.join(stamp);
    let prompt = poll.join(format!("{stamp}.prompt.md"));
    fs::write(
        &prompt,
        format!(
            "{}\nuser_id: {user}\n\nposts:\n\n{posts_text}\n",
            crate::prompt::poll(whooper)?
        ),
    )?;
    let answer = poll.join(format!("{stamp}.answer.json"));
    let agent = whooper.agent("poll");
    let limit = whooper.limits.poll;
    match crate::agent::run(
        whooper,
        &agent,
        &crate::agent::Job::Judge {
            prompt: &prompt,
            answer: &answer,
            prefix: &prefix,
            schema: &config::root().join("schemas").join("slack-asks.json"),
        },
        Duration::from_secs(limit as u64 * 60),
        None,
        &[],
    )? {
        Ended::Stopped => return Err(proc::stopped()),
        Ended::TimedOut => fail!(
            "whooper-poll: the {agent} poll run passed its {limit}-minute limit; see {}.*",
            prefix.display()
        ),
        Ended::Exited(0) => {}
        Ended::Exited(_) => fail!(
            "whooper-poll: the {agent} poll run failed; see {}.*",
            prefix.display()
        ),
    }
    let schema_path = config::root().join("schemas").join("slack-asks.json");
    let answered = load(&answer)?;
    if let Err(e) = crate::schema::check(&answered, &load(&schema_path)?, "the value") {
        fail!(
            "whooper: {} does not fit {}: {e}",
            answer.display(),
            schema_path.display()
        );
    }
    let (mut asks, problems) = read_asks(
        &posts, &answered, oldest, &channel, &user, &slack_url, &links,
    )
    .map_err(|e| Exit::new(1, format!("whooper-poll: {e}; see {}", answer.display())))?;
    for problem in problems {
        eprintln!("whooper-poll: {problem}");
    }
    resolve_asks(&mut asks, &links, &workspace, work.path())?;
    Ok(asks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_rows_reads_rows_a_writer_left_in_the_wal() {
        use std::io::{BufRead, BufReader, Write};
        let tmp = tempfile::tempdir().unwrap();
        let (work, found) = (tmp.path().join("work"), tmp.path().join("found"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&found).unwrap();
        // A writer that keeps the database open: one row in the main file, one only in its WAL.
        let mut writer = Command::new("sqlite3")
            .arg(work.join("slackdump.sqlite"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn_locked()
            .unwrap();
        let mut stdin = writer.stdin.take().unwrap();
        stdin
            .write_all(
                b"pragma journal_mode=wal; pragma wal_autocheckpoint=0;\n\
                  create table SEARCH_MESSAGE(CHANNEL_ID, CHANNEL_NAME, TS, DATA);\n\
                  insert into SEARCH_MESSAGE values ('D1', 'dm', '1.1', '{}');\n\
                  pragma wal_checkpoint(TRUNCATE);\n\
                  insert into SEARCH_MESSAGE values ('D1', 'dm', '2.2', '{}');\n.print ready\n",
            )
            .unwrap();
        stdin.flush().unwrap();
        let mut out = BufReader::new(writer.stdout.take().unwrap());
        let mut line = String::new();
        while out.read_line(&mut line).unwrap() > 0 && !line.contains("ready") {}
        // What it leaves when it exits without closing the database.
        for name in ["slackdump.sqlite", "slackdump.sqlite-wal"] {
            fs::copy(work.join(name), found.join(name)).unwrap();
        }
        drop(stdin);
        writer.wait().unwrap();
        assert_eq!(search_rows(&found).unwrap().len(), 2);
    }

    fn pr(requested: &[&str], reviews: Value) -> Value {
        let requests: Vec<Value> = requested
            .iter()
            .map(|l| json!({"requestedReviewer": {"login": l}}))
            .collect();
        json!({"url": "https://github.com/o/r/pull/1", "number": 1, "state": "OPEN", "author": {"login": "alice"},
               "headRefOid": "h", "baseRefName": "main", "repository": {"nameWithOwner": "o/r"},
               "reviewRequests": {"totalCount": requests.len(), "nodes": requests}, "reviews": reviews})
    }

    #[test]
    fn slack_posts_keep_new_posts_replies_and_shared_text() {
        let dump = json!({"messages": [
            {"ts": "1000000000.000001", "user": "U1", "text": "old"},
            {"ts": "2000000000.000001", "user": "U2", "bot_id": "B", "text": "new", "attachments": [{"text": "shared"}],
             "reactions": [{"name": "eyes"}],
             "slackdump_thread_replies": [{"ts": "2000000000.000001"}, {"ts": "2000000001.000001", "user": "U3", "text": "reply"}]},
            {"ts": "bad"}]});
        let posts = slack_posts(&dump, 1500000000);
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0]["text"], "new\nshared");
        assert_eq!(posts[0]["bot"], true);
        assert_eq!(posts[0]["reactions"], json!(["eyes"]));
        assert_eq!(posts[1]["thread_ts"], "2000000000.000001");
    }

    #[test]
    fn pr_links_count_in_the_configured_orgs_only_and_at_most_nine_digits() {
        let link = Links::new(&["example-org".into()], "");
        assert_eq!(
            link.prs(
                "see https://github.com/example-org/r/pull/12 and http://github.com/other/r/pull/3"
            ),
            ["github.com/example-org/r/pull/12"]
        );
        assert!(
            link.prs("https://github.com/example-org/r/pull/1234567890")
                .is_empty()
        );
    }

    #[test]
    fn stack_and_message_links_count_in_the_configured_org_and_workspace_only() {
        let links = Links::new(&["o".into()], "https://w.slack.com/");
        assert_eq!(
            links.stacks("<https://github.com/o/r/stack/5|stack> http://github.com/o/r/stacks/6 https://github.com/x/r/stack/7"),
            [("o/r".to_string(), 5), ("o/r".to_string(), 6)]
        );
        assert_eq!(
            links.posts("<https://w.slack.com/archives/C0A1/p1700000000000100|here> and \
                         https://w.slack.com/archives/C0A1/p1700000001000200?thread_ts=1700000000.000100&amp;cid=C0A1 \
                         but not https://other.slack.com/archives/C0A1/p1700000002000300"),
            [
                SlackLink {
                    channel: "C0A1".into(),
                    ts: "1700000000.000100".into(),
                    thread: None
                },
                SlackLink {
                    channel: "C0A1".into(),
                    ts: "1700000001.000200".into(),
                    thread: Some("1700000000.000100".into())
                },
            ]
        );
        assert!(!links.any("https://other.slack.com/archives/C0A1/p1700000002000300"));
        assert!(
            Links::new(&["o".into()], "")
                .posts("https://w.slack.com/archives/C0A1/p1700000000000100")
                .is_empty()
        );
    }

    #[test]
    fn dm_posts_keep_dms_from_people_that_link_something_since_the_window() {
        let links = Links::new(&["o".into()], "https://w.slack.com");
        let row = |channel: &str, name: &str, ts: &str, data: Value| json!({"CHANNEL_ID": channel, "CHANNEL_NAME": name, "TS": ts, "DATA": data.to_string()});
        let pr = "please review https://github.com/o/r/pull/1";
        let rows = vec![
            row(
                "D1",
                "U1",
                "2000000000.000001",
                json!({"user": "U1", "text": pr,
                "permalink": "https://w.slack.com/archives/D1/p2000000000000001?thread_ts=1999999999.000001"}),
            ),
            // The same match again, as a second search page can list it.
            row(
                "D1",
                "U1",
                "2000000000.000001",
                json!({"user": "U1", "text": pr}),
            ),
            row(
                "C2",
                "mpdm-a--b-1",
                "2000000000.000002",
                json!({"user": "U2", "text": pr}),
            ),
            row(
                "C3",
                "general",
                "2000000000.000003",
                json!({"user": "U2", "text": pr}),
            ),
            row(
                "D4",
                "U4",
                "2000000000.000004",
                json!({"user": "", "username": "notifier", "text": pr}),
            ),
            row(
                "D4",
                "U4",
                "2000000000.000005",
                json!({"user": "U4", "bot_id": "B1", "text": pr}),
            ),
            // A notifier app posts as its bot user, with a plain user ID.
            row(
                "D9",
                "U9",
                "2000000000.000009",
                json!({"user": "U9", "text": pr}),
            ),
            row(
                "D1",
                "U1",
                "2000000000.000006",
                json!({"user": "ME", "text": pr}),
            ),
            row(
                "D1",
                "U1",
                "1000000000.000007",
                json!({"user": "U1", "text": pr}),
            ),
            row(
                "D1",
                "U1",
                "2000000000.000008",
                json!({"user": "U1", "text": "https://github.com/x/r/pull/1"}),
            ),
        ];
        let bots = HashSet::from(["U9".to_string()]);
        let posts = dm_posts(&rows, 1500000000, "ME", &bots, &links);
        let found: Vec<(&str, &str)> = posts
            .iter()
            .map(|p| (p["channel"].as_str().unwrap(), p["ts"].as_str().unwrap()))
            .collect();
        assert_eq!(
            found,
            [("D1", "2000000000.000001"), ("C2", "2000000000.000002")]
        );
        assert_eq!(posts[0]["dm"], true);
        assert_eq!(posts[0]["thread_ts"], "1999999999.000001");
    }

    #[test]
    fn a_dm_needs_no_mention_and_its_ask_keeps_its_stacks_and_linked_messages() {
        let links = Links::new(&["o".into()], "https://w.slack.com");
        let posts = vec![
            json!({"ts": "2000000000.000001", "user": "U1", "dm": true, "channel": "D1",
            "text": "stack: http://github.com/o/r/stacks/5, and another look at https://w.slack.com/archives/C9/p1999999999000001",
            "reactions": []}),
        ];
        let answer = json!({"asks": [{"ts": "2000000000.000001",
            "pr_urls": ["https://github.com/o/r/stack/5", "https://github.com/o/r/stack/6"], "reason": "r"}],
            "not_asks": []});
        let (asks, problems) = read_asks(
            &posts,
            &answer,
            0,
            "C0",
            "ME",
            "https://w.slack.com",
            &links,
        )
        .unwrap();
        assert_eq!(
            asks[0]["pr_urls"],
            json!(["https://github.com/o/r/stack/5"])
        );
        assert_eq!(
            asks[0]["linked_posts"],
            json!([{"channel": "C9", "ts": "1999999999.000001", "thread_ts": null}])
        );
        assert_eq!(asks[0]["tagged_user"], true);
        assert_eq!(
            asks[0]["permalink"],
            "https://w.slack.com/archives/D1/p2000000000000001"
        );
        assert_eq!(
            problems,
            ["dropped PR URL 'https://github.com/o/r/stack/6' from ask 2000000000.000001"]
        );
        // A DM that links something must be answered, mention or not.
        let none = json!({"asks": [], "not_asks": []});
        assert!(read_asks(&posts, &none, 0, "C0", "ME", "https://w.slack.com", &links).is_err());
    }

    #[test]
    fn read_asks_keeps_only_linked_urls_and_builds_permalinks() {
        let posts = vec![
            json!({"ts": "2000000000.000001", "thread_ts": "1999999999.000001", "user": "U1",
                                "text": "<@ME> https://github.com/o/r/pull/1", "reactions": []}),
        ];
        let answer = json!({"asks": [{"ts": "2000000000.000001", "pr_urls": ["https://github.com/o/r/pull/1", "https://github.com/o/r/pull/2"], "reason": "r"},
                                     {"ts": "1.2", "pr_urls": [], "reason": "r"}], "not_asks": []});
        let (asks, problems) = read_asks(
            &posts,
            &answer,
            0,
            "C1",
            "ME",
            "https://w.slack.com",
            &Links::new(&["o".into()], "https://w.slack.com"),
        )
        .unwrap();
        assert_eq!(asks[0]["pr_urls"], json!(["https://github.com/o/r/pull/1"]));
        assert_eq!(
            asks[0]["permalink"],
            "https://w.slack.com/archives/C1/p2000000000000001?thread_ts=1999999999.000001&cid=C1"
        );
        assert_eq!(asks[0]["tagged_user"], true);
        assert_eq!(problems.len(), 2);
        let missed = read_asks(
            &posts,
            &json!({"asks": [], "not_asks": []}),
            0,
            "C1",
            "ME",
            "u",
            &Links::new(&["o".into()], ""),
        );
        assert!(missed.is_err());
    }

    #[test]
    fn a_request_is_asked_at_the_poll_that_first_found_it_at_its_head_and_an_ask_at_its_post() {
        let none = json!({"totalCount": 0, "nodes": []});
        let now: Timestamp = "2031-01-02T00:00:00Z".parse().unwrap();
        let mut requested = poll_items("me", &[pr(&["me"], none.clone())], &[], &[], now).unwrap();
        assert_eq!(requested[0][crate::work::ASKED_AT], now.as_second());
        let ask = json!({"ts": "1795638986.723779", "permalink": "p", "tagged_user": true,
                         "pr_urls": ["https://github.com/o/r/pull/1"], "reason": "asked"});
        let asked = poll_items("me", &[], &[ask], &[pr(&[], none)], now).unwrap();
        assert_eq!(asked[0][crate::work::ASKED_AT], 1795638986);

        // A later poll keeps the first poll's time while the request stands at the same head.
        let found = requested[0].as_object().unwrap().clone();
        let earlier = |head: &str| {
            let mut first = found.clone();
            first.insert(crate::work::ASKED_AT.into(), json!(100));
            first.insert("head_sha".into(), json!(head));
            first
        };
        let head = requested[0]["head_sha"].as_str().unwrap().to_string();
        carry_asked(&mut requested, &[earlier("another")]);
        assert_eq!(requested[0][crate::work::ASKED_AT], now.as_second());
        carry_asked(&mut requested, &[earlier(&head)]);
        assert_eq!(requested[0][crate::work::ASKED_AT], 100);
    }

    #[test]
    fn poll_items_take_requests_the_user_has_not_answered_and_tagged_asks_first() {
        let none = json!({"totalCount": 0, "nodes": []});
        let reviewed = json!({"totalCount": 1, "nodes": [{"author": {"login": "me"}, "state": "APPROVED", "body": "",
            "submittedAt": "2031-01-01T00:00:00Z", "comments": {"totalCount": 0, "nodes": []}}]});
        let now = "2031-01-02T00:00:00Z".parse().unwrap();
        let items = poll_items(
            "me",
            &[pr(&["me"], none.clone()), pr(&["me"], reviewed)],
            &[],
            &[],
            now,
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        let ask = json!({"ts": "1.1", "permalink": "p", "tagged_user": true, "pr_urls": ["https://github.com/o/r/pull/1"], "has_eyes": true, "reason": "asked"});
        let items = poll_items(
            "me",
            &[pr(&["me"], none.clone())],
            &[ask],
            &[pr(&[], none)],
            now,
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["source"], "slack_ask");
        let cut = json!({"totalCount": 5, "nodes": []});
        assert!(poll_items("me", &[pr(&["me"], cut)], &[], &[], now).is_err());
    }

    // Builders after the old Python suite's: PRs as queries/pr.graphql returns them, asks as read_asks
    // gives them, and Slack messages as slackdump dumps them.
    const LOGIN: &str = "sam-example";
    const NOW: &str = "2031-07-27T05:00:00Z";
    const BOTS: [&str; 2] = ["ci-review-bot", "assistant-bot"];

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn connection(nodes: Vec<Value>) -> Value {
        json!({"totalCount": nodes.len(), "nodes": nodes})
    }

    /// A review: (author, state, submittedAt, commit, is a thread reply).
    type R<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, bool);

    struct Pr<'a> {
        number: i64,
        author: &'a str,
        state: &'a str,
        requested: Vec<Option<&'a str>>,
        reviews: Vec<R<'a>>,
    }

    impl Default for Pr<'_> {
        fn default() -> Self {
            Pr {
                number: 1,
                author: "alice",
                state: "OPEN",
                requested: vec![],
                reviews: vec![],
            }
        }
    }

    impl Pr<'_> {
        fn json(&self) -> Value {
            let requests = self
                .requested
                .iter()
                .map(|r| match r {
                    Some(login) => json!({"requestedReviewer": {"login": login}}),
                    // A team matches no fragment in the query, so it comes back empty.
                    None => json!({"requestedReviewer": {}}),
                })
                .collect();
            let reviews = self
                .reviews
                .iter()
                .map(|(author, state, at, commit, reply)| {
                    let reply_to = if *reply {
                        json!({"id": "PRRC_1"})
                    } else {
                        Value::Null
                    };
                    let kind = if BOTS.contains(author) { "Bot" } else { "User" };
                    json!({"author": {"__typename": kind, "login": author}, "state": state,
                           "submittedAt": at, "body": "", "commit": {"oid": commit},
                           "comments": connection(vec![json!({"replyTo": reply_to})])})
                })
                .collect();
            json!({"url": format!("https://github.com/example-org/example-repo/pull/{}", self.number),
                   "number": self.number, "repository": {"nameWithOwner": "example-org/example-repo"},
                   "state": self.state, "headRefOid": "head2", "baseRefName": "master",
                   "author": {"login": self.author}, "reviewRequests": connection(requests),
                   "reviews": connection(reviews), "reviewThreads": connection(vec![])})
        }
    }

    fn requested_pr() -> Value {
        Pr {
            requested: vec![Some(LOGIN)],
            ..Pr::default()
        }
        .json()
    }

    fn reviewed_pr(reviews: Vec<R>) -> Value {
        Pr {
            reviews,
            ..Pr::default()
        }
        .json()
    }

    fn slack_ask(ts: &str, tagged: bool, eyes: bool, urls: &[&str]) -> Value {
        json!({"ts": ts, "permalink": format!("https://example.slack.com/archives/C0000000001/p{}", ts.replace('.', "")),
               "tagged_user": tagged, "pr_urls": urls, "has_eyes": eyes, "reason": "Alex asked for a review."})
    }

    const PR1: &str = "https://github.com/example-org/example-repo/pull/1";

    fn ask_for(tagged: bool, eyes: bool) -> Value {
        slack_ask("1943194837.000100", tagged, eyes, &[PR1])
    }

    fn kinds(items: &[Value]) -> Vec<(i64, String, String)> {
        items
            .iter()
            .map(|i| {
                (
                    i["pr"].as_i64().unwrap(),
                    i["kind"].as_str().unwrap().to_string(),
                    i["source"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    fn one(number: i64, source: &str) -> Vec<(i64, String, String)> {
        vec![(number, "first_review".into(), source.into())]
    }

    #[test]
    fn a_request_by_name_before_any_review_is_a_first_review() {
        let items = poll_items(LOGIN, &[requested_pr()], &[], &[], now()).unwrap();
        assert_eq!(kinds(&items), one(1, "github_request"));
        assert_eq!(items[0]["head_sha"], "head2");
        assert_eq!(items[0]["base_ref"], "master");
        assert!(items[0]["slack"].is_null());
    }

    #[test]
    fn a_team_request_is_not_work() {
        let team = Pr {
            requested: vec![None],
            ..Pr::default()
        };
        assert!(
            poll_items(LOGIN, &[team.json()], &[], &[], now())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_pending_review_does_not_count_as_reviewed() {
        let pr = Pr {
            requested: vec![Some(LOGIN)],
            reviews: vec![(LOGIN, "PENDING", None, "head2", false)],
            ..Pr::default()
        };
        let items = poll_items(LOGIN, &[pr.json()], &[], &[], now()).unwrap();
        assert_eq!(kinds(&items), one(1, "github_request"));
    }

    #[test]
    fn a_request_by_name_after_the_users_review_makes_no_item() {
        let pr = Pr {
            requested: vec![Some(LOGIN)],
            reviews: vec![(
                LOGIN,
                "COMMENTED",
                Some("2031-07-27T01:02:46Z"),
                "head1",
                false,
            )],
            ..Pr::default()
        };
        assert!(
            poll_items(LOGIN, &[pr.json()], &[], &[], now())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn only_a_thread_reply_is_not_a_review() {
        // The user only replied "+1" in a thread Carol started on Bob's PR.
        let reviews = vec![
            (
                "carol",
                "COMMENTED",
                Some("2031-07-27T01:00:00Z"),
                "head1",
                false,
            ),
            (
                LOGIN,
                "COMMENTED",
                Some("2031-07-27T02:00:00Z"),
                "head1",
                true,
            ),
        ];
        for (requested, want) in [
            (vec![Some(LOGIN)], one(7, "github_request")),
            (vec![], vec![]),
        ] {
            let pr = Pr {
                number: 7,
                author: "bob",
                requested,
                reviews: reviews.clone(),
                ..Pr::default()
            };
            let items = poll_items(LOGIN, &[pr.json()], &[], &[], now()).unwrap();
            assert_eq!(kinds(&items), want);
        }
    }

    #[test]
    fn a_truncated_connection_fails() {
        let mut pr = requested_pr();
        pr["reviews"]["totalCount"] = json!(101);
        assert!(poll_items(LOGIN, &[pr], &[], &[], now()).is_err());
    }

    const HUMAN_REVIEW: R = (
        "bob",
        "COMMENTED",
        Some("2031-07-27T01:00:00Z"),
        "head1",
        false,
    );

    #[test]
    fn a_tagged_ask_is_a_first_review_with_its_post() {
        let items = poll_items(
            LOGIN,
            &[],
            &[ask_for(true, false)],
            &[reviewed_pr(vec![])],
            now(),
        )
        .unwrap();
        assert_eq!(kinds(&items), one(1, "slack_ask"));
        assert_eq!(
            items[0]["slack"],
            json!({"ts": "1943194837.000100", "tagged_user": true,
                   "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100"})
        );
        assert_eq!(items[0]["reason"], "Alex asked for a review.");
    }

    #[test]
    fn an_untagged_ask_is_work_while_no_human_is_looking() {
        // Review bots and the PR author's own thread replies are not someone reviewing.
        let non_human = vec![
            (
                "ci-review-bot",
                "COMMENTED",
                Some("2031-07-26T18:31:52Z"),
                "head1",
                false,
            ),
            (
                "assistant-bot",
                "COMMENTED",
                Some("2031-07-26T18:40:00Z"),
                "head1",
                false,
            ),
            (
                "alice",
                "COMMENTED",
                Some("2031-07-26T18:59:38Z"),
                "head1",
                true,
            ),
        ];
        let cases: Vec<(&str, bool, Vec<R>, bool)> = vec![
            ("nobody looking", false, vec![], true),
            ("only bots and the author", false, non_human, true),
            (
                "only the user's pending review",
                false,
                vec![(LOGIN, "PENDING", None, "head2", false)],
                true,
            ),
            ("a human put :eyes:", true, vec![], false),
            (
                "a human reviewed in the last 8 hours",
                false,
                vec![HUMAN_REVIEW],
                false,
            ),
            // More than 8 hours before NOW, so the PR is fair game again.
            (
                "a human reviewed earlier",
                false,
                vec![(
                    "bob",
                    "COMMENTED",
                    Some("2031-07-26T20:59:59Z"),
                    "head1",
                    false,
                )],
                true,
            ),
        ];
        for (name, eyes, reviews, taken) in cases {
            let items = poll_items(
                LOGIN,
                &[],
                &[ask_for(false, eyes)],
                &[reviewed_pr(reviews)],
                now(),
            )
            .unwrap();
            let want = if taken { one(1, "slack_ask") } else { vec![] };
            assert_eq!(kinds(&items), want, "{name}");
        }
    }

    #[test]
    fn a_tagged_ask_ignores_eyes_and_other_reviews() {
        let items = poll_items(
            LOGIN,
            &[],
            &[ask_for(true, true)],
            &[reviewed_pr(vec![HUMAN_REVIEW])],
            now(),
        )
        .unwrap();
        assert_eq!(kinds(&items), one(1, "slack_ask"));
    }

    #[test]
    fn an_ask_about_a_pr_the_user_already_reviewed_makes_no_item() {
        for (tagged, state) in [(true, "COMMENTED"), (false, "APPROVED")] {
            let reviewed = reviewed_pr(vec![(
                LOGIN,
                state,
                Some("2031-07-27T01:02:46Z"),
                "head1",
                false,
            )]);
            assert!(
                poll_items(LOGIN, &[], &[ask_for(tagged, false)], &[reviewed], now())
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn closed_merged_and_own_prs_are_dropped() {
        for pr in [
            Pr {
                state: "CLOSED",
                ..Pr::default()
            },
            Pr {
                state: "MERGED",
                ..Pr::default()
            },
            Pr {
                author: LOGIN,
                ..Pr::default()
            },
        ] {
            assert!(
                poll_items(LOGIN, &[], &[ask_for(true, false)], &[pr.json()], now())
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn an_ask_for_a_pr_without_data_is_skipped() {
        let ask = slack_ask(
            "1943194837.000100",
            true,
            false,
            &["https://github.com/example-org/example-repo/pull/2"],
        );
        assert!(
            poll_items(LOGIN, &[], &[ask], &[reviewed_pr(vec![])], now())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn one_item_per_pr_and_kind_preferring_tagged_slack_asks() {
        let asks = [
            slack_ask("1943194600.000001", false, false, &[PR1]),
            slack_ask("1943194837.000100", true, false, &[PR1]),
        ];
        let items = poll_items(
            LOGIN,
            &[requested_pr()],
            &asks,
            &[reviewed_pr(vec![])],
            now(),
        )
        .unwrap();
        assert_eq!(kinds(&items), one(1, "slack_ask"));
        assert_eq!(items[0]["slack"]["ts"], "1943194837.000100");
    }

    #[test]
    fn a_request_by_name_wins_over_an_untagged_ask() {
        let items = poll_items(
            LOGIN,
            &[requested_pr()],
            &[ask_for(false, false)],
            &[reviewed_pr(vec![])],
            now(),
        )
        .unwrap();
        assert_eq!(kinds(&items), one(1, "github_request"));
    }

    #[test]
    fn each_linked_pr_is_its_own_item() {
        let ask = slack_ask(
            "1943194837.000100",
            true,
            false,
            &[PR1, "https://github.com/example-org/example-repo/pull/2"],
        );
        let prs = [
            Pr {
                number: 1,
                ..Pr::default()
            }
            .json(),
            Pr {
                number: 2,
                ..Pr::default()
            }
            .json(),
        ];
        let items = poll_items(LOGIN, &[], &[ask], &prs, now()).unwrap();
        let mut want = one(1, "slack_ask");
        want.extend(one(2, "slack_ask"));
        assert_eq!(kinds(&items), want);
    }

    const CHANNEL: &str = "C0000000001";
    const USER: &str = "U0000000000";
    const OLDEST: i64 = 1943117600;
    const ASKER: &str = "U0000000001";
    const TEAMMATE: &str = "U0000000002";
    const POST_TS: &str = "1943194837.000100";
    const DIGEST_TS: &str = "1943197600.000001";

    fn message(ts: &str, text: &str, user: &str, reactions: &[&str]) -> Value {
        let mut m = json!({"type": "message", "ts": ts, "user": user, "text": text});
        if !reactions.is_empty() {
            m["reactions"] = reactions
                .iter()
                .map(|n| json!({"name": n, "count": 1, "users": [TEAMMATE]}))
                .collect();
        }
        m
    }

    fn with(mut m: Value, fields: Value) -> Value {
        for (k, v) in fields.as_object().unwrap() {
            m[k] = v.clone();
        }
        m
    }

    fn post() -> Value {
        message(
            POST_TS,
            "<@U0000000000|Sam Reviewer> can you take a look?\n\
             • <https://github.com/example-org/example-repo/pull/21|feat(app): add a settings page #21>\n\
             • <http://github.com/example-org/example-repo/pull/22|#22>",
            ASKER,
            &["eyes"],
        )
    }

    fn bot_digest() -> Value {
        with(
            message(
                DIGEST_TS,
                "• <https://github.com/example-org/example-repo/pull/34|#34>",
                "U07ABCDEF12",
                &[],
            ),
            json!({"bot_id": "B0000000001", "bot_profile": {"name": "pr_bot"}}),
        )
    }

    fn posts(messages: Vec<Value>) -> Vec<Value> {
        let messages = if messages.is_empty() {
            vec![post()]
        } else {
            messages
        };
        slack_posts(
            &json!({"channel_id": CHANNEL, "name": "pr-reviews", "messages": messages}),
            OLDEST,
        )
    }

    fn model_ask(ts: &str, urls: &[&str]) -> Value {
        json!({"ts": ts, "pr_urls": urls, "reason": "Alex asked the user to review #21."})
    }

    fn pr21() -> Value {
        model_ask(
            POST_TS,
            &["https://github.com/example-org/example-repo/pull/21"],
        )
    }

    // Alex's post, reported as not an ask, for tests about other posts.
    fn asker_not_ask() -> Value {
        json!({"ts": POST_TS, "reason": "Not an ask."})
    }

    fn asks_of(
        posts: &[Value],
        asks: Vec<Value>,
        not_asks: Vec<Value>,
    ) -> std::result::Result<(Vec<Value>, Vec<String>), String> {
        read_asks(
            posts,
            &json!({"asks": asks, "not_asks": not_asks}),
            OLDEST,
            CHANNEL,
            USER,
            "https://example.slack.com",
            &Links::new(
                &["example-org".into(), "sample-org".into()],
                "https://example.slack.com",
            ),
        )
    }

    fn urls_of(asks: &[Value]) -> Vec<Value> {
        asks.iter().map(|a| a["pr_urls"].clone()).collect()
    }

    #[test]
    fn slack_posts_keep_each_post_and_reply_since_oldest() {
        let reply = with(
            message("1943194900.000200", "<@U0000000000> also #23", ASKER, &[]),
            json!({"thread_ts": POST_TS}),
        );
        let old = message(
            "1943017600.000001",
            "<https://github.com/example-org/example-repo/pull/9|#9>",
            ASKER,
            &[],
        );
        let malformed = message(
            "1943194837",
            "<https://github.com/example-org/example-repo/pull/9|#9>",
            ASKER,
            &[],
        );
        // slackdump lists the thread's post first among its replies.
        let threaded = with(post(), json!({"slackdump_thread_replies": [post(), reply]}));
        assert_eq!(
            posts(vec![threaded, old, malformed]),
            vec![
                json!({"ts": POST_TS, "user": ASKER, "bot": false, "text": post()["text"], "reactions": ["eyes"]}),
                json!({"ts": "1943194900.000200", "thread_ts": POST_TS, "user": ASKER, "bot": false,
                       "text": "<@U0000000000> also #23", "reactions": []}),
            ]
        );
    }

    #[test]
    fn an_older_post_counts_again_for_a_new_reply_or_edit() {
        let older = message(
            "1943017600.000001",
            "Ongoing PR stack, see the thread",
            ASKER,
            &[],
        );
        let reply = with(
            message(
                "1943194900.000200",
                "<https://github.com/example-org/example-repo/pull/9|#9>",
                ASKER,
                &[],
            ),
            json!({"thread_ts": older["ts"]}),
        );
        let edited = with(
            message("1943017700.000001", "EDIT: see the thread", ASKER, &[]),
            json!({"edited": {"ts": "1943194950.000000"}}),
        );
        let threaded = with(
            older.clone(),
            json!({"slackdump_thread_replies": [older, reply]}),
        );
        let got: Vec<(Value, Value)> = posts(vec![threaded, edited])
            .iter()
            .map(|p| (p["ts"].clone(), p["thread_ts"].clone()))
            .collect();
        assert_eq!(
            got,
            vec![
                (json!("1943194900.000200"), json!("1943017600.000001")),
                (json!("1943017700.000001"), Value::Null),
            ]
        );
    }

    #[test]
    fn a_shared_message_counts_as_part_of_the_post() {
        let bump = with(
            message(DIGEST_TS, "bump on this one", ASKER, &[]),
            json!({"attachments": [{"from_url": "https://example.slack.com/archives/C0000000009/p1943190000000001",
                   "text": "alex requested review on <https://github.com/example-org/example-repo/pull/60|#60>"}]}),
        );
        let url = "https://github.com/example-org/example-repo/pull/60";
        let (asks, problems) = asks_of(
            &posts(vec![bump]),
            vec![model_ask(DIGEST_TS, &[url])],
            vec![],
        )
        .unwrap();
        assert!(problems.is_empty());
        assert_eq!(urls_of(&asks), vec![json!([url])]);
    }

    #[test]
    fn slack_posts_mark_what_bots_wrote() {
        for m in [
            bot_digest(),
            with(
                message(DIGEST_TS, "digest", ASKER, &[]),
                json!({"subtype": "bot_message"}),
            ),
            message(DIGEST_TS, "reminder", "USLACKBOT", &[]),
        ] {
            assert_eq!(posts(vec![m])[0]["bot"], true);
        }
    }

    #[test]
    fn an_ask_gets_a_permalink_built_from_its_ts() {
        let (asks, problems) = asks_of(&posts(vec![]), vec![pr21()], vec![]).unwrap();
        assert!(problems.is_empty());
        assert_eq!(
            asks,
            vec![json!({"ts": POST_TS,
                "permalink": "https://example.slack.com/archives/C0000000001/p1943194837000100",
                "tagged_user": true, "pr_urls": ["https://github.com/example-org/example-repo/pull/21"],
                "linked_posts": [], "has_eyes": true, "reason": "Alex asked the user to review #21."})]
        );
    }

    #[test]
    fn an_http_link_in_the_post_grounds_an_https_url() {
        let url = "https://github.com/example-org/example-repo/pull/22";
        let (asks, problems) =
            asks_of(&posts(vec![]), vec![model_ask(POST_TS, &[url])], vec![]).unwrap();
        assert!(problems.is_empty());
        assert_eq!(asks[0]["pr_urls"], json!([url]));
    }

    #[test]
    fn untrusted_pr_urls_are_dropped() {
        for (url, in_post) in [
            ("https://github.com/other-org/example-repo/pull/21", true),
            (
                "https://github.com/example-org/example-repo/pull/21/files",
                true,
            ),
            (
                "https://github.com/example-org/example-repo/pull/21; gh pr merge",
                true,
            ),
            (
                "https://github.com/example-org/example-repo/issues/21",
                true,
            ),
            ("https://github.com/example-org/example-repo/pull/0", true),
            // Well formed, but the post links #21, not #2.
            ("https://github.com/example-org/example-repo/pull/2", false),
        ] {
            let mut p = post();
            if in_post {
                p["text"] = json!(format!("{}\n{url}", p["text"].as_str().unwrap()));
            }
            let (asks, problems) =
                asks_of(&posts(vec![p]), vec![model_ask(POST_TS, &[url])], vec![]).unwrap();
            assert!(asks.is_empty(), "{url}");
            assert!(!problems.is_empty(), "{url}");
        }
    }

    #[test]
    fn a_pr_url_must_be_linked_by_the_post_that_asks() {
        // The bot's digest links #34, but Alex's post does not.
        let urls = [
            "https://github.com/example-org/example-repo/pull/21",
            "https://github.com/example-org/example-repo/pull/34",
        ];
        let (asks, problems) = asks_of(
            &posts(vec![post(), bot_digest()]),
            vec![model_ask(POST_TS, &urls)],
            vec![],
        )
        .unwrap();
        assert_eq!(urls_of(&asks), vec![json!([urls[0]])]);
        assert_eq!(
            problems,
            [format!("dropped PR URL '{}' from ask {POST_TS}", urls[1])]
        );
    }

    #[test]
    fn an_ask_must_be_one_of_the_channels_posts_since_oldest() {
        let link = "<https://github.com/example-org/example-repo/pull/21|#21>";
        for (ts, extra) in [
            ("1943195599.000001", vec![]),
            ("1943194837", vec![message("1943194837", link, ASKER, &[])]),
            (
                "1943017600.000001",
                vec![message("1943017600.000001", link, ASKER, &[])],
            ),
        ] {
            let mut all = vec![post()];
            all.extend(extra);
            let ask = model_ask(ts, &["https://github.com/example-org/example-repo/pull/21"]);
            let (asks, problems) = asks_of(&posts(all), vec![ask], vec![asker_not_ask()]).unwrap();
            assert!(asks.is_empty(), "{ts}");
            assert!(!problems.is_empty(), "{ts}");
        }
    }

    #[test]
    fn mention_and_eyes_are_read_from_the_post() {
        let eyes_no_mention = message(
            "1943197600.000001",
            "<https://github.com/example-org/example-repo/pull/50|#50>",
            TEAMMATE,
            &["squirrel", "eyes"],
        );
        let mention_no_eyes = message(
            "1943197601.000001",
            "<@U0000000000> <https://github.com/example-org/example-repo/pull/51|#51>",
            ASKER,
            &["eyes-closed"],
        );
        let model_asks = vec![
            model_ask(
                "1943197600.000001",
                &["https://github.com/example-org/example-repo/pull/50"],
            ),
            model_ask(
                "1943197601.000001",
                &["https://github.com/example-org/example-repo/pull/51"],
            ),
        ];
        let (asks, problems) = asks_of(
            &posts(vec![post(), eyes_no_mention, mention_no_eyes]),
            model_asks,
            vec![asker_not_ask()],
        )
        .unwrap();
        assert!(problems.is_empty());
        let got: Vec<Value> = asks
            .iter()
            .map(|a| json!([a["ts"], a["tagged_user"], a["has_eyes"]]))
            .collect();
        assert_eq!(
            got,
            vec![
                json!(["1943197600.000001", false, true]),
                json!(["1943197601.000001", true, false])
            ]
        );
    }

    #[test]
    fn an_ask_from_a_bot_counts() {
        // Such as a digest of PRs waiting for the team's review.
        let url = "https://github.com/example-org/example-repo/pull/34";
        let (asks, problems) = asks_of(
            &posts(vec![post(), bot_digest()]),
            vec![model_ask(DIGEST_TS, &[url])],
            vec![asker_not_ask()],
        )
        .unwrap();
        assert!(problems.is_empty());
        assert_eq!(urls_of(&asks), vec![json!([url])]);
    }

    #[test]
    fn an_ask_in_a_thread_links_to_the_reply() {
        let reply = with(
            message(
                "1943194900.000200",
                "<https://github.com/example-org/example-repo/pull/9|#9>",
                ASKER,
                &[],
            ),
            json!({"thread_ts": POST_TS}),
        );
        let threaded = with(post(), json!({"slackdump_thread_replies": [post(), reply]}));
        let (asks, problems) = asks_of(
            &posts(vec![threaded]),
            vec![model_ask(
                "1943194900.000200",
                &["https://github.com/example-org/example-repo/pull/9"],
            )],
            vec![asker_not_ask()],
        )
        .unwrap();
        assert!(problems.is_empty());
        assert_eq!(
            asks[0]["permalink"],
            format!(
                "https://example.slack.com/archives/C0000000001/p1943194900000200?thread_ts={POST_TS}&cid=C0000000001"
            )
        );
    }

    #[test]
    fn every_post_that_mentions_the_user_next_to_a_pr_link_is_answered() {
        let link =
            "<@U0000000000|Sam Reviewer> <https://github.com/example-org/example-repo/pull/50|#50>";
        let cases = vec![
            ("left out", posts(vec![]), vec![], true),
            (
                "reported as not an ask",
                posts(vec![]),
                vec![asker_not_ask()],
                false,
            ),
            (
                "written by the user",
                posts(vec![message(DIGEST_TS, link, USER, &[])]),
                vec![],
                false,
            ),
            (
                "written by a bot and left out",
                posts(vec![with(
                    message(DIGEST_TS, link, ASKER, &[]),
                    json!({"bot_id": "B0000000001"}),
                )]),
                vec![],
                true,
            ),
            (
                "no PR link",
                posts(vec![message(
                    DIGEST_TS,
                    "<@U0000000000|Sam Reviewer> lunch?",
                    ASKER,
                    &[],
                )]),
                vec![],
                false,
            ),
        ];
        for (name, channel_posts, not_asks, fails) in cases {
            let got = asks_of(&channel_posts, vec![], not_asks);
            if fails {
                assert!(got.is_err(), "{name}");
            } else {
                assert_eq!(got.unwrap(), (vec![], vec![]), "{name}");
            }
        }
    }

    #[test]
    fn pr_links_count_in_every_configured_org_only() {
        let link = Links::new(&["example-org".into(), "sample-org".into()], "");
        for (url, matches) in [
            ("https://github.com/example-org/app/pull/3", true),
            ("http://github.com/sample-org/app/pull/3", true),
            ("https://github.com/other-org/app/pull/3", false),
            // The org name must match whole, not as a prefix.
            ("https://github.com/example-org-fork/app/pull/3", false),
        ] {
            assert_eq!(!link.prs(url).is_empty(), matches, "{url}");
        }
    }
}
