//! Reviews on a provider (src/review/env_place.rs): eevee's config names a provider for
//! `[whooper] review`, and the repo's environment file says how to make its environments. Whooper
//! prepares one setup environment (the checkouts and the repo's setup command, with the setup's
//! secrets), snapshots /workspace, deletes it, and runs each agent step in an environment of its own
//! from that snapshot, after the repo's start command, reading GitHub through a bridge to its broker.
//!
//! The provider is whooper-fake-provider, which runs each environment as a folder on this Mac, under
//! $FAKE_PROVIDER_ROOT, and records every message in provider.log. Its commands see this Mac's paths,
//! so a stand-in finds the environment's /workspace at $FAKE_PROVIDER_ROOT/workspace. PATH holds only
//! the stand-ins and /usr/bin:/bin.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;

const REPO: &str = "sample-org/plain-repo";

/// The value of the setup's own secret, which only the setup environment may hold.
const SETUP_SECRET: &str = "setup-only-5ecret-9417";

/// The value of Claude's login secret, which the review's environments hold.
const CLAUDE_SECRET: &str = "claude-login-5ecret-2203";

/// A Whooper whose reviews run on the fake provider, with PR 12 to review.
struct OnProvider {
    w: Whooper,
    item: PathBuf,
}

impl OnProvider {
    /// Whooper with eevee's config naming the fake provider for reviews and, unless environment is
    /// None, the repo's environment file holding it.
    fn new(environment: Option<Value>) -> OnProvider {
        let w = Whooper::new();
        let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
        fs::write(
            w.root().join("eevee.toml"),
            format!(
                "[providers.fake]\ncommand = [\"{}\"]\n\n[whooper]\nreview = \"fake\"\n",
                env!("CARGO_BIN_EXE_whooper-fake-provider")
            ),
        )
        .unwrap();
        if let Some(environment) = environment {
            fs::write(
                w.config.parent().unwrap().join("env.json"),
                environment.to_string(),
            )
            .unwrap();
            w.set_config(
                "[repos.\"sample-org/plain-repo\"]\n",
                "[repos.\"sample-org/plain-repo\"]\nenvironment = \"env.json\"\n",
            );
        }
        OnProvider { w, item }
    }

    fn command(&self) -> std::process::Command {
        let root = self.w.root();
        let mut command = self.w.command(&["review", self.item.to_str().unwrap()]);
        command
            .env("PATH", format!("{}:/usr/bin:/bin", self.w.fakes.display()))
            .env("EEVEE_CONFIG", root.join("eevee.toml"))
            .env("FAKE_PROVIDER_STATE", root.join("provider"))
            .env("FAKE_PROVIDER_LOG", root.join("provider.log"))
            .env(
                "FAKE_PROVIDER_SECRET_CLAUDE_CODE_OAUTH_TOKEN",
                CLAUDE_SECRET,
            )
            .env("FAKE_PROVIDER_SECRET_GITHUB_READ_TOKEN", SETUP_SECRET);
        command
    }

    fn review(&self) -> Output {
        self.command().output().unwrap()
    }

    /// Every message whooper sent the provider, or the provider sent back, as JSON.
    fn messages(&self) -> Vec<(char, Value)> {
        fs::read_to_string(self.w.root().join("provider.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let (way, message) = line.split_at(2);
                (
                    way.chars().next().unwrap(),
                    serde_json::from_str(message).unwrap(),
                )
            })
            .collect()
    }

    /// The params of each request whooper sent with method.
    fn sent(&self, method: &str) -> Vec<Value> {
        self.messages()
            .into_iter()
            .filter(|(way, m)| *way == '>' && m["method"] == method)
            .map(|(_, m)| m["params"].clone())
            .collect()
    }

    /// The environments and snapshots the fake provider still holds.
    fn left(&self) -> (Vec<String>, Vec<String>) {
        let names = |folder: &str| -> Vec<String> {
            fs::read_dir(self.w.root().join("provider").join(folder))
                .map(|entries| {
                    entries
                        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        (names("envs"), names("snapshots"))
    }
}

/// An environment file with image, setup, and start, whose setup gets the setup secret and reaches
/// the Go module proxy, and whose review environments reach nothing more than the agent's service.
fn environment(setup: &str, start: &str) -> Value {
    json!({
        "image": "registry.example.com/whooper-review:1",
        "setup": setup,
        "setup_secrets": ["GITHUB_READ_TOKEN"],
        "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org"]},
        "start": start,
        "review_network": {"mode": "off"},
    })
}

/// Has claude answer the review run, after running review, a line of sh run in the environment;
/// its overview and log go in the run directory there, as the prompt says.
fn agent(w: &Whooper, review: &str) {
    w.fake_claude(&format!(
        "run=\"$FAKE_PROVIDER_ROOT$WHOOPER_RUN\"; cat > \"${{0%/*}}/prompt-seen\"; {review}\n    echo '# Log' > \"$run/log.md\";"
    ));
}

fn reviewed(out: &Output) -> PathBuf {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

#[test]
fn a_review_on_a_provider_runs_setup_once_and_each_agent_step_from_its_snapshot() {
    let p = OnProvider::new(Some(environment(
        "echo built > deps.txt; echo 'The dependencies are in /workspace/deps.txt.'",
        "true",
    )));
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "cat \"$FAKE_PROVIDER_ROOT/workspace/deps.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD/a.txt\" \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE/a.txt\" > '{fakes}/seen'; git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_HEAD\" diff --stat HEAD \"$(git -C \"$FAKE_PROVIDER_ROOT$WHOOPER_BASE\" rev-parse HEAD)\" > '{fakes}/seen-diff'; cp \"$FAKE_PROVIDER_ROOT$WHOOPER_RUN/diff.patch\" '{fakes}/seen-patch';"
        ),
    );
    let run = reviewed(&p.review());

    // The setup's file, both checkouts, and the run's inputs were there.
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("seen")).unwrap(),
        "built\n2\n1\n"
    );
    assert!(
        fs::read_to_string(p.w.fakes.join("seen-diff"))
            .unwrap()
            .contains("a.txt | 2 +-")
    );
    assert_eq!(
        fs::read(p.w.fakes.join("seen-patch")).unwrap(),
        fs::read(run.join("diff.patch")).unwrap()
    );
    // The prompt names the environment's paths, and what the setup printed.
    let prompt = fs::read_to_string(p.w.fakes.join("prompt-seen")).unwrap();
    assert!(
        prompt.contains("checked out in /workspace/head, the working directory"),
        "{prompt}"
    );
    assert!(
        prompt.contains("checked out in /workspace/base"),
        "{prompt}"
    );
    assert!(prompt.contains("Run directory: /whooper/run."), "{prompt}");
    assert!(
        prompt.contains("The dependencies are in /workspace/deps.txt."),
        "{prompt}"
    );
    assert!(!prompt.contains(&run.display().to_string()), "{prompt}");

    // The findings and the log came back.
    assert_eq!(
        read_json(&run.join("findings.json"))["approval"]["verdict"],
        "approve_once_ci_passes"
    );
    assert_eq!(fs::read_to_string(run.join("log.md")).unwrap(), "# Log\n");

    // One setup environment, snapshotted, and one environment for the agent step, from the snapshot.
    let created = p.sent("create");
    assert_eq!(created.len(), 2, "{created:?}");
    let run_id = run.file_name().unwrap().to_str().unwrap();
    let (setup, step) = (&created[0], &created[1]);
    assert_eq!(setup["from_snapshot"], Value::Null);
    assert_eq!(setup["definition"]["workdir"], "/workspace");
    assert_eq!(
        setup["definition"]["image"],
        "registry.example.com/whooper-review:1"
    );
    assert_eq!(
        setup["definition"]["network"],
        json!({"mode": "allow", "hosts": ["proxy.golang.org"]})
    );
    let snapshots = p.sent("snapshot");
    assert_eq!(snapshots.len(), 1);
    let snapshot = p
        .messages()
        .into_iter()
        .find_map(|(way, m)| {
            (way == '<')
                .then(|| m["result"]["snapshot_id"].as_str().map(Value::from))
                .flatten()
        })
        .unwrap();
    assert_eq!(step["from_snapshot"], snapshot);
    for (created, phase) in [(setup, "setup"), (step, "review")] {
        let labels = &created["labels"];
        assert_eq!(labels["product"], "whooper", "{labels}");
        assert_eq!(labels["run"], run_id, "{labels}");
        assert_eq!(labels["phase"], phase, "{labels}");
        assert_eq!(labels["job"], "review", "{labels}");
        assert!(
            labels["owner"]
                .as_str()
                .is_some_and(|o| o.len() >= 8 && o.bytes().all(|b| b.is_ascii_hexdigit())),
            "{labels}"
        );
    }
    assert_eq!(setup["labels"]["owner"], step["labels"]["owner"]);

    // Nothing is left, and run.json says so.
    assert_eq!(p.sent("delete_snapshot").len(), 1);
    assert_eq!(p.left(), (vec![], vec![]));
    let ran = read_json(&run.join("run.json"));
    assert_eq!(
        ran["place"],
        json!({"provider": "fake", "environments": []})
    );
}

#[test]
fn the_setup_secret_reaches_only_the_setup_environment() {
    let root_file = |name: &str| format!("'$WHOOPER_TEST_ROOT/{name}'");
    let p = OnProvider::new(Some(environment(
        &format!(
            "printf %s \"$GITHUB_READ_TOKEN\" > {}",
            root_file("setup-saw")
        ),
        "true",
    )));
    let root = p.w.root().display().to_string();
    // The setup command writes outside the environment, to this test's folder, which it names.
    let env = p.w.config.parent().unwrap().join("env.json");
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root);
    fs::write(&env, text).unwrap();
    agent(
        &p.w,
        &format!(
            "env > '{root}/agent-env'; grep -r -D skip '{SETUP_SECRET}' \"$FAKE_PROVIDER_ROOT/workspace\" \"$FAKE_PROVIDER_ROOT/whooper\" . > '{root}/agent-grep' 2>&1; echo \"grep $?\" >> '{root}/agent-grep';"
        ),
    );
    let run = reviewed(&p.review());
    assert_eq!(
        fs::read_to_string(p.w.root().join("setup-saw")).unwrap(),
        SETUP_SECRET
    );
    let env = fs::read_to_string(p.w.root().join("agent-env")).unwrap();
    assert!(!env.contains(SETUP_SECRET), "{env}");
    assert!(!env.contains("GITHUB_READ_TOKEN"), "{env}");
    assert_eq!(
        fs::read_to_string(p.w.root().join("agent-grep")).unwrap(),
        "grep 1\n"
    );
    let created = p.sent("create");
    assert_eq!(
        created[0]["definition"]["secrets"],
        json!(["GITHUB_READ_TOKEN"])
    );
    assert_eq!(
        created[1]["definition"]["secrets"],
        json!(["CLAUDE_CODE_OAUTH_TOKEN"])
    );
    let log = fs::read_to_string(p.w.root().join("provider.log")).unwrap();
    assert!(!log.contains(SETUP_SECRET));
    assert!(!log.contains(CLAUDE_SECRET));
    for file in fs::read_dir(&run).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            assert!(
                !fs::read_to_string(&path)
                    .unwrap_or_default()
                    .contains(SETUP_SECRET),
                "{}",
                path.display()
            );
        }
    }
}

#[test]
fn the_agent_reads_github_through_the_bridge_and_the_allowlist() {
    let p = OnProvider::new(Some(environment("true", "true")));
    p.w.fake(
        "gh",
        "printf '%s ' \"$@\" >> \"${0%/*}/gh-calls\"; echo >> \"${0%/*}/gh-calls\"\necho \"read $*\"",
    );
    let root = p.w.root().display().to_string();
    agent(
        &p.w,
        &format!(
            "gh=\"$FAKE_PROVIDER_ROOT/whooper/bin/gh\"; \"$gh\" pr view 12 -R {REPO} --json title > '{root}/read' 2>&1; echo \"read $?\" >> '{root}/read'; \"$gh\" pr comment 12 -R {REPO} --body hi > '{root}/write' 2>&1; echo \"write $?\" >> '{root}/write'; \"$FAKE_PROVIDER_ROOT/whooper/bin/ask-read\" pr {REPO} 12 > '{root}/pr' 2>&1; echo \"pr $?\" >> '{root}/pr';"
        ),
    );
    let run = reviewed(&p.review());
    assert_eq!(
        fs::read_to_string(p.w.root().join("read")).unwrap(),
        format!("read pr view --json=title --repo={REPO} -- 12\nread 0\n")
    );
    let write = fs::read_to_string(p.w.root().join("write")).unwrap();
    assert!(write.ends_with("write 2\n"), "{write}");
    assert!(
        write.contains("gh pr comment is not a read Whooper makes for agents"),
        "{write}"
    );
    // ask-read pr checks a PR out on this Mac, where the environment can't read it.
    let pr = fs::read_to_string(p.w.root().join("pr")).unwrap();
    assert!(pr.ends_with("pr 2\n"), "{pr}");
    assert!(pr.contains("runs only on this Mac"), "{pr}");
    // gh ran on this Mac for the allowed read alone.
    assert_eq!(
        fs::read_to_string(p.w.fakes.join("gh-calls"))
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("pr "))
            .collect::<Vec<_>>(),
        [format!("pr view --json=title --repo={REPO} -- 12 ")]
    );
    // The audit log notes each read, but none of what the environment sent.
    let audit: Vec<Value> = fs::read_to_string(run.join("github-reads.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(audit.len(), 3, "{audit:?}");
    assert_eq!(
        audit
            .iter()
            .map(|l| (l["action"].clone(), l["result"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("github"), json!("ok")),
            (json!("github"), json!("refused")),
            (
                json!("pr"),
                json!(
                    "refused: ask-read pr runs only on this Mac, where it checks the PR out, and an agent on a provider can't read that checkout; read the PR's files with ask-read git <owner/repo> show <commit>:<path> instead"
                )
            ),
        ]
    );
    for line in &audit {
        assert!(line.get("args").is_none(), "{line}");
        assert!(!line.to_string().contains("comment"), "{line}");
    }
}

#[test]
fn start_runs_before_each_agent_step() {
    let p = OnProvider::new(Some(environment(
        "true",
        "pwd -P > started; echo $$ > db.pid",
    )));
    let fakes = p.w.fakes.display().to_string();
    agent(
        &p.w,
        &format!(
            "cat \"$FAKE_PROVIDER_ROOT/workspace/started\" > '{fakes}/started'; test -s \"$FAKE_PROVIDER_ROOT/workspace/db.pid\" && echo db > '{fakes}/db';"
        ),
    );
    reviewed(&p.review());
    // start ran in /workspace, before the agent.
    let started = fs::read_to_string(p.w.fakes.join("started")).unwrap();
    assert!(started.trim_end().ends_with("/root/workspace"), "{started}");
    assert_eq!(fs::read_to_string(p.w.fakes.join("db")).unwrap(), "db\n");
}

#[test]
fn stopping_during_setup_deletes_everything_within_30_seconds() {
    let p = OnProvider::new(Some(environment(
        "echo $$ > \"$WHOOPER_TEST_ROOT/setup.pid\"; exec sleep 600",
        "true",
    )));
    let root = p.w.root();
    let env = p.w.config.parent().unwrap().join("env.json");
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root.display().to_string());
    fs::write(&env, text).unwrap();
    agent(&p.w, "");
    let log = fs::File::create(root.join("log")).unwrap();
    let mut review = Started::spawn(p.command().stdout(log.try_clone().unwrap()).stderr(log));
    let pid = root.join("setup.pid");
    wait_for("the setup command to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    assert_eq!(p.left().0.len(), 1);
    // A stop of the review's group, as a round's or Prompting Time's Stop sends it.
    let stopped = Instant::now();
    unsafe { libc::kill(-(review.id() as i32), libc::SIGTERM) };
    assert_eq!(ends(&mut review, 30), Some(130));
    assert!(stopped.elapsed() < Duration::from_secs(30));
    let setup: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(setup, 5));
    assert_eq!(p.left(), (vec![], vec![]));
    assert_eq!(p.sent("delete").len(), 1);
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let ran = read_json(&runs[0].join("run.json"));
    assert_eq!(
        ran["place"],
        json!({"provider": "fake", "environments": []})
    );
}

#[test]
fn a_cache_outside_the_workspace_is_named_in_the_setup_log() {
    let p = OnProvider::new(Some(environment(
        "export GOMODCACHE=/tmp/gomod npm_config_cache=/workspace/.npm; echo set up",
        "true",
    )));
    agent(&p.w, "");
    let run = reviewed(&p.review());
    let log = fs::read_to_string(run.join("setup.log")).unwrap();
    assert!(log.contains("set up"), "{log}");
    assert!(
        log.contains("GOMODCACHE is /tmp/gomod, outside /workspace"),
        "{log}"
    );
    assert!(!log.contains("npm_config_cache"), "{log}");
}

#[test]
fn a_review_of_a_repo_on_a_provider_without_an_environment_file_is_refused_naming_it() {
    let p = OnProvider::new(None);
    agent(&p.w, "");
    let out = p.review();
    assert_eq!(out.status.code(), Some(1));
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let failure = fs::read_to_string(runs[0].join("failure.txt")).unwrap();
    assert!(failure.contains(REPO), "{failure}");
    assert!(
        failure.contains(&format!("[repos.\"{REPO}\"] environment")),
        "{failure}"
    );
    assert!(failure.contains("fake"), "{failure}");
    assert!(p.sent("create").is_empty());
}

#[test]
fn an_ask_on_a_provider_is_refused_as_running_locally_only_for_now() {
    let p = OnProvider::new(Some(environment("true", "true")));
    fs::write(
        p.w.root().join("eevee.toml"),
        format!(
            "default = \"fake\"\n\n[providers.fake]\ncommand = [\"{}\"]\n",
            env!("CARGO_BIN_EXE_whooper-fake-provider")
        ),
    )
    .unwrap();
    let run =
        p.w.finished_run("20310101T000000Z-12", REPO, 12, findings(vec![], "comment"));
    let out =
        p.w.command(&["ask", run.file_name().unwrap().to_str().unwrap(), "Why?"])
            .env("EEVEE_CONFIG", p.w.root().join("eevee.toml"))
            .output()
            .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("runs locally only for now"), "{err}");
    let _: &Path = &run;
}

#[test]
fn whooper_clean_deletes_what_a_killed_review_left_on_its_provider() {
    let p = OnProvider::new(Some(environment(
        "echo $$ > \"$WHOOPER_TEST_ROOT/setup.pid\"; exec sleep 600",
        "true",
    )));
    let root = p.w.root();
    let env = p.w.config.parent().unwrap().join("env.json");
    let text = fs::read_to_string(&env)
        .unwrap()
        .replace("$WHOOPER_TEST_ROOT", &root.display().to_string());
    fs::write(&env, text).unwrap();
    agent(&p.w, "");
    let mut review = Started::spawn(p.command().stdout(std::process::Stdio::null()));
    let pid = root.join("setup.pid");
    wait_for("the setup command to start", || {
        fs::read_to_string(&pid).is_ok_and(|t| !t.trim().is_empty())
    });
    // A SIGKILL leaves the setup environment, which run.json records.
    unsafe { libc::kill(review.id() as i32, libc::SIGKILL) };
    let _ = review.wait();
    let runs: Vec<PathBuf> = fs::read_dir(p.w.state.join("runs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let recorded = read_json(&runs[0].join("run.json"))["place"]["environments"].clone();
    assert_eq!(recorded.as_array().map(Vec::len), Some(1), "{recorded}");
    let clean = |yes: bool| {
        let mut command = p.command();
        command.args(["clean"]);
        let mut args = vec!["clean"];
        if yes {
            args.push("--yes");
        }
        let out =
            p.w.command(&args)
                .envs(
                    command
                        .get_envs()
                        .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned()))),
                )
                .output()
                .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let listed = clean(false);
    assert!(
        listed.contains("Would delete 1 environment and 0 snapshots on provider fake"),
        "{listed}"
    );
    assert_eq!(p.left().0.len(), 1);
    let deleted = clean(true);
    assert!(
        deleted.contains("Deleted 1 environment and 0 snapshots on provider fake"),
        "{deleted}"
    );
    assert_eq!(p.left(), (vec![], vec![]));
    let setup: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(ends_within(setup, 5));
    assert_eq!(
        read_json(&runs[0].join("run.json"))["place"],
        json!({"provider": "fake", "environments": []})
    );
}

/// Devin and Codex write findings.json themselves, in the environment's run directory, which comes
/// back.
#[test]
fn a_review_on_a_provider_runs_on_devin_and_codex_too() {
    let p = OnProvider::new(Some(environment("true", "true")));
    let findings = json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(p.w.fakes.join("findings.json"), findings.to_string()).unwrap();
    p.w.fake(
        "devin",
        r#"if [ "$1" = rm ]; then exit 0; fi
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
cp "${0%/*}/findings.json" "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json"
echo '{"session_id": "s", "steps": []}' > "$FAKE_PROVIDER_ROOT$export""#,
    );
    p.w.fake(
        "codex",
        r#"cat > /dev/null
cp "${0%/*}/findings.json" "$FAKE_PROVIDER_ROOT$WHOOPER_RUN/findings.json"
echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'"#,
    );
    let mut on = "claude";
    for cli in ["devin", "codex"] {
        p.w.set_config(
            &format!("review = \"{on}\""),
            &format!("review = \"{cli}\""),
        );
        on = cli;
        let out = p
            .command()
            .env(
                "FAKE_PROVIDER_SECRET_DEVIN_CREDS",
                "devin_api_key = \"devin-5ecret-1\"\n",
            )
            .env(
                "FAKE_PROVIDER_SECRET_CODEX_AUTH_JSON",
                "{\"OPENAI_API_KEY\": \"codex-5ecret-1\"}",
            )
            .output()
            .unwrap();
        let run = reviewed(&out);
        assert_eq!(
            read_json(&run.join("findings.json"))["approval"]["verdict"],
            "approve_once_ci_passes",
            "{cli}"
        );
        assert_eq!(p.left(), (vec![], vec![]), "{cli}");
    }
}
