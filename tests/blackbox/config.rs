//! Black-box tests of the config: the checks every command runs on it, and whooper settings, which
//! reads and saves the part a settings form edits.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The example config's [ask] limit line.
const ASK_LINE: &str = "timeout_minutes = 30               # whooper-ask";

fn example() -> String {
    fs::read_to_string(root().join("examples/config.example.toml")).unwrap()
}

/// The test config without its [schedule], so Whooper's defaults apply.
fn plain_config() -> String {
    let start = CONFIG.find("[schedule]").unwrap();
    let end = CONFIG.find("[repos.").unwrap();
    format!("{}{}", &CONFIG[..start], &CONFIG[end..])
}

fn use_config(w: &Whooper, text: &str) {
    fs::write(&w.config, text).unwrap();
}

fn config_text(w: &Whooper) -> String {
    fs::read_to_string(&w.config).unwrap()
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The files beside the config, which a save must leave as they were, without a temporary file.
fn config_folder(w: &Whooper) -> Vec<String> {
    names(w.config.parent().unwrap())
}

fn err(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).trim_end().to_string()
}

/// Runs args and returns the error output, failing the test unless it exits 1.
fn refused(w: &Whooper, args: &[&str]) -> String {
    let out = w.run(args);
    assert_eq!(out.status.code(), Some(1), "{args:?}: {}", err(&out));
    err(&out)
}

fn settings(w: &Whooper) -> Value {
    serde_json::from_str(&w.ok(&["settings", "get"])).unwrap()
}

fn see(w: &Whooper) -> String {
    format!("; see {}", w.config.display())
}

#[test]
fn the_example_config_loads_with_every_value_whooper_reads() {
    let w = Whooper::new();
    let config = w.config.clone();
    let example = root().join("examples/config.example.toml");
    let mut status = w.command(&["status"]);
    status.env("WHOOPER_CONFIG", &example);
    assert!(status.output_locked().unwrap().status.success());
    let mut get = w.command(&["settings", "get"]);
    get.env("WHOOPER_CONFIG", &example);
    let got: Value = serde_json::from_slice(&get.output_locked().unwrap().stdout).unwrap();
    assert_eq!(got["ai"]["use"], "Devin");
    assert_eq!(
        got["runs_on"],
        json!({"review": "devin", "ask": "devin", "poll": "devin", "rewrite_places": "devin", "swarm": "devin"})
    );
    assert_eq!(got["ask"]["timeout_minutes"], 30);
    assert_eq!(got["schedule"]["notify"], "notify.sh");
    assert!(config.exists());
}

/// The example scripts as bash reads them, and the notification script run as a round runs it, with
/// a stand-in osascript: each parses, and notify.example.sh logs the review and shows it.
#[test]
fn the_example_scripts_parse_and_the_notification_script_runs() {
    let examples = root().join("examples");
    for name in [
        "setup.example.sh",
        "teardown.example.sh",
        "notify.example.sh",
    ] {
        let parsed = std::process::Command::new("/bin/bash")
            .arg("-n")
            .arg(examples.join(name))
            .output_locked()
            .unwrap();
        assert!(
            parsed.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&parsed.stderr)
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let shown = dir.path().join("shown");
    let osascript = bin.join("osascript");
    fs::write(
        &osascript,
        format!(
            "#!/bin/sh\ncat > /dev/null\necho \"$2: $3\" > '{}'\n",
            shown.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&osascript, fs::Permissions::from_mode(0o755)).unwrap();
    let state = dir.path().join("state");
    fs::create_dir_all(state.join("whooper")).unwrap();
    let ran = std::process::Command::new(examples.join("notify.example.sh"))
        .args(["Whooper: review done", "example-org/app#7 is ready"])
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("XDG_STATE_HOME", &state)
        .output_locked()
        .unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert_eq!(
        fs::read_to_string(&shown).unwrap(),
        "Whooper: review done: example-org/app#7 is ready\n"
    );
    let log = fs::read_to_string(state.join("whooper/notifications.log")).unwrap();
    assert!(
        log.ends_with("Whooper: review done: example-org/app#7 is ready\n"),
        "{log}"
    );
}

#[test]
fn settings_get_fills_in_whoopers_defaults() {
    let w = Whooper::new();
    use_config(&w, &plain_config());
    assert_eq!(
        settings(&w),
        json!({
            "user": {"github_login": "sam-example"},
            "schedule": {"interval_minutes": 15, "start": "10:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"]},
            "poll": {"timeout_minutes": 10},
            "ai": {"use": "Claude Code", "advanced": {"review": "Claude Code", "ask": SAME, "poll": "Claude Code", "rewrite_places": SAME, "swarm": SAME}},
            "agents": {"claude": {"review_model": "review-model", "poll_model": "poll-model", "budget_usd": 15},
                       "devin": {"review_model": "devin-review-model", "poll_model": "devin-poll-model"}},
            "review": {"timeout_minutes": 45, "local_parallel": 3, "provider_parallel": 5, "sessions": 1, "sandbox_keep_minutes": 0, "stall_minutes": 10.0, "test_gaps_minutes": 10.0, "skip": ["gaps", "mutation"], "skills": ["review-skill", "language-skill"]},
            "ask": {"timeout_minutes": 30, "stall_minutes": 5.0, "provider_snapshot_days": 14, "provider_idle_minutes": 15.0},
            "sync": {"interval_minutes": 5, "settle_minutes": 5},
            "swarm": {"agents": 4, "angles": ["inputs", "failures", "concurrency", "callers", "trust", "tests"]},
            "local": {"uncommitted": true, "skip": [], "swarm": 0},
            "fixes": {"auto": true, "timeout_minutes": 30.0},
            "runs_on": {"review": "claude", "ask": "claude", "poll": "claude", "rewrite_places": "claude", "swarm": "claude"},
            "programs": {"slack_poll": "slackdump", "slack_search": "sqlite3"},
        })
    );
}

#[test]
fn without_a_config_file_whooper_runs_on_its_defaults_and_polls_once_a_save_gives_its_login() {
    let w = Whooper::new();
    fs::remove_file(&w.config).unwrap();
    let got = settings(&w);
    assert_eq!(
        got["schedule"],
        json!({"interval_minutes": 15, "start": "10:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"]})
    );
    assert_eq!(got["review"]["timeout_minutes"], 45);
    assert_eq!(got.get("user"), None);
    let blocker = |id: &str, title: &str| json!({"id": id, "title": title, "dot": "error", "route": "/settings", "action": null});
    let model = blocker(
        "no_review_model",
        "Choose a review model for Claude Code in Settings",
    );
    assert_eq!(
        w.status()["blockers"],
        json!([
            blocker("no_github_login", "Set your GitHub login in Settings"),
            model
        ])
    );
    assert!(refused(&w, &["check"]).contains("set your GitHub login in Settings"));
    let log = w.root().join("log");
    let _run = w.start(&["run"], &log);
    wait_for("whooper run to wait for the login", || {
        fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("waiting for your GitHub login in Settings")
    });
    assert!(!w.state.join("next-check").exists());
    // The first save makes the file. Tomorrow alone, so whooper run sets its next round and starts none.
    w.ok(&[
        "settings",
        "set",
        r#"{"user": {"github_login": "sam-example"}}"#,
    ]);
    assert_eq!(config_text(&w), "[user]\ngithub_login = \"sam-example\"\n");
    let tomorrow = (jiff::Zoned::now().weekday().to_monday_zero_offset() + 1) % 7;
    let day = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][tomorrow as usize];
    let days = json!({"schedule": {"days": [day]}});
    w.ok(&["settings", "set", &days.to_string()]);
    assert_eq!(w.status()["blockers"], json!([model]));
    wait_for("whooper run to set its next round", || {
        w.state.join("next-check").exists()
    });
}

#[test]
fn fixes_auto_defaults_on_and_reads_false() {
    let w = Whooper::new();
    use_config(&w, &plain_config());
    assert_eq!(settings(&w)["fixes"]["auto"], true);
    use_config(&w, &format!("{}\n[fixes]\nauto = false\n", plain_config()));
    w.ok(&["status"]);
    assert_eq!(
        settings(&w)["fixes"],
        json!({"auto": false, "timeout_minutes": 30.0})
    );
    use_config(
        &w,
        &format!("{}\n[fixes]\nauto = \"yes\"\n", plain_config()),
    );
    assert_eq!(
        refused(&w, &["status"]),
        format!("whooper: [fixes] auto takes true or false{}", see(&w))
    );
}

/// What the settings form shows for a job that runs on the AI above.
const SAME: &str = "Same as above";

#[test]
fn a_config_without_ai_or_jobs_runs_every_job_on_claude_code() {
    let w = Whooper::new();
    use_config(
        &w,
        &CONFIG.replacen("[jobs]\nreview = \"claude\"\npoll = \"claude\"\n", "", 1),
    );
    w.ok(&["status"]);
    let got = settings(&w);
    assert_eq!(
        got["ai"],
        json!({"use": "Claude Code", "advanced": {"review": SAME, "ask": SAME, "poll": SAME, "rewrite_places": SAME, "swarm": SAME}})
    );
    assert_eq!(
        got["runs_on"],
        json!({"review": "claude", "ask": "claude", "poll": "claude", "rewrite_places": "claude", "swarm": "claude"})
    );
}

#[test]
fn a_jobs_ai_is_optional_and_takes_only_an_ai_whooper_can_run() {
    let w = Whooper::new();
    w.ok(&[
        "settings",
        "set",
        r#"{"ai": {"advanced": {"ask": "Devin"}}}"#,
    ]);
    assert!(
        config_text(&w)
            .contains("[jobs]\nreview = \"claude\"\npoll = \"claude\"\nask = \"devin\"\n")
    );
    assert_eq!(settings(&w)["ai"]["advanced"]["ask"], "Devin");
    assert_eq!(settings(&w)["runs_on"]["ask"], "devin");
    w.set_config("ask = \"devin\"", "ask = \"gpt\"");
    assert_eq!(
        refused(&w, &["status"]),
        format!(
            "whooper: [jobs] ask names 'gpt', which Whooper cannot run; it takes claude, devin, or codex{}",
            see(&w)
        )
    );
    w.set_config("ask = \"gpt\"", "ask = \"devin\"");
    assert!(
        refused(
            &w,
            &["settings", "set", r#"{"ai": {"advanced": {"ask": "gpt"}}}"#]
        )
        .contains("\"gpt\"")
    );
    // Same as above takes the job's line out, so the job runs on the AI above.
    w.ok(&[
        "settings",
        "set",
        r#"{"ai": {"advanced": {"ask": "Same as above"}}}"#,
    ]);
    assert!(!config_text(&w).contains("ask = "));
    assert_eq!(settings(&w)["ai"]["advanced"]["ask"], SAME);
}

#[test]
fn a_key_whooper_doesnt_read_stops_every_command_naming_it_and_the_file() {
    // A key an older Whooper read, such as the removed summary job or [review] parallel, fails loudly
    // rather than reading as unset, which would run on the default instead of what it said.
    let w = Whooper::new();
    w.set_config(
        "poll = \"claude\"\n",
        "poll = \"claude\"\nsummary = \"claude\"\n",
    );
    let out = w.run(&["status"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        said.contains(&format!(
            "whooper: {} has [jobs] summary, which is no setting Whooper reads; delete it",
            w.config.display()
        )),
        "{said}"
    );
    w.set_config("summary = \"claude\"\n", "");
    w.set_config("[review]\n", "[review]\nparallel = 1\n");
    let out = w.run(&["status"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        said.contains("has [review] parallel, which is no setting"),
        "{said}"
    );
    // Settings can't save one, and a save to a config that holds one fails too, writing nothing.
    let before = config_text(&w);
    let out = w.run(&["settings", "set", r#"{"review": {"sessions": 1}}"#]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("has [review] parallel"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(config_text(&w), before);
    w.set_config("parallel = 1\n", "");
    let out = w.run(&["settings", "set", r#"{"review": {"parallel": 1}}"#]);
    assert!(!out.status.success());
    assert!(!config_text(&w).contains("parallel = 1"));
    w.ok(&["status"]);
}

#[test]
fn each_time_limit_whooper_cannot_keep_stops_every_command() {
    let w = Whooper::new();
    let review = "whooper: [review] timeout_minutes takes a number of minutes from 0.05 to 100000";
    let poll = "whooper: [poll] timeout_minutes takes a whole number of minutes, at least 5";
    let ask = "whooper: [ask] timeout_minutes takes a number of minutes above 0, at most 60";
    let mut cases: Vec<(String, Option<&str>)> = vec![];
    for value in [
        "0", "0.0", "0.04", "-5", "100001", "inf", "nan", "\"45\"", "true",
    ] {
        cases.push((
            CONFIG.replacen(
                "timeout_minutes = 45",
                &format!("timeout_minutes = {value}"),
                1,
            ),
            Some(review),
        ));
    }
    cases.push((CONFIG.replacen("timeout_minutes = 45\n", "", 1), None));
    for value in ["1", "45.0", "1.5", "0.05", "2000", "100000"] {
        cases.push((
            CONFIG.replacen(
                "timeout_minutes = 45",
                &format!("timeout_minutes = {value}"),
                1,
            ),
            None,
        ));
    }
    for value in ["7.0", "3", "4.0", "7.5", "\"7\"", "true"] {
        cases.push((
            format!("{CONFIG}\n[poll]\ntimeout_minutes = {value}\n"),
            Some(poll),
        ));
    }
    cases.push((format!("{CONFIG}\n[poll]\ntimeout_minutes = 7\n"), None));
    // Past 60 minutes, Prompting Time's limit on the ask action, 5400 s, could kill the action
    // before it stops its agent.
    for value in ["0", "60.5", "\"7\"", "true"] {
        cases.push((
            format!("{CONFIG}\n[ask]\ntimeout_minutes = {value}\n"),
            Some(ask),
        ));
    }
    for value in ["7", "2.5", "60"] {
        cases.push((
            format!("{CONFIG}\n[ask]\ntimeout_minutes = {value}\n"),
            None,
        ));
    }
    for (text, why) in cases {
        use_config(&w, &text);
        match why {
            Some(why) => assert_eq!(
                refused(&w, &["status"]),
                format!("{why}{}", see(&w)),
                "{text}"
            ),
            None => {
                w.ok(&["status"]);
            }
        }
    }
}

#[test]
fn the_limits_a_config_sets_are_the_ones_settings_reads() {
    let w = Whooper::new();
    assert_eq!(settings(&w)["poll"]["timeout_minutes"], 10);
    assert_eq!(settings(&w)["ask"]["timeout_minutes"], 30);
    use_config(
        &w,
        &format!("{CONFIG}\n[poll]\ntimeout_minutes = 7\n[ask]\ntimeout_minutes = 2.5\n"),
    );
    assert_eq!(settings(&w)["poll"]["timeout_minutes"], 7);
    assert_eq!(settings(&w)["ask"]["timeout_minutes"], 2.5);
}

#[test]
fn set_refuses_a_save_that_leaves_a_time_limit_whooper_refuses_to_start_on() {
    let w = Whooper::new();
    let review = "[review] timeout_minutes takes a number of minutes from 0.05 to 100000";
    for (old, new, why) in [
        ("timeout_minutes = 45 ", "timeout_minutes = 0.04 ", review),
        ("timeout_minutes = 45 ", "timeout_minutes = 0 ", review),
        ("timeout_minutes = 45 ", "timeout_minutes = \"45\" ", review),
        ("timeout_minutes = 45 ", "timeout_minutes = true ", review),
        (
            "timeout_minutes = 10 ",
            "timeout_minutes = 3 ",
            "[poll] timeout_minutes takes a whole number of minutes, at least 5",
        ),
        (
            ASK_LINE,
            "timeout_minutes = 0               # whooper-ask",
            "[ask] timeout_minutes takes a number of minutes above 0, at most 60",
        ),
        // So long its seconds don't fit a Duration, which would end every conversation's host.
        (
            "provider_idle_minutes = 15 ",
            "provider_idle_minutes = 1e18 ",
            "[ask] provider_idle_minutes takes a number of minutes above 0, at most 1440 (a day)",
        ),
        (
            "provider_idle_minutes = 15 ",
            "provider_idle_minutes = 0 ",
            "[ask] provider_idle_minutes takes a number of minutes above 0, at most 1440 (a day)",
        ),
    ] {
        let edited = example().replacen(old, new, 1);
        assert_ne!(edited, example());
        use_config(&w, &edited);
        let save = refused(
            &w,
            &[
                "settings",
                "set",
                r#"{"schedule": {"interval_minutes": 30}}"#,
            ],
        );
        assert_eq!(save, format!("whooper: {why}{}", see(&w)));
        assert_eq!(refused(&w, &["status"]), save);
        assert_eq!(config_text(&w), edited);
        assert_eq!(config_folder(&w), ["config.toml", "notes.md", "notify.sh"]);
    }
}

#[test]
fn get_reads_a_review_limit_whooper_refuses_and_a_save_that_fixes_it_goes_through() {
    let w = Whooper::new();
    for (bad, read) in [
        ("1.5", json!(1.5)),
        ("0", json!(0)),
        ("\"45\"", json!("45")),
    ] {
        use_config(
            &w,
            &example().replacen(
                "timeout_minutes = 45 ",
                &format!("timeout_minutes = {bad} "),
                1,
            ),
        );
        assert_eq!(settings(&w)["review"]["timeout_minutes"], read);
        w.ok(&["settings", "set", r#"{"review": {"timeout_minutes": 30}}"#]);
        assert_eq!(
            config_text(&w),
            example().replacen("timeout_minutes = 45 ", "timeout_minutes = 30 ", 1)
        );
    }
}

#[test]
fn set_rewrites_a_line_whose_value_equals_the_saved_one_but_has_another_type() {
    let w = Whooper::new();
    for (line, edited, values, saved) in [
        (
            "interval_minutes = 15\n",
            "interval_minutes = true\n",
            r#"{"schedule": {"interval_minutes": 1}}"#,
            "interval_minutes = 1\n",
        ),
        (
            "timeout_minutes = 45 ",
            "timeout_minutes = true ",
            r#"{"review": {"timeout_minutes": 1}}"#,
            "timeout_minutes = 1 ",
        ),
    ] {
        use_config(&w, &example().replacen(line, edited, 1));
        w.ok(&["settings", "set", values]);
        assert_eq!(config_text(&w), example().replacen(line, saved, 1));
    }
}

#[test]
fn a_whole_number_sent_as_a_float_is_refused() {
    let w = Whooper::new();
    for (values, place) in [
        (
            r#"{"review": {"timeout_minutes": 45.0}}"#,
            "settings.review.timeout_minutes",
        ),
        (
            r#"{"schedule": {"interval_minutes": 20.0}}"#,
            "settings.schedule.interval_minutes",
        ),
    ] {
        use_config(&w, &example());
        assert!(refused(&w, &["settings", "set", values]).contains(place));
        assert_eq!(config_text(&w), example());
    }
}

#[test]
fn a_save_takes_the_ask_limits_whooper_ask_starts_on_and_refuses_the_rest() {
    let w = Whooper::new();
    for (text, works) in [
        ("2.5", true),
        ("0.05", true),
        ("15", true),
        ("60", true),
        ("0", false),
        ("61", false),
        ("-1", false),
        ("true", false),
        ("\"7\"", false),
    ] {
        use_config(&w, &example());
        let values = format!(r#"{{"ask": {{"timeout_minutes": {text}}}}}"#);
        let edited = example().replacen(ASK_LINE, &ASK_LINE.replace("30 ", &format!("{text} ")), 1);
        if works {
            w.ok(&["settings", "set", &values]);
            assert_eq!(config_text(&w), edited);
            w.ok(&["status"]);
        } else {
            refused(&w, &["settings", "set", &values]);
            assert_eq!(config_text(&w), example());
            use_config(&w, &edited);
            refused(&w, &["status"]);
        }
    }
}

#[test]
fn a_save_takes_1_to_8_reviews_at_once_and_every_command_refuses_the_rest() {
    let w = Whooper::new();
    let line = "local_parallel = 3                 # how many";
    for (text, works) in [
        ("1", true),
        ("8", true),
        ("0", false),
        ("9", false),
        ("2.0", false),
    ] {
        use_config(&w, &example());
        let values = format!(r#"{{"review": {{"local_parallel": {text}}}}}"#);
        let edited = example().replacen(line, &line.replace("3 ", &format!("{text} ")), 1);
        if works {
            w.ok(&["settings", "set", &values]);
            assert_eq!(config_text(&w), edited);
            assert_eq!(
                settings(&w)["review"]["local_parallel"],
                text.parse::<i64>().unwrap()
            );
        } else {
            refused(&w, &["settings", "set", &values]);
            assert_eq!(config_text(&w), example());
            use_config(&w, &edited);
            assert!(
                refused(&w, &["status"]).contains(
                    "[review] local_parallel takes a whole number of reviews from 1 to 8"
                ),
                "{text}"
            );
        }
    }
}

#[test]
fn set_changes_only_the_given_line_and_keeps_every_comment() {
    let w = Whooper::new();
    for (values, old, new) in [
        (
            r#"{"schedule": {"interval_minutes": 30}}"#,
            "interval_minutes = 15\n",
            "interval_minutes = 30\n",
        ),
        // The changed line keeps its own comment too.
        (
            r#"{"poll": {"timeout_minutes": 5}}"#,
            "timeout_minutes = 10 ",
            "timeout_minutes = 5 ",
        ),
        (
            r#"{"ask": {"timeout_minutes": 15}}"#,
            "timeout_minutes = 10               # whooper-ask",
            "timeout_minutes = 15               # whooper-ask",
        ),
    ] {
        // [poll] and [ask] each get the line timeout_minutes = 10, and a change to one keeps the other.
        let start = example().replacen(ASK_LINE, &ASK_LINE.replace("30 ", "10 "), 1);
        use_config(&w, &start);
        w.ok(&["settings", "set", values]);
        assert_eq!(config_text(&w), start.replacen(old, new, 1));
    }
}

#[test]
fn a_claude_budget_is_optional_and_can_be_set() {
    // With no budget_usd, as in the example config, a Claude review has no spending limit.
    let w = Whooper::new();
    use_config(&w, &example());
    assert!(settings(&w)["agents"]["claude"].get("budget_usd").is_none());
    w.ok(&[
        "settings",
        "set",
        r#"{"agents": {"claude": {"budget_usd": 7.5}}}"#,
    ]);
    assert_eq!(settings(&w)["agents"]["claude"]["budget_usd"], 7.5);
}

#[test]
fn two_saves_at_once_both_change_the_file() {
    // Prompting Time's settings form saves the schedule while a terminal saves the ask limit.
    let w = Whooper::new();
    for _ in 0..5 {
        use_config(&w, &example());
        let mut form = w
            .command(&[
                "settings",
                "set",
                r#"{"schedule": {"interval_minutes": 30}}"#,
            ])
            .spawn_locked()
            .unwrap();
        let mut terminal = w
            .command(&["settings", "set", r#"{"ask": {"timeout_minutes": 15}}"#])
            .spawn_locked()
            .unwrap();
        assert!(form.wait().unwrap().success());
        assert!(terminal.wait().unwrap().success());
        let saved = example()
            .replacen("interval_minutes = 15\n", "interval_minutes = 30\n", 1)
            .replacen(ASK_LINE, &ASK_LINE.replace("30 ", "15 "), 1);
        assert_eq!(config_text(&w), saved);
    }
}

#[test]
fn set_adds_a_missing_table() {
    let w = Whooper::new();
    use_config(&w, &plain_config());
    w.ok(&[
        "settings",
        "set",
        r#"{"schedule": {"interval_minutes": 30}}"#,
    ]);
    assert_eq!(
        config_text(&w),
        format!("{}\n[schedule]\ninterval_minutes = 30\n", plain_config())
    );
    assert_eq!(
        settings(&w)["schedule"],
        json!({"interval_minutes": 30, "start": "10:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"]})
    );
}

#[test]
fn saving_every_value_get_printed_changes_nothing() {
    // A form may send back every field, and rewriting an unchanged value could reformat its line.
    let w = Whooper::new();
    let text = example().replacen(
        "days = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"]",
        "days = [\n  \"mon\",  # standup\n  \"tue\", \"wed\", \"thu\", \"fri\",\n]",
        1,
    );
    use_config(&w, &text);
    let values = w.ok(&["settings", "get"]);
    w.ok(&["settings", "set", &values]);
    assert_eq!(config_text(&w), text);
}

#[test]
fn bad_values_are_rejected_and_leave_the_file_unchanged() {
    let w = Whooper::new();
    for (text, why) in [
        (
            r#"{"schedule": {"interval_minutes": 0}}"#,
            "interval_minutes is below 1",
        ),
        (
            r#"{"schedule": {"interval_minutes": "30"}}"#,
            "interval_minutes is not of type integer",
        ),
        // A poll takes 2 to 3 minutes, so a shorter limit would stop every poll.
        (
            r#"{"poll": {"timeout_minutes": 4}}"#,
            "timeout_minutes is below 5",
        ),
        (
            r#"{"ask": {"timeout_minutes": 0}}"#,
            "settings.ask.timeout_minutes is not above 0",
        ),
        (
            r#"{"review": {"timeout_minutes": 1.5}}"#,
            "settings.review.timeout_minutes is not of type integer",
        ),
        (
            r#"{"agents": {"claude": {"budget_usd": 0}}}"#,
            "budget_usd is below 1",
        ),
        (r#"{"schedule": {"interval": 30}}"#, "unexpected interval"),
        (
            r#"{"slack": {"ask_channel": "C0000000009"}}"#,
            "unexpected slack",
        ),
        (r#"{"schedule": {"days": ["mon", "tues"]}}"#, "\"tues\""),
        (r#"{"ai": {"use": "nobody"}}"#, "\"nobody\""),
        (r#"{"jobs": {"review": "claude"}}"#, "unexpected jobs"),
        (
            r#"{"schedule": {"start": "18:00", "end": "10:00"}}"#,
            "an end after its start",
        ),
        // The config's start is 10:00, and the check reads the config as it would be saved.
        (
            r#"{"schedule": {"end": "09:00"}}"#,
            "an end after its start",
        ),
        (r#"{"schedule": {"start": "9:30am"}}"#, "24-hour time"),
        (
            r#"{"user": {"github_login": "sam example"}}"#,
            "does not match",
        ),
        (
            r#"{"user": {"github_login": "sam-example-sam-example-sam-example-same"}}"#,
            "does not match",
        ),
        (r#"{"schedule": {interval_minutes: 30}}"#, "not JSON"),
    ] {
        use_config(&w, &example());
        let why_printed = refused(&w, &["settings", "set", text]);
        assert!(why_printed.contains(why), "{text}: {why_printed}");
        assert_eq!(config_text(&w), example());
        assert_eq!(config_folder(&w), ["config.toml", "notes.md", "notify.sh"]);
    }
}

#[test]
fn set_runs_the_jobs_check_on_the_config_as_it_would_be_saved() {
    let w = Whooper::new();
    let broken = example().replacen(
        "ai = \"devin\"",
        "ai = \"devin\"\n\n[jobs]\nreview = \"nobody\"",
        1,
    );
    use_config(&w, &broken);
    assert!(
        refused(
            &w,
            &[
                "settings",
                "set",
                r#"{"schedule": {"interval_minutes": 30}}"#
            ]
        )
        .contains("[jobs] review names 'nobody', which Whooper cannot run")
    );
    assert_eq!(config_text(&w), broken);
    w.ok(&[
        "settings",
        "set",
        r#"{"ai": {"advanced": {"review": "Claude Code"}}}"#,
    ]);
    assert_eq!(
        config_text(&w),
        broken.replacen("review = \"nobody\"", "review = \"claude\"", 1)
    );
}

#[test]
fn set_writes_through_a_link_and_keeps_the_files_mode() {
    // A config kept in a dotfiles folder is often a link to it.
    let w = Whooper::new();
    use_config(&w, &example());
    let target: PathBuf = w.config.with_file_name("dotfiles-config.toml");
    fs::rename(&w.config, &target).unwrap();
    std::os::unix::fs::symlink(&target, &w.config).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    w.ok(&[
        "settings",
        "set",
        r#"{"schedule": {"interval_minutes": 30}}"#,
    ]);
    assert!(
        fs::symlink_metadata(&w.config)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        example().replacen("interval_minutes = 15\n", "interval_minutes = 30\n", 1)
    );
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
fn a_failed_write_leaves_the_old_file_and_no_temporary_file() {
    let w = Whooper::new();
    use_config(&w, &example());
    // A file size limit of 0 fails the write after the temporary file exists, as a full disk would. A
    // read-only folder can't stand in: root, which a review on a provider runs the tests as, writes
    // there anyway.
    let mut settings = w.command(&[
        "settings",
        "set",
        r#"{"schedule": {"interval_minutes": 30}}"#,
    ]);
    unsafe {
        settings.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: libc::RLIM_INFINITY,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &none) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = settings.output_locked().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
    assert!(err(&out).contains("/config/.config.toml."), "{}", err(&out));
    assert_eq!(config_text(&w), example());
    assert_eq!(config_folder(&w), ["config.toml", "notes.md", "notify.sh"]);
}

#[test]
fn settings_refuses_other_arguments_with_its_usage() {
    let w = Whooper::new();
    assert_eq!(
        refused(&w, &["settings", "put"]),
        "usage: whooper settings get | set <json>"
    );
}
