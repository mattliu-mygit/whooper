//! Black-box tests of what whooper ask refuses before it starts an Ask conversation, about a finished
//! Claude review of example-org/example-repo#12, and of the claude review run's arguments. The
//! conversations themselves are tested in ask_chat.rs, and the swarm's and a capture's in jobs.rs.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use eevee_os::spawn::Spawn;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";
const QUESTION: &str = "Why is it bad to have invisible characters?";

fn finding_of(id: Value, title: &str) -> Value {
    json!({"id": id, "path": "README.md", "line": 3, "side": "RIGHT", "title": title,
           "draft": "**nit:** Line 3 has a zero-width space.", "kind": "nit"})
}

struct Ask {
    w: Whooper,
    run: PathBuf,
}

impl Ask {
    fn new() -> Ask {
        let w = Whooper::new();
        fs::write(
            w.fakes.join("answer"),
            "They hide a change from the reader.",
        )
        .unwrap();
        w.fake(
            "claude",
            r#"fakes="${0%/*}"
printf '%s\n' "$@" > "$fakes/args"
pwd > "$fakes/cwd"
ls -A > "$fakes/files"
env > "$fakes/env"
command -v ask-read > "$fakes/ask-read-path"
ask-read > "$fakes/ask-read-out" 2>&1
answer=$(cat "$fakes/answer")
printf '{"type": "result", "subtype": "success", "result": "%s"}\n' "$answer""#,
        );
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("run.json"),
            json!({"repo": "example-org/example-repo", "pr": 12, "head_sha": "h1",
            "run_id": RUN_ID, "agent": "claude"})
            .to_string(),
        )
        .unwrap();
        fs::write(
            run.join("findings.json"),
            json!({"status": "reviewed", "skip_reason": "",
            "approval": {"verdict": "look_first", "reason": "Finding 1 needs the author."},
            "findings": [finding_of(json!("1"), "Bad JSON now returns 500"),
                         finding_of(json!("2"), "Invisible characters in the setup steps")]})
            .to_string(),
        )
        .unwrap();
        for name in [
            "log.md",
            "github.json",
            "diff.patch",
            "transcript.jsonl",
            "prompt.md",
            "stderr.log",
        ] {
            fs::write(run.join(name), format!("the review's {name}")).unwrap();
        }
        Ask { w, run }
    }

    fn ask(&self, args: &[&str]) -> Output {
        let mut all = vec!["ask"];
        all.extend(args);
        self.w.run(&all)
    }
}

fn text(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn ask_refuses_a_run_or_finding_it_cannot_ask_about() {
    let a = Ask::new();
    for (args, why) in [
        (
            vec!["20310101T000000Z-1", QUESTION],
            "no run 20310101T000000Z-1",
        ),
        (vec![RUN_ID], "usage: whooper ask"),
        (
            vec![RUN_ID, QUESTION, "--finding", "9"],
            "has no finding 9; its findings are 1, 2",
        ),
    ] {
        let out = a.ask(&args);
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out).2.contains(why), "{args:?}: {}", text(&out).2);
    }
    assert!(!a.run.join("asks").exists());
}

#[test]
fn ask_refuses_a_finding_when_findings_json_holds_none_it_can_read_or_gives_ids_as_numbers() {
    let a = Ask::new();
    for (content, why) in [
        (
            "".to_string(),
            "its findings.json holds no findings Whooper can read",
        ),
        (
            "{}".to_string(),
            "its findings.json holds no findings Whooper can read",
        ),
        (json!({"findings": []}).to_string(), "its findings are none"),
        (
            json!({"findings": [finding_of(json!(1), "a"), finding_of(json!(2), "b")]}).to_string(),
            "its findings are 1, 2",
        ),
    ] {
        fs::write(a.run.join("findings.json"), &content).unwrap();
        let out = a.ask(&[RUN_ID, QUESTION, "--finding", "1"]);
        let (code, stdout, stderr) = text(&out);
        assert_eq!((code, stdout), (Some(1), String::new()));
        assert!(
            stderr.contains(&format!("whooper-ask: the run has no finding 1; {why}\n")),
            "{content}: {stderr}"
        );
    }
    assert!(!a.run.join("asks").exists());
}

#[test]
fn a_lock_whose_process_is_another_program_does_not_stop_an_ask_but_a_live_review_does() {
    let a = Ask::new();
    let lock = a.w.state.join("locks/example-org-example-repo-12");
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn_locked()
        .unwrap();
    a.w.hold(&lock, other.id());
    fs::write(lock.join("run_id"), format!("{RUN_ID}\n")).unwrap();
    assert_eq!(a.ask(&[RUN_ID, QUESTION]).status.code(), Some(0));
    other.kill().unwrap();
    other.wait().unwrap();
    let mut holder = a.w.holder("whooper-review");
    a.w.hold(&lock, holder.id());
    let out = a.ask(&[RUN_ID, QUESTION]);
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!((text(&out).0, text(&out).1), (Some(1), String::new()));
    assert!(text(&out).2.contains(&format!(
        "the review is still running, in process {}; ask again once it ends",
        holder.id()
    )));
}

#[test]
fn an_ask_finds_its_running_review_by_run_id_whatever_its_lock_is_named() {
    let a = Ask::new();
    // A lock under a name this version doesn't build, such as an earlier version's for local work.
    let lock = a.w.state.join("locks/example-org-example-repo-local-main");
    let mut holder = a.w.holder("whooper-review");
    a.w.hold(&lock, holder.id());
    fs::write(lock.join("run_id"), format!("{RUN_ID}\n")).unwrap();
    let out = a.ask(&[RUN_ID, QUESTION]);
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(text(&out).0, Some(1), "{}", text(&out).2);
    assert!(text(&out).2.contains("the review is still running"));
}

#[test]
fn a_review_has_no_spending_limit_unless_the_config_sets_one() {
    for (budget, want) in [(true, Some("15")), (false, None)] {
        let w = Whooper::new();
        if !budget {
            w.set_config("budget_usd = 15\n", "");
        }
        let (item, _) = w.pull_request(
            &[("app.go", "package app\n")],
            &[("app.go", "package app\n\nvar X = 1\n")],
        );
        w.fake_claude(&format!(
            "printf '%s\\n' \"$@\" > '{}'",
            w.root().join("args").display()
        ));
        let out = w.run(&["review", item.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let args: Vec<String> = fs::read_to_string(w.root().join("args"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        let at = args.iter().position(|a| a == "--max-budget-usd");
        assert_eq!(at.map(|i| args[i + 1].as_str()), want);
        assert_eq!(model(&args, "--model"), "review-model");
    }
}

#[test]
fn a_review_runs_on_review_model_even_when_ask_model_names_another() {
    for agent in ["claude", "devin"] {
        let w = Whooper::new();
        w.set_config(
            &format!("[agents.{agent}]\n"),
            &format!("[agents.{agent}]\nask_model = \"ask-model\"\n"),
        );
        w.set_config("review = \"claude\"", &format!("review = \"{agent}\""));
        let (item, _) = w.pull_request(
            &[("app.go", "package app\n")],
            &[("app.go", "package app\n\nvar X = 1\n")],
        );
        let record = format!(
            "printf '%s\\n' \"$@\" > '{}'",
            w.root().join("args").display()
        );
        if agent == "claude" {
            w.fake_claude(&record);
        } else {
            let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
                "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
            fs::write(w.fakes.join("findings.json"), findings.to_string()).unwrap();
            w.fake(
                "devin",
                &format!(
                    r#"f="${{0%/*}}"
if [ "$1" = rm ]; then exit 0; fi
{record}
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
cp "$f/findings.json" "$WHOOPER_RUN/findings.json"
echo '{{"session_id": "s", "steps": []}}' > "$export""#
                ),
            );
        }
        let out = w.run(&["review", item.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{agent}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let args: Vec<String> = fs::read_to_string(w.root().join("args"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        let want = if agent == "claude" {
            "review-model"
        } else {
            "devin-review-model"
        };
        assert_eq!(model(&args, "--model"), want, "{agent}");
    }
}

#[test]
fn a_review_stopped_before_it_wrote_run_json_is_asked_about_on_the_configs_ask_agent() {
    let a = Ask::new();
    let stopped = a.run.parent().unwrap().join("20310727T020000Z-12");
    let name = stopped.file_name().unwrap().to_str().unwrap().to_string();
    // While whooper review fetches, the run directory has neither run.json nor failure.txt.
    fs::create_dir_all(&stopped).unwrap();
    let fetching = a.ask(&[&name, "Why did this review fail?"]);
    assert_eq!(fetching.status.code(), Some(1));
    assert!(
        text(&fetching).2.contains(&format!("no run {name}")),
        "{}",
        text(&fetching).2
    );
    // The fetch failed, so whooper review saved why before it wrote run.json, and no agent ran. The
    // agent the config's [jobs] ask names answers: Devin, whose fake writes the answer.
    fs::write(
        stopped.join("failure.txt"),
        "the review stopped at an unexpected error; see whooper review's error output\n",
    )
    .unwrap();
    let config = fs::read_to_string(&a.w.config).unwrap();
    fs::write(
        &a.w.config,
        config.replace(
            "review = \"claude\"",
            "review = \"claude\"\nask = \"devin\"",
        ),
    )
    .unwrap();
    // Its conversation, which ran on no provider, is a chat (src/ask_chat.rs), on that agent.
    let chat_agents = || -> Vec<Value> {
        let shown: Value = serde_json::from_str(&a.w.ok(&["show", &name, "--asks"])).unwrap();
        shown["chats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["agent"].clone())
            .collect()
    };
    let out = a.ask(&[&name, "Why did this review fail?"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out).2);
    assert_eq!(chat_agents(), [json!("devin")]);
    // A run.json left empty or cut short records no agent either.
    for (n, run_json) in [(2, ""), (3, r#"{"repo": "example-org/exa"#)] {
        fs::write(stopped.join("run.json"), run_json).unwrap();
        let out = a.ask(&[&name, "Why did this review fail?"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out).2);
        assert_eq!(chat_agents().len(), n);
        assert_eq!(chat_agents()[n - 1], "devin");
    }
}

impl Ask {}

#[test]
fn show_asks_refuses_a_run_it_does_not_have() {
    let a = Ask::new();
    let out = a.w.run(&["show", "20310727T010246Z-99", "--asks"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out).2.contains("no run 20310727T010246Z-99"),
        "{}",
        text(&out).2
    );
}

impl Ask {}

/// The value a run's arguments join to flag, as eevee passes it: `--model=<model>`.
fn model(args: &[String], flag: &str) -> String {
    let prefix = format!("{flag}=");
    args.iter()
        .find_map(|a| a.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no {prefix} in {args:?}"))
        .to_string()
}

impl Ask {}
