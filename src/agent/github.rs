//! The GitHub access of every program an agent job runs (agent::run) and of every program a review
//! runs for its run, the repo's setup and teardown scripts and the steps that run the PR's tests
//! (src/review.rs): Whooper's read-only agent token, or nothing, and never the user's own login.
//!
//! seal takes away each credential the user's own programs find: the GitHub tokens in the environment;
//! gh's config folder, which names the user's keychain login, for an empty folder of Whooper's own; the
//! user's and the system's git config, whose credential helpers hand git the user's login (gh auth
//! git-credential and osxkeychain), for a git config of Whooper's own; the SSH agent; and git's ssh,
//! which would read the user's key files through ~/.ssh/config. When the config names the agents'
//! token, [github] agent_token = "keychain:<service>", it reads the token from that generic password in
//! the login keychain and passes it as GH_TOKEN and GITHUB_TOKEN, which gh reads and Whooper's git
//! config's credential helper hands git over HTTPS. Without one, gh and git's credential helper print
//! NO_TOKEN, which says how to make it.
//!
//! What it does not stop: the programs run as the user, so one that means to can still unset
//! GH_CONFIG_DIR, read gh's token from the keychain with `security`, or run ssh with the user's key
//! files. Only an OS sandbox closes that (README.md, GitHub access of agents).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::config::{self, Whooper};
use crate::fsx::{Object, Result};

/// Where the README says how to make the agents' token.
const SETUP: &str = "https://github.com/mattliu-mygit/whooper#github-access-of-agents";

/// What gh and git's credential helper print in an agent's program when Whooper has no token to give.
/// The scripts quote it in single quotes, so it holds none.
const NO_TOKEN: &str = "whooper: Whooper gives its agents no GitHub login, and the read-only token for agents is not set up, so gh and git cannot read GitHub here. To set it up, see https://github.com/mattliu-mygit/whooper#github-access-of-agents";

/// The one source [github] agent_token takes: a generic password of the login keychain, by service.
const KEYCHAIN: &str = "keychain:";

/// The environment variables that hand gh or git a credential, or that git reads extra config from,
/// which no agent program inherits.
const REMOVED: [&str; 9] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "SSH_AUTH_SOCK",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

/// Fails unless [github] agent_token, when the config has it, is "keychain:<service>".
pub fn check(values: &Object) -> Result<()> {
    match config::table(values, "github").get("agent_token") {
        None => Ok(()),
        Some(value) if service_in(value).is_some() => Ok(()),
        Some(_) => crate::fail!(
            "whooper: [github] agent_token takes \"keychain:<service>\", the login keychain's generic password that holds the agents' read-only GitHub token; see {SETUP} and {}",
            config::config_path().display()
        ),
    }
}

fn service_in(value: &Value) -> Option<&str> {
    value
        .as_str()?
        .strip_prefix(KEYCHAIN)
        .filter(|s| !s.trim().is_empty())
}

/// The agents' token, read from the keychain item the config names, or None when the config names
/// none or the keychain has no such item, which `security` then says on stderr.
fn token(whooper: &Whooper) -> Option<String> {
    let service = service_in(config::table(&whooper.values, "github").get("agent_token")?)?;
    let out = Command::new("security")
        .args(["find-generic-password", "-s", service, "-w"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        eprintln!(
            "whooper: the login keychain has no generic password {service}, which [github] agent_token names, so agents get no GitHub token; see {SETUP}"
        );
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!token.is_empty()).then_some(token)
}

/// Sets command up to run with only the agents' GitHub access (see the module's comment). Call it
/// after every other change to command's environment, so nothing put back a credential. Each file it
/// needs is made when missing; one it can't make leaves gh or git with no config, which reads no
/// login either.
pub fn seal(command: &mut Command, whooper: &Whooper) {
    let folder = whooper.state.join("agent-github");
    let gh = folder.join("gh");
    let gitconfig = folder.join("gitconfig");
    let _ = prepare(&gh, &gitconfig);
    for name in REMOVED {
        command.env_remove(name);
    }
    command
        .env("GH_CONFIG_DIR", &gh)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "false");
    match token(whooper) {
        Some(token) => {
            command.env("GH_TOKEN", &token).env("GITHUB_TOKEN", &token);
        }
        None => {
            // gh's own message would say to run gh auth login, which gives agents nothing.
            let bin = folder.join("bin");
            if write_once(&bin.join("gh"), &no_token_gh(), 0o755).is_ok() {
                let path = command
                    .get_envs()
                    .find(|(k, _)| *k == "PATH")
                    .and_then(|(_, v)| v.map(|v| v.to_os_string()))
                    .or_else(|| std::env::var_os("PATH"))
                    .unwrap_or_default();
                let mut paths = vec![bin];
                paths.extend(std::env::split_paths(&path));
                if let Ok(joined) = std::env::join_paths(paths) {
                    command.env("PATH", joined);
                }
            }
        }
    }
}

/// gh's empty config folder, which gh can't write in, and Whooper's git config: the user's name and
/// email from their own git config, for a commit an ask makes in its checkout, and a credential helper
/// that hands git GH_TOKEN for HTTPS, or prints NO_TOKEN without one. The helper reads the token from
/// the environment, so the file holds none.
fn prepare(gh: &Path, gitconfig: &Path) -> std::io::Result<()> {
    if !gh.is_dir() {
        fs::create_dir_all(gh)?;
        fs::set_permissions(gh, fs::Permissions::from_mode(0o500))?;
    }
    let mut text = String::from(
        "# Whooper writes this file: the git config of its agents' programs (src/agent/github.rs).\n",
    );
    let user: Vec<String> = ["name", "email"]
        .iter()
        .filter_map(|key| {
            let out = Command::new("git")
                .args(["config", "--global", "--get", &format!("user.{key}")])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (out.status.success() && !value.is_empty())
                .then(|| format!("\t{key} = \"{}\"\n", quoted(&value)))
        })
        .collect();
    if !user.is_empty() {
        text.push_str("[user]\n");
        text.extend(user);
    }
    let helper = format!(
        "!f() {{ test \"$1\" = get || exit 0; if [ -n \"$GH_TOKEN\" ]; then echo username=x-access-token; echo \"password=$GH_TOKEN\"; else echo '{NO_TOKEN}' >&2; fi; }}; f"
    );
    text.push_str(&format!(
        "[credential]\n\thelper =\n\thelper = \"{}\"\n",
        quoted(&helper)
    ));
    write_once(gitconfig, &text, 0o644)
}

/// value inside a git config value's double quotes.
fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn no_token_gh() -> String {
    format!("#!/bin/sh\necho '{NO_TOKEN}' >&2\nexit 4\n")
}

/// Writes text at path with mode unless path holds it already, by renaming a whole file over it, so
/// a program another agent starts at the same time reads the old file or the new one, never a part.
fn write_once(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    if fs::read_to_string(path).is_ok_and(|t| t == text) {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let temporary = tempfile::NamedTempFile::new_in(folder)?;
    fs::write(temporary.path(), text)?;
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(mode))?;
    temporary.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// whooper agent-env <command> [args]: runs a command as an agent's program would run, with only the
/// agents' GitHub access, so `whooper agent-env gh auth status` shows whether the token works.
pub fn agent_env(args: &[String]) -> Result<()> {
    let Some((program, rest)) = args.split_first() else {
        crate::fail!("usage: whooper agent-env <command> [args]");
    };
    let whooper = Whooper::load()?;
    let mut command = Command::new(program);
    command.args(rest);
    seal(&mut command, &whooper);
    let status = command
        .status()
        .map_err(|e| crate::fsx::Exit::new(127, format!("whooper-agent-env: {program}: {e}")))?;
    match status.code() {
        Some(0) => Ok(()),
        code => Err(crate::fsx::Exit::new(code.unwrap_or(1), String::new())),
    }
}
