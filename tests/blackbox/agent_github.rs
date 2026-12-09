//! Black-box tests of the GitHub access of agents' programs (src/agent/github.rs): the read-only agent
//! token when the config names one, nothing otherwise, and never the user's own login, which Whooper's
//! own reads still use.

use std::fs;
use std::path::Path;

use crate::common::*;

/// The user's own credentials, as the user's shell has them.
const USER_TOKEN: &str = "user-full-token";

/// A fake security that holds the agents' token in the generic password whooper-agent-github.
fn fake_keychain(w: &Whooper) {
    w.fake(
        "security",
        "if [ \"$*\" = 'find-generic-password -s whooper-agent-github -w' ]; then echo agent-read-token; else exit 44; fi",
    );
    w.set_config(
        "[github]\n",
        "[github]\nagent_token = \"keychain:whooper-agent-github\"\n",
    );
}

/// The user's git config hands git the user's login, as gh auth git-credential does.
fn user_git_credentials(w: &Whooper) {
    fs::write(
        w.home.join(".gitconfig"),
        "[credential]\n\thelper = \"!f() { echo username=sam-example; echo password=user-git-secret; }; f\"\n",
    )
    .unwrap();
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(str::to_string)
        .collect()
}

/// Checks that env, a program's `env` output, holds only the agents' token, if any, and none of the
/// user's credentials.
fn sealed(w: &Whooper, env: &[String], token: Option<&str>) {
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
    match token {
        Some(token) => {
            assert!(has(&format!("GH_TOKEN={token}")), "{env:?}");
            assert!(has(&format!("GITHUB_TOKEN={token}")), "{env:?}");
        }
        None => assert!(
            !env.iter()
                .any(|l| l.starts_with("GH_TOKEN=") || l.starts_with("GITHUB_TOKEN=")),
            "{env:?}"
        ),
    }
    for gone in ["SSH_AUTH_SOCK=", "GH_ENTERPRISE_TOKEN="] {
        assert!(
            !env.iter().any(|l| l.starts_with(gone)),
            "{gone} in {env:?}"
        );
    }
    assert!(!env.iter().any(|l| l.contains(USER_TOKEN)), "{env:?}");
    assert_eq!(fs::read_dir(folder.join("gh")).unwrap().count(), 0);
    let gitconfig = fs::read_to_string(folder.join("gitconfig")).unwrap();
    assert!(!gitconfig.contains("agent-read-token"), "{gitconfig}");
}

/// A review's setup script, its agent, and the ask-read the agent runs get the agents' token and none
/// of the user's credentials: not the GH_TOKEN, GITHUB_TOKEN, or SSH agent of Whooper's environment,
/// not gh's config folder, and not the user's git credential helper. git over HTTPS gets the agents'
/// token from Whooper's own credential helper. Whooper's own gh reads keep the user's login.
#[test]
fn a_reviews_setup_agent_and_ask_read_get_the_agents_token_and_whooper_keeps_the_users_login() {
    let w = Whooper::new();
    let (item, _) = w.pull_request(&[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    fake_keychain(&w);
    user_git_credentials(&w);
    w.fake(
        "gh",
        "{ printf '%s|%s|' \"$GH_TOKEN\" \"$GH_CONFIG_DIR\"; printf '%s' \"$*\" | tr '\\n' ' '; echo; } >> \"${0%/*}/gh-calls\"\nexit 1",
    );
    w.set_config(
        "[repos.\"sample-org/plain-repo\"]\n",
        "[repos.\"sample-org/plain-repo\"]\nsetup = \"setup.sh\"\n",
    );
    let root = w.root();
    script(
        &w.config.parent().unwrap().join("setup.sh"),
        &format!("env > '{}'", root.join("setup-env").display()),
    );
    w.fake_claude(&format!(
        "env > '{root}/agent-env'; ask-read github user; printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill > '{root}/agent-git' 2>&1;",
        root = root.display()
    ));
    let out = w
        .command(&["review", item.to_str().unwrap()])
        .env("GH_TOKEN", USER_TOKEN)
        .env("GITHUB_TOKEN", USER_TOKEN)
        .env("GH_ENTERPRISE_TOKEN", USER_TOKEN)
        .env("SSH_AUTH_SOCK", root.join("user-agent.sock"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    sealed(
        &w,
        &lines(&root.join("setup-env")),
        Some("agent-read-token"),
    );
    sealed(
        &w,
        &lines(&root.join("agent-env")),
        Some("agent-read-token"),
    );
    assert_eq!(
        lines(&root.join("agent-git")),
        [
            "protocol=https",
            "host=github.com",
            "username=x-access-token",
            "password=agent-read-token"
        ]
    );
    let calls = lines(&w.fakes.join("gh-calls"));
    let gh_dir = w.state.join("agent-github/gh");
    assert!(
        calls.contains(&format!(
            "agent-read-token|{}|api --method GET user",
            gh_dir.display()
        )),
        "{calls:?}"
    );
    // The review's own reads, before its agent starts, with the user's login.
    let own: Vec<&String> = calls.iter().filter(|c| !c.ends_with("GET user")).collect();
    assert!(!own.is_empty(), "{calls:?}");
    assert!(
        own.iter()
            .all(|c| c.starts_with(&format!("{USER_TOKEN}||"))),
        "{calls:?}"
    );
}

/// Without [github] agent_token, an agent's program gets no GitHub credential at all, and gh and git's
/// credential helper say how to set the token up, rather than gh's own advice to log in.
#[test]
fn without_an_agent_token_agents_programs_get_no_github_credential_and_gh_says_how_to_make_one() {
    let w = Whooper::new();
    user_git_credentials(&w);
    let out = w
        .command(&[
            "agent-env",
            "sh",
            "-c",
            "env; gh pr view 1; echo \"gh $?\"; printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill; echo \"git $?\"",
        ])
        .env("GH_TOKEN", USER_TOKEN)
        .env("GITHUB_TOKEN", USER_TOKEN)
        .env("SSH_AUTH_SOCK", w.root().join("user-agent.sock"))
        .output()
        .unwrap();
    let printed: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    let err = String::from_utf8_lossy(&out.stderr);
    sealed(&w, &printed, None);
    assert!(printed.contains(&"gh 4".to_string()), "{printed:?}");
    assert!(printed.contains(&"git 128".to_string()), "{printed:?}");
    assert!(
        !err.contains("user-git-secret") && !err.contains("gh auth login"),
        "{err}"
    );
    let advice = "the read-only token for agents is not set up, so gh and git cannot read GitHub here. To set it up, see https://github.com/mattliu-mygit/whooper#github-access-of-agents";
    assert_eq!(err.matches(advice).count(), 2, "{err}");
}

/// [github] agent_token takes only a keychain item.
#[test]
fn an_agent_token_that_is_not_a_keychain_item_fails_the_config_check() {
    let w = Whooper::new();
    w.set_config("[github]\n", "[github]\nagent_token = \"github_pat_123\"\n");
    let out = w.run(&["agent-env", "true"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("[github] agent_token takes \"keychain:<service>\""),
        "{err}"
    );
}
