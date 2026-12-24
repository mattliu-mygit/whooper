//! Black-box tests of the GitHub access of agents' programs (src/agent/github.rs, src/agent/broker.rs):
//! no GitHub login of their own, ever; an agent job's programs read GitHub through the job's broker,
//! which Whooper's own process answers with the user's login for allowlisted reads only, and a review's
//! setup script and steps get no GitHub access at all.

use std::fs;
use std::path::Path;
use std::process::Output;

use crate::common::*;
use eevee_os::spawn::Spawn;

/// The user's own credentials, as the user's shell has them.
const USER_TOKEN: &str = "user-full-token";

const REPO: &str = "sample-org/plain-repo";

/// The user's git config hands git the user's login, as gh auth git-credential does.
fn user_git_credentials(w: &Whooper) {
    fs::write(
        w.home.join(".gitconfig"),
        "[credential]\n\thelper = \"!f() { echo username=sam-example; echo password=user-git-secret; }; f\"\n",
    )
    .unwrap();
}

/// A fake gh that notes, for each call, the GH_TOKEN and GH_CONFIG_DIR it runs with and its arguments,
/// in gh-calls, and prints "read <arguments>".
fn recording_gh(w: &Whooper) {
    w.fake(
        "gh",
        "{ printf '%s|%s|' \"$GH_TOKEN\" \"$GH_CONFIG_DIR\"; printf '%s ' \"$@\"; echo; } >> \"${0%/*}/gh-calls\"\necho \"read $*\"",
    );
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(str::to_string)
        .collect()
}

/// The JSON lines of a broker's audit log.
fn audit(path: &Path) -> Vec<serde_json::Value> {
    lines(path)
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Checks that env, a program's `env` output, holds none of the user's credentials, and names the
/// job's broker when reader, else none.
fn sealed(w: &Whooper, env: &[String], reader: bool) {
    let has = |line: &str| env.iter().any(|l| l == line);
    let folder = w.state.join("agent-github");
    for line in [
        format!("GH_CONFIG_DIR={}", folder.join("gh").display()),
        format!("GIT_CONFIG_GLOBAL={}", folder.join("gitconfig").display()),
        "GIT_CONFIG_NOSYSTEM=1".into(),
        "GIT_SSH_COMMAND=false".into(),
        "GIT_TERMINAL_PROMPT=0".into(),
    ] {
        assert!(has(&line), "{line} not in {env:?}");
    }
    for gone in [
        "GH_TOKEN=",
        "GITHUB_TOKEN=",
        "SSH_AUTH_SOCK=",
        "GH_ENTERPRISE_TOKEN=",
        "WANDB_API_KEY=",
    ] {
        assert!(
            !env.iter().any(|l| l.starts_with(gone)),
            "{gone} in {env:?}"
        );
    }
    assert!(!env.iter().any(|l| l.contains(USER_TOKEN)), "{env:?}");
    let value = env
        .iter()
        .find_map(|l| l.strip_prefix("WHOOPER_GITHUB_READER="))
        .unwrap_or_else(|| panic!("no WHOOPER_GITHUB_READER in {env:?}"));
    if reader {
        let (pass, socket) = value.split_once('@').unwrap();
        assert_eq!(pass.len(), 64, "{value}");
        assert!(socket.ends_with(".sock"), "{value}");
    } else {
        assert_eq!(value, "");
    }
    let path = env.iter().find_map(|l| l.strip_prefix("PATH=")).unwrap();
    assert!(
        path.starts_with(&format!("{}:", folder.join("bin").display())),
        "{path}"
    );
    assert_eq!(fs::read_dir(folder.join("gh")).unwrap().count(), 0);
}

#[test]
fn a_whooper_inside_another_whoopers_agent_keeps_the_users_zsh_startup_files() {
    let w = Whooper::new();
    // The user's own startup files, and the outer Whooper's agent environment, whose ZDOTDIR names its
    // zsh folder and whose WHOOPER_USER_ZDOTDIR names the user's.
    let user = w.root().join("user-zsh");
    fs::create_dir_all(&user).unwrap();
    fs::write(user.join(".zshenv"), "export MARK=from-the-user\n").unwrap();
    let outer = w.root().join("outer-state/agent-github/zsh");
    fs::create_dir_all(&outer).unwrap();
    fs::write(
        outer.join(".zshenv"),
        "ZDOTDIR=\"$WHOOPER_USER_ZDOTDIR\"; . \"$WHOOPER_USER_ZDOTDIR/.zshenv\"\n",
    )
    .unwrap();
    let out = w
        .command(&[
            "agent-env",
            "/bin/zsh",
            "-c",
            "echo \"user=$WHOOPER_USER_ZDOTDIR mark=$MARK\"",
        ])
        .env("ZDOTDIR", &outer)
        .env("WHOOPER_USER_ZDOTDIR", &user)
        .output_locked()
        .unwrap();
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed.contains(&format!("user={} mark=from-the-user", user.display())),
        "{printed}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// whooper agent-env sh -c script, with the user's credentials in Whooper's environment.
fn agent_env(w: &Whooper, script: &str) -> Output {
    w.command(&["agent-env", "sh", "-c", script])
        .env("GH_TOKEN", USER_TOKEN)
        .env("GITHUB_TOKEN", USER_TOKEN)
        .env("SSH_AUTH_SOCK", w.root().join("user-agent.sock"))
        .env("W", env!("CARGO_BIN_EXE_whooper"))
        .output_locked()
        .unwrap()
}

/// A review's agent reads GitHub with gh through the review's broker, which runs gh with the user's
/// login, and the audit log in the run directory notes each read; the agent's own environment, and the
/// setup script's, hold none of the user's credentials, and the setup script, which runs the PR's
/// code, gets no reads. git's credential helper gives the agent no login and says how to read instead.
#[test]
fn a_reviews_agent_reads_github_through_whooper_and_its_setup_script_gets_no_github_access() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    user_git_credentials(&w);
    recording_gh(&w);
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    let root = w.root();
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        &format!(
            "env > '{root}/setup-env'; gh pr view 12 -R {REPO} > '{root}/setup-gh' 2>&1; true",
            root = root.display()
        ),
    );
    w.fake_claude(&format!(
        "env > '{root}/agent-env'; gh pr view 12 -R {REPO} --json title > '{root}/agent-gh' 2>&1; gh api user > '{root}/agent-user' 2>&1; echo \"gh api user $?\" >> '{root}/agent-user'; printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill > '{root}/agent-git' 2>&1;",
        root = root.display()
    ));
    let out = w
        .command(&["review", item.to_str().unwrap()])
        .env("GH_TOKEN", USER_TOKEN)
        .env("GITHUB_TOKEN", USER_TOKEN)
        .env("GH_ENTERPRISE_TOKEN", USER_TOKEN)
        .env("WANDB_API_KEY", USER_TOKEN)
        .env("SSH_AUTH_SOCK", root.join("user-agent.sock"))
        .output_locked()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    sealed(&w, &lines(&root.join("setup-env")), false);
    sealed(&w, &lines(&root.join("agent-env")), true);
    assert_eq!(
        lines(&root.join("agent-gh")),
        [format!("read pr view --json=title --repo={REPO} -- 12")]
    );
    let user = fs::read_to_string(root.join("agent-user")).unwrap();
    assert!(
        user.contains("user is not a REST path under repos/<owner>/<repo>/")
            && user.ends_with("gh api user 2\n"),
        "{user}"
    );
    assert!(
        fs::read_to_string(root.join("setup-gh"))
            .unwrap()
            .contains("this program gets no such reads: a review's setup and teardown scripts and its steps run the PR's code"),
    );
    let git = fs::read_to_string(root.join("agent-git")).unwrap();
    assert!(
        git.contains("Whooper gives its agents no GitHub login, so git cannot fetch from or push to GitHub here")
            && !git.contains("user-git-secret"),
        "{git}"
    );
    // The agent's read ran gh with the user's login, as the review's own reads do; none ran in an
    // agent's environment.
    let calls = lines(&w.fakes.join("gh-calls"));
    assert!(
        calls.contains(&format!(
            "{USER_TOKEN}||pr view --json=title --repo={REPO} -- 12 "
        )),
        "{calls:?}"
    );
    let agents = format!("|{}|", w.state.join("agent-github/gh").display());
    assert!(!calls.iter().any(|c| c.contains(&agents)), "{calls:?}");
    let run = Path::new(stdout.trim());
    let log = audit(&run.join("github-reads.jsonl"));
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(
        log[0]["args"],
        serde_json::json!(["github", "pr", "view", "12", "-R", REPO, "--json", "title"])
    );
    assert_eq!(log[0]["result"], "ok");
    assert_eq!(log[0]["code"], 0);
    assert_eq!(
        log[0]["stdout_bytes"],
        format!("read pr view --json=title --repo={REPO} -- 12\n").len()
    );
    assert_eq!(log[1]["args"], serde_json::json!(["github", "api", "user"]));
    assert_eq!(log[1]["result"], "refused");
    assert_eq!(log[1]["code"], 2);
}

/// Through the broker, an agent's program reads the config's repos with gh, which names the repo its
/// checkout fetches from when the read names none, and is refused writes, other repos, and other
/// commands, with no gh run for them; the user's own gh holds no login there either.
#[test]
fn an_agents_gh_reads_only_allowlisted_reads_of_the_configs_repos() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    user_git_credentials(&w);
    recording_gh(&w);
    let checkout = w.root().join("cache/whooper/repos/sample-org-plain-repo");
    w.git(
        &checkout,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/sample-org/plain-repo.git",
        ],
    );
    let out = agent_env(
        &w,
        &format!(
            "env; gh search prs rows stack --json number; (cd '{}' && gh pr diff 12 --name-only); for read in 'pr comment 12 --body hi' 'pr view 1 -R other-org/other-repo' 'api graphql -f query=mutation{{x}}' 'pr view 1 -R {REPO} --web' 'auth token'; do gh $read; echo \"$read: $?\"; done",
            checkout.display()
        ),
    );
    let printed: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    let err = String::from_utf8_lossy(&out.stderr);
    sealed(&w, &printed, true);
    assert!(
        printed.contains(&"read search prs --json=number --repo=example-org/example-repo --repo=sample-org/plain-repo -- rows stack".to_string()),
        "{printed:?}"
    );
    assert!(
        printed.contains(&format!("read pr diff --name-only --repo={REPO} -- 12")),
        "{printed:?}"
    );
    for refused in [
        "pr comment 12 --body hi: 2",
        "pr view 1 -R other-org/other-repo: 2",
        "api graphql -f query=mutation{x}: 2",
    ] {
        assert!(printed.contains(&refused.to_string()), "{printed:?}");
    }
    assert!(
        printed.contains(&format!("pr view 1 -R {REPO} --web: 2")),
        "{printed:?}"
    );
    assert!(
        printed.contains(&"auth token: 2".to_string()),
        "{printed:?}"
    );
    for why in [
        "gh pr comment is not a read Whooper makes for agents",
        "other-org/other-repo is not a repo Whooper reviews",
        "graphql is not a REST path",
        "--web is not an option ask-read passes to gh pr view",
        "gh auth token is not a read Whooper makes for agents",
    ] {
        assert!(err.contains(why), "{why}: {err}");
    }
    assert_eq!(lines(&w.fakes.join("gh-calls")).len(), 2);
    let log = audit(&w.state.join("agent-github/agent-env.github-reads.jsonl"));
    let results: Vec<&str> = log.iter().map(|l| l["result"].as_str().unwrap()).collect();
    assert_eq!(
        results,
        [
            "ok", "ok", "refused", "refused", "refused", "refused", "refused"
        ]
    );
    // The repo the checkout fetches from, which the agent's side added.
    assert_eq!(
        log[1]["args"],
        serde_json::json!([
            "github",
            "pr",
            "diff",
            "12",
            "--name-only",
            "--repo=sample-org/plain-repo"
        ])
    );
}

/// Only a request with the job's pass is answered, and once the job ends its broker is gone, which a
/// program that outlived it is told.
#[test]
fn the_broker_answers_only_its_jobs_pass_and_is_gone_once_its_job_ends() {
    let w = Whooper::new();
    recording_gh(&w);
    let kept = w.root().join("reader");
    let out = agent_env(
        &w,
        &format!(
            "echo \"$WHOOPER_GITHUB_READER\" > '{}'; WHOOPER_GITHUB_READER=\"wrong@${{WHOOPER_GITHUB_READER#*@}}\" \"$W\" ask-read github pr view 12 -R {REPO}; echo \"wrong pass: $?\"",
            kept.display()
        ),
    );
    let printed = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(printed.contains("wrong pass: 2"), "{printed}");
    assert!(
        err.contains("Whooper's GitHub reader refused the read: its pass is not this job's"),
        "{err}"
    );
    assert!(!w.fakes.join("gh-calls").exists());
    let log = audit(&w.state.join("agent-github/agent-env.github-reads.jsonl"));
    assert_eq!(log[0]["result"], "refused: its pass is not this job's");
    // The job ended, and its broker with it.
    let value = fs::read_to_string(&kept).unwrap().trim().to_string();
    let socket = value.split_once('@').unwrap().1.to_string();
    assert!(!Path::new(&socket).exists(), "{socket}");
    let late = w
        .command(&["ask-read", "github", "pr", "view", "12", "-R", REPO])
        .env("WHOOPER_GITHUB_READER", &value)
        .output_locked()
        .unwrap();
    assert_eq!(late.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&late.stderr)
            .contains("Whooper's GitHub reader for this agent is gone"),
        "{}",
        String::from_utf8_lossy(&late.stderr)
    );
    assert!(!w.fakes.join("gh-calls").exists());
}

/// An agent's ask-read pr fetches a PR head the clone lacks, and ask-read git reads it, through the
/// broker, which runs them in Whooper's own process.
#[test]
fn an_agents_ask_read_pr_fetches_a_missing_head_through_the_broker() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "one\ntwo\n")]);
    let origin = w.root().join("origin");
    let head = w.git(&origin, &["rev-parse", "pr-12"]);
    w.git(&origin, &["update-ref", "refs/pull/12/head", &head]);
    w.git(&origin, &["branch", "-D", "pr-12"]);
    let out = agent_env(
        &w,
        &format!("\"$W\" ask-read pr {REPO} 12 && \"$W\" ask-read git {REPO} show {head}:a.txt"),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(printed[0], head);
    assert!(printed[1].ends_with(&format!("ask-trees/sample-org-plain-repo/{head}")));
    assert_eq!(printed[2..], ["one", "two"]);
    let log = audit(&w.state.join("agent-github/agent-env.github-reads.jsonl"));
    assert_eq!(log[0]["args"], serde_json::json!(["pr", REPO, "12"]));
    assert_eq!(log[0]["result"], "ok");
    assert_eq!(log[1]["result"], "ok");
}

/// A read whose agent gave up on it is stopped, with what it started, so it holds no clone's lock.
#[test]
fn a_read_whose_agent_is_gone_is_stopped_by_the_broker() {
    let w = Whooper::new();
    w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "two\n")]);
    let real = String::from_utf8(
        std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output_locked()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let started = w.root().join("git-log-started");
    w.fake(
        "git",
        &format!(
            r#"case " $* " in *" -S"*) echo $$ > '{}.tmp'; mv '{0}.tmp' '{0}'; exec sleep 120;; esac; exec '{}' "$@""#,
            started.display(),
            real.trim()
        ),
    );
    // The agent's program starts the read and ends without waiting for it, then the program that
    // started ask-read kills it, as an agent's shell does when it gives up.
    let out = agent_env(
        &w,
        &format!(
            r#""$W" ask-read git {REPO} log --all --oneline -S needle > /dev/null 2>&1 &
            n=0; while [ ! -e '{started}' ] && [ $n -lt 6000 ]; do sleep 0.05; n=$((n + 1)); done; kill $!; wait $! 2>/dev/null
            "$W" ask-read git {REPO} log --format=%s -1 main"#,
            started = started.display()
        ),
    );
    let git: i32 = fs::read_to_string(&started)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(ends_within(git, 30), "the git log -S still runs");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "base\n");
    let log = audit(&w.state.join("agent-github/agent-env.github-reads.jsonl"));
    assert!(log.iter().any(|l| l["result"] == "caller gone"), "{log:?}");
}

/// A read that prints over 64 MB is cut off and fails, saying so, even when it ends before the broker
/// notices: its last bytes fit in the pipe.
#[test]
fn a_read_that_prints_over_64_mb_fails_and_says_so() {
    let w = Whooper::new();
    w.fake("gh", "head -c 67108964 /dev/zero");
    let out = agent_env(
        &w,
        &format!("gh api repos/{REPO}/pulls > /dev/null; echo \"exit $?\""),
    );
    let printed = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(printed, "exit 1\n", "{err}");
    assert!(err.contains("the read printed over 64 MB"), "{err}");
    let log = audit(&w.state.join("agent-github/agent-env.github-reads.jsonl"));
    assert_eq!(log[0]["result"], "too large", "{log:?}");
}

/// Checks that the environment an agent saved in file, an `env` output, holds none of the user's
/// GitHub credentials that Whooper's own environment held.
pub(crate) fn no_credentials(file: &Path) {
    let env = lines(file);
    assert!(!env.is_empty(), "{} is empty", file.display());
    for gone in [
        "GH_TOKEN=",
        "GITHUB_TOKEN=",
        "GH_ENTERPRISE_TOKEN=",
        "SSH_AUTH_SOCK=",
        "WANDB_API_KEY=",
    ] {
        assert!(
            !env.iter().any(|l| l.starts_with(gone)),
            "{gone} in {}: {env:?}",
            file.display()
        );
    }
    assert!(
        !env.iter().any(|l| l.contains(USER_TOKEN)),
        "{}: {env:?}",
        file.display()
    );
}

/// Checks that the environment an agent saved in file holds WHOOPER_TEST_PASSTHROUGH, an ordinary
/// variable of Whooper's environment, which reaches every agent as before eevee.
pub(crate) fn passed_through(file: &Path) {
    let env = lines(file);
    assert!(
        env.iter().any(|l| l == "WHOOPER_TEST_PASSTHROUGH=1"),
        "{}: {env:?}",
        file.display()
    );
}

/// The command args runs with the user's GitHub credentials, and an ordinary variable, in Whooper's
/// environment.
pub(crate) fn with_credentials(w: &Whooper, args: &[&str]) -> Output {
    w.command(args)
        .env("WHOOPER_TEST_PASSTHROUGH", "1")
        .env("GH_TOKEN", USER_TOKEN)
        .env("GITHUB_TOKEN", USER_TOKEN)
        .env("GH_ENTERPRISE_TOKEN", USER_TOKEN)
        .env("WANDB_API_KEY", USER_TOKEN)
        .env("SSH_AUTH_SOCK", w.root().join("user-agent.sock"))
        .output_locked()
        .unwrap()
}

/// Fakes each CLI to save its environment in env-<cli> under the test's root and write findings.
fn review_fakes(w: &Whooper) {
    let root = w.root();
    let findings = serde_json::json!({"status": "reviewed", "skip_reason": "", "findings": [],
        "approval": {"verdict": "approve_once_ci_passes", "reason": "Read the diff."}});
    fs::write(w.fakes.join("findings.json"), findings.to_string()).unwrap();
    w.fake_claude(&format!("env > '{}/env-claude';", root.display()));
    w.fake(
        "devin",
        &format!(
            r#"if [ "$1" = rm ]; then exit 0; fi
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
env > '{}/env-devin'
cp "${{0%/*}}/findings.json" "$WHOOPER_RUN/findings.json"
echo '{{"session_id": "s", "steps": []}}' > "$export""#,
            root.display()
        ),
    );
    w.fake(
        "codex",
        &format!(
            r#"env > '{}/env-codex'
cp "${{0%/*}}/findings.json" "$WHOOPER_RUN/findings.json"
echo '{{"type":"thread.started","thread_id":"t"}}'
echo '{{"type":"turn.completed","usage":{{"input_tokens":1,"output_tokens":1}}}}'"#,
            root.display()
        ),
    );
}

/// Runs a review of item on each CLI, with the user's GitHub credentials and an ordinary variable in
/// Whooper's environment, and checks each agent's saved environment.
fn review_on_each_cli(w: &Whooper, item: &Path, check: fn(&Path)) {
    let root = w.root();
    let mut on = "claude";
    for cli in ["claude", "devin", "codex"] {
        w.set_config(
            &format!("review = \"{on}\""),
            &format!("review = \"{cli}\""),
        );
        on = cli;
        let out = with_credentials(w, &["review", item.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{cli}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        check(&root.join(format!("env-{cli}")));
    }
}

/// A review's agent, on each CLI eevee runs, gets none of the GitHub credentials Whooper's own
/// environment holds.
#[test]
fn no_github_credential_in_whoopers_environment_reaches_a_reviews_agent_on_any_cli() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    review_fakes(&w);
    review_on_each_cli(&w, &item, no_credentials);
}

/// A review's agent, on each CLI eevee runs, gets the rest of Whooper's environment, as before eevee.
#[test]
fn an_ordinary_variable_of_whoopers_environment_reaches_a_reviews_agent_on_any_cli() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    review_fakes(&w);
    review_on_each_cli(&w, &item, passed_through);
}

/// A review's agent, on each CLI, runs with its job's marker, and a confirmed action its shell runs,
/// such as whooper submit, is refused, posting nothing.
#[test]
fn a_reviews_agent_carries_its_marker_and_cant_run_a_confirmed_action() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    review_fakes(&w);
    review_on_each_cli(&w, &item, |env| {
        let marker = lines(env)
            .into_iter()
            .find_map(|l| l.strip_prefix("EEVEE_CHAT_AGENT=").map(str::to_string));
        let run_id = fs::read_dir(env.parent().unwrap().join("whooper/runs"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .max()
            .unwrap();
        assert_eq!(
            marker,
            Some(format!("review:{run_id}")),
            "{}",
            env.display()
        );
    });
    // Claude's review runs whooper submit from its shell.
    let me = env!("CARGO_BIN_EXE_whooper");
    let tried = w.root().join("submit").display().to_string();
    w.fake_claude(&format!(
        "'{me}' submit \"${{WHOOPER_RUN##*/}}\" > /dev/null 2> '{tried}.err'; echo $? > '{tried}.code';"
    ));
    w.set_config("review = \"codex\"", "review = \"claude\"");
    let out = w.run(&["review", item.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = fs::read_to_string(format!("{tried}.err")).unwrap();
    assert_eq!(
        fs::read_to_string(format!("{tried}.code")).unwrap(),
        "1\n",
        "{said}"
    );
    assert!(
        said.contains(
            "whooper submit: refused: an agent Whooper started ran this (EEVEE_CHAT_AGENT=review:"
        ),
        "{said}"
    );
}

/// A poll's agent, on each CLI eevee runs, gets none of the GitHub credentials Whooper's own
/// environment holds.
#[test]
fn no_github_credential_in_whoopers_environment_reaches_a_polls_agent_on_any_cli() {
    for cli in ["claude", "devin", "codex"] {
        let w = Whooper::new();
        w.set_config("poll = \"claude\"", &format!("poll = \"{cli}\""));
        let ts = format!("{}.000100", jiff::Timestamp::now().as_second());
        let url = "https://github.com/example-org/example-repo/pull/7";
        let posts = serde_json::json!([{"ts": ts, "user": "U1", "text": format!("<@U0000000000> please look at {url}")}]);
        let answer = serde_json::json!({"asks": [{"ts": ts, "pr_urls": [url], "reason": "asked"}], "not_asks": []});
        crate::runs::fake_github_and_slack(&w, &[pr(7, &[], vec![])], posts, answer.clone());
        fs::write(w.fakes.join("answer"), answer.to_string()).unwrap();
        let env = w.root().join("env");
        let body = match cli {
            "claude" => format!("env > '{}'\ncat \"${{0%/*}}/answer.json\"", env.display()),
            "devin" => format!(
                r#"if [ "$1" = rm ]; then exit 0; fi
while [ $# -gt 1 ]; do case "$1" in --export) export="$2" ;; esac; shift; done
env > '{}'
cp "${{0%/*}}/answer" answer.json
echo '{{"session_id": "s", "steps": []}}' > "$export""#,
                env.display()
            ),
            _ => format!(
                r#"env > '{}'
prev=
for arg in "$@"; do [ "$prev" = -o ] && cp "${{0%/*}}/answer" "$arg"; prev="$arg"; done
echo '{{"type":"thread.started","thread_id":"t"}}'
echo '{{"type":"turn.completed","usage":{{"input_tokens":1,"output_tokens":1}}}}'"#,
                env.display()
            ),
        };
        w.fake(cli, &body);
        w.ok(&["fetch"]);
        let out = with_credentials(&w, &["poll"]);
        assert!(
            out.status.success(),
            "{cli}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        no_credentials(&env);
        // The rest of Whooper's environment reaches it, as before eevee, the Codex poll's in its
        // home of its own too.
        passed_through(&env);
    }
}
