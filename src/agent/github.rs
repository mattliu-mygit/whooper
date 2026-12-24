//! The GitHub access of every program an agent job runs (agent::run) and of every program a review
//! runs for its run, the repo's setup and teardown scripts and the steps that run the PR's tests
//! (src/review.rs): never the user's own login. An agent job's programs read GitHub through the job's
//! broker instead (broker.rs), which Whooper's own process answers with the user's gh login, for an
//! allowlist of reads only; the setup and teardown scripts and the steps get no GitHub access at all.
//!
//! seal takes away each credential the user's own programs find: the GitHub tokens in the environment;
//! gh's config folder, which names the user's keychain login, for an empty folder of Whooper's own; the
//! user's and the system's git config, whose credential helpers hand git the user's login (gh auth
//! git-credential and osxkeychain), for a git config of Whooper's own, whose credential helper says
//! how to read instead; the SSH agent; and git's ssh, which would read the user's key files through
//! ~/.ssh/config. It puts a gh of Whooper's own first on PATH, which runs `whooper ask-read github`,
//! so `gh pr view 12 -R owner/repo` reads through the broker, and names the broker, or none, in
//! broker::VAR. Agents' shells are often the user's zsh, which reads the user's startup files, and
//! those put folders such as /opt/homebrew/bin, with the real gh, ahead of Whooper's gh (Devin's
//! shell did, 2026-12-09); so ZDOTDIR names startup files of Whooper's own, which read the user's and
//! then put Whooper's gh first again.
//!
//! What it does not stop: the programs run as the user, so one that means to can still unset
//! GH_CONFIG_DIR, read gh's token from the keychain with `security`, or run ssh with the user's key
//! files. Only an OS sandbox closes that (README.md, GitHub access of agents).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use super::broker::{self, Broker};
use crate::config::Whooper;
use crate::fsx::Result;
use eevee_os::spawn::Spawn;

/// What git's credential helper prints in an agent's program, which holds no GitHub login. The
/// script quotes it in single quotes, so it holds none.
const NO_LOGIN: &str = "whooper: Whooper gives its agents no GitHub login, so git cannot fetch from or push to GitHub here. Fetch the head of a PR with ask-read pr <owner/repo> <n>, and read history with ask-read git <owner/repo> <command>, which Whooper runs for you with its own login.";

/// The environment variables that hand gh or git a credential, or that git reads extra config from,
/// and the Forge key, which no agent program inherits.
pub(crate) const REMOVED: [&str; 10] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "SSH_AUTH_SOCK",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    FORGE_KEY,
];

/// The variable eevee's CoreWeave provider reads its Forge API key from, which Prompting Time's
/// cloud instance sets for Whooper once the user allows it the forge_key need.
pub const FORGE_KEY: &str = "WANDB_API_KEY";

/// Sets command up to run with only the agents' GitHub access (see the module's comment): reads
/// through broker, or none without one. Call it after every other change to command's environment,
/// so nothing put back a credential. Each file it needs is made when missing; one it can't make
/// leaves gh or git with no config, which reads no login either.
pub fn seal(command: &mut Command, whooper: &Whooper, broker: Option<&Broker>) {
    for name in REMOVED {
        command.env_remove(name);
    }
    let set = |key: &str| {
        command
            .get_envs()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.map(|v| v.to_os_string()))
            .or_else(|| std::env::var_os(key))
    };
    let (path, zdotdir) = (set("PATH"), set("ZDOTDIR"));
    for (key, value) in sealed(whooper, broker, path, zdotdir) {
        command.env(key, value);
    }
}

/// What seal does to a command, done to env, the variables an agent job's run that eevee starts adds
/// to eevee's minimal environment (this process's, with the job's own over them): without any that
/// hands gh or git a credential, with those seal sets laid over them. env's PATH and ZDOTDIR, else
/// this process's, are the ones Whooper's gh goes ahead of and the user's zsh startup files are in.
pub fn additions(whooper: &Whooper, broker: Option<&Broker>, env: &mut BTreeMap<String, String>) {
    for name in REMOVED {
        env.remove(name);
    }
    let set = |key: &str| {
        env.get(key)
            .map(OsString::from)
            .or_else(|| std::env::var_os(key))
    };
    let (path, zdotdir) = (set("PATH"), set("ZDOTDIR"));
    for (key, value) in sealed(whooper, broker, path, zdotdir) {
        env.insert(key.to_string(), value.to_string_lossy().into_owned());
    }
}

/// The variables seal sets, given the PATH and ZDOTDIR a program would otherwise have: gh's and
/// git's config and the broker, and, once Whooper's gh is written, PATH with it first and zsh's
/// startup files that keep it so.
fn sealed(
    whooper: &Whooper,
    broker: Option<&Broker>,
    path: Option<OsString>,
    zdotdir: Option<OsString>,
) -> Vec<(&'static str, OsString)> {
    let folder = whooper.state.join("agent-github");
    let gh = folder.join("gh");
    let gitconfig = folder.join("gitconfig");
    let _ = prepare(&gh, &gitconfig);
    let mut vars: Vec<(&'static str, OsString)> = vec![
        ("GH_CONFIG_DIR", gh.into()),
        ("GH_PROMPT_DISABLED", "1".into()),
        ("GIT_CONFIG_GLOBAL", gitconfig.into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ("GIT_TERMINAL_PROMPT", "0".into()),
        ("GIT_SSH_COMMAND", "false".into()),
        (
            broker::VAR,
            broker.map(Broker::value).unwrap_or_default().into(),
        ),
    ];
    let bin = folder.join("bin");
    let zsh = folder.join("zsh");
    let shim = crate::fsx::me().map(|me| {
        format!(
            "#!/bin/sh\n# Whooper writes this file: its agents' gh, which reads through Whooper (src/agent/github.rs).\nexec '{}' ask-read github \"$@\"\n",
            me.display().to_string().replace('\'', "'\\''")
        )
    });
    if let Ok(shim) = shim
        && write_once(&bin.join("gh"), &shim, 0o755).is_ok()
    {
        let mut paths = vec![bin.clone()];
        paths.extend(std::env::split_paths(&path.unwrap_or_default()));
        if let Ok(joined) = std::env::join_paths(paths) {
            vars.push(("PATH", joined));
        }
        if zsh_startup(&zsh, &bin).is_ok() {
            // The user's own ZDOTDIR, unless it is a Whooper's already, this one's or another's with
            // a state folder of its own, as in an agent's program that runs whooper: its
            // WHOOPER_USER_ZDOTDIR then still names the user's, and naming the other Whooper's would
            // make that folder's .zshenv read itself.
            let user = zdotdir
                .filter(|z| Path::new(z) != zsh && !Path::new(z).ends_with("agent-github/zsh"));
            if let Some(user) = user {
                vars.push((USER_ZDOTDIR, user));
            }
            vars.push(("ZDOTDIR", zsh.into()));
        }
    }
    vars
}

/// The variable that names the folder of the user's own zsh startup files while ZDOTDIR names
/// Whooper's; unset, they are in HOME.
const USER_ZDOTDIR: &str = "WHOOPER_USER_ZDOTDIR";

/// zsh's startup files in folder, which ZDOTDIR names for agents' programs: each reads the user's file
/// of the same name, then puts bin, Whooper's gh, first on PATH again, as the user's files may have
/// put the real gh ahead of it. ZDOTDIR names folder again after each, so zsh reads the next one
/// here, and stays so, so a zsh an agent's program starts does the same.
fn zsh_startup(folder: &Path, bin: &Path) -> std::io::Result<()> {
    let bin = bin.display().to_string().replace('\'', "'\\''");
    for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        // .zshenv, read first, finds the user's folder, which their .zshenv may move.
        let (find, found) = if name == ".zshenv" {
            (
                format!("ZDOTDIR=${{{USER_ZDOTDIR}:-$HOME}}"),
                format!("export {USER_ZDOTDIR}=$ZDOTDIR\n"),
            )
        } else {
            (format!("ZDOTDIR=${USER_ZDOTDIR}"), String::new())
        };
        let text = format!(
            "# Whooper writes this file: zsh's {name} for its agents' programs, which reads yours and keeps Whooper's gh first on PATH (src/agent/github.rs).\n\
             _whooper_zdotdir=$ZDOTDIR\n\
             {find}\n\
             [[ -f $ZDOTDIR/{name} ]] && source $ZDOTDIR/{name}\n\
             {found}\
             ZDOTDIR=$_whooper_zdotdir\n\
             unset _whooper_zdotdir\n\
             [[ $PATH == '{bin}':* ]] || export PATH='{bin}':$PATH\n"
        );
        write_once(&folder.join(name), &text, 0o644)?;
    }
    Ok(())
}

/// gh's empty config folder, which gh can't write in, and Whooper's git config: the user's name and
/// email from their own git config, for a commit an ask makes in its checkout, and a credential helper
/// that gives git no login and prints NO_LOGIN.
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
                .stdout(std::process::Stdio::piped())
                .spawn_locked()
                .and_then(std::process::Child::wait_with_output)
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
    let helper = format!("!f() {{ test \"$1\" = get || exit 0; echo '{NO_LOGIN}' >&2; }}; f");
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
/// agents' GitHub access and a broker of its own, whose log is agent-env.github-reads.jsonl in
/// <state>/agent-github, so `whooper agent-env gh pr view 12 -R owner/repo` shows that agents read
/// through Whooper, and `whooper agent-env gh api user` that they hold no login.
pub fn agent_env(args: &[String]) -> Result<()> {
    let Some((program, rest)) = args.split_first() else {
        crate::fail!("usage: whooper agent-env <command> [args]");
    };
    let whooper = Whooper::load()?;
    let folder = whooper.state.join("agent-github");
    fs::create_dir_all(&folder)?;
    let broker = Broker::start(folder.join("agent-env.github-reads.jsonl"))?;
    let mut command = Command::new(program);
    command.args(rest);
    seal(&mut command, &whooper, Some(&broker));
    let status = command
        .status_locked()
        .map_err(|e| crate::fsx::Exit::new(127, format!("whooper-agent-env: {program}: {e}")))?;
    drop(broker);
    match status.code() {
        Some(0) => Ok(()),
        code => Err(crate::fsx::Exit::new(code.unwrap_or(1), String::new())),
    }
}
