//! What a Devin review and fix agent, and Claude Code's fix agent, are refused without asking, at
//! every level: at full, the default, where nothing asks (config::ReviewLevel), these rules are all
//! that stops the agent. README.md (What reviews and fixes may not do) says why each group is here.
//!
//! The rules are of two kinds. A command is refused by the words it starts with, as each CLI's rules
//! match a command (Devin's `Exec(git push)`, Claude Code's `Bash(git push *)`). A file or folder is
//! refused to the CLI's own file-editing tools (Devin's `Write(...)`, Claude Code's `Edit(...)`);
//! neither CLI checks a shell command's paths against those rules, so a shell command such as
//! `rm -rf ~/.ssh` is stopped only when its words match a command rule. Deny rules beat allow rules,
//! so a folder holding the review's own run folder, as Whooper's state does, can't be denied whole:
//! each of the state's entries but `runs` is denied instead.

use std::path::Path;

use crate::config::Whooper;

/// The commands refused, by the words they start with.
const COMMANDS: &[&str] = &[
    // Running as another user.
    "sudo",
    "su",
    "doas",
    // Pushes and GitHub writes. Whooper's gh only reads, and the agent holds no GitHub login, so these
    // fail anyway; they are refused in case either changes.
    "git push",
    "git remote add",
    "git remote set-url",
    "git config --global",
    "gh pr create",
    "gh pr merge",
    "gh pr comment",
    "gh pr review",
    "gh pr edit",
    "gh pr close",
    "gh issue create",
    "gh issue comment",
    "gh api -X",
    "gh api --method",
    // Credentials, other machines, and the Mac's own settings and processes.
    "security",
    "ssh",
    "scp",
    "sftp",
    "osascript",
    "launchctl",
    "defaults write",
    "crontab",
    "chown",
    "pkill",
    "killall",
    // Deleting the home folder or the disk.
    "rm -rf /",
    "rm -rf ~",
    "rm -rf ~/",
    "rm -rf $HOME",
    // Installs outside the checkout.
    "brew",
    "npm install -g",
    "npm install --global",
    "npm i -g",
    "pip install --user",
    "pip3 install --user",
];

/// The files and folders under the home folder whose writes are refused: keys, every tool's config
/// (Whooper's, Devin's, and git's among them), the Mac's settings, the shells' startup files, and
/// git's global config. A folder ends with `/`.
const HOME: &[&str] = &[
    ".ssh/",
    ".config/",
    "Library/",
    ".gitconfig",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".bashrc",
    ".bash_profile",
    ".profile",
];

/// A path whose writes are refused: `~/`-relative or absolute, and whether it is a folder.
struct Denied {
    path: String,
    folder: bool,
}

/// The paths of HOME, and each of Whooper's state's entries but `runs`, which holds the run folder
/// the agent writes in: its approvals (even before the folder exists), its sessions, locks, and
/// records. A run folder of another review is not covered, since its folder sits beside this one's.
fn paths(state: &Path) -> Vec<Denied> {
    let mut paths: Vec<Denied> = HOME
        .iter()
        .map(|p| Denied {
            path: format!("~/{}", p.trim_end_matches('/')),
            folder: p.ends_with('/'),
        })
        .collect();
    let mut entries = fs_entries(state);
    if !entries.iter().any(|(name, _)| name == "approvals") {
        entries.push(("approvals".into(), true));
    }
    entries.sort();
    paths.extend(
        entries
            .into_iter()
            .filter(|(name, _)| name != "runs")
            .map(|(name, folder)| Denied {
                path: state.join(name).display().to_string(),
                folder,
            }),
    );
    paths
}

/// The names of folder's entries, each with whether it is a folder; none when it can't be read.
fn fs_entries(folder: &Path) -> Vec<(String, bool)> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            (e.file_name().to_string_lossy().into_owned(), folder)
        })
        .collect()
}

/// The rules a Devin review (job `review`) or fix agent (`fixes`) is denied: Whooper's, unless
/// [agents.devin] <job>_deny_replace drops them, then [agents.devin] <job>_deny.
pub fn devin(whooper: &Whooper, job: &str) -> Vec<String> {
    with_config(whooper, "devin", job, || {
        let commands = COMMANDS.iter().map(|c| format!("Exec({c})"));
        let paths = paths(&whooper.state).into_iter().map(|p| {
            if p.folder {
                format!("Write({}/**)", p.path)
            } else {
                format!("Write({})", p.path)
            }
        });
        commands.chain(paths).collect()
    })
}

/// The rules Claude Code's fix agent is denied, as devin's for [agents.claude]. A rule `Bash(sudo *)`
/// refuses each command that starts with the word `sudo`, and Claude Code checks each command of a
/// compound one, such as `cd x && sudo y`; `Bash(sudo)` refuses the word alone. An absolute path
/// starts with `//` in Claude Code's rules.
pub fn claude(whooper: &Whooper) -> Vec<String> {
    with_config(whooper, "claude", "fixes", || {
        let commands = COMMANDS
            .iter()
            .flat_map(|c| [format!("Bash({c})"), format!("Bash({c} *)")]);
        let paths = paths(&whooper.state).into_iter().map(|p| {
            let path = if p.path.starts_with('/') {
                format!("/{}", p.path)
            } else {
                p.path
            };
            if p.folder {
                format!("Edit({path}/**)")
            } else {
                format!("Edit({path})")
            }
        });
        commands.chain(paths).collect()
    })
}

/// Whooper's rules, unless [agents.<agent>] <job>_deny_replace drops them, then the config's
/// <job>_deny.
fn with_config(
    whooper: &Whooper,
    agent: &str,
    job: &str,
    defaults: impl FnOnce() -> Vec<String>,
) -> Vec<String> {
    let key = format!("{job}_deny");
    let mut rules = if whooper.agent_flag(agent, &format!("{key}_replace")) {
        Vec::new()
    } else {
        defaults()
    };
    rules.extend(whooper.agent_list(agent, &key));
    rules
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A Whooper whose state is state and whose agents' tables are agents.
    fn whooper(state: &Path, agents: serde_json::Value) -> Whooper {
        let values = json!({"review": {"timeout_minutes": 45}, "agents": agents});
        let values = values.as_object().unwrap().clone();
        Whooper {
            limits: crate::config::check(&values).unwrap(),
            values,
            dir: state.to_path_buf(),
            state: state.to_path_buf(),
            login: String::new(),
            orgs: vec![],
        }
    }

    #[test]
    fn devin_is_denied_the_commands_and_the_paths_but_its_own_run_folder() {
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(state.path().join("runs/r1")).unwrap();
        std::fs::create_dir_all(state.path().join("locks")).unwrap();
        std::fs::write(state.path().join("rounds.jsonl"), "").unwrap();
        let s = state.path().display();
        let rules = devin(&whooper(state.path(), json!({})), "review");
        for rule in [
            "Exec(sudo)".to_string(),
            "Exec(git push)".into(),
            "Exec(gh pr merge)".into(),
            "Exec(security)".into(),
            "Exec(defaults write)".into(),
            "Exec(pkill)".into(),
            "Exec(rm -rf ~)".into(),
            "Exec(brew)".into(),
            "Exec(pip install --user)".into(),
            "Write(~/.ssh/**)".into(),
            "Write(~/Library/**)".into(),
            "Write(~/.zshrc)".into(),
            "Write(~/.gitconfig)".into(),
            // Its approvals before their folder exists, and each other entry of the state.
            format!("Write({s}/approvals/**)"),
            format!("Write({s}/locks/**)"),
            format!("Write({s}/rounds.jsonl)"),
        ] {
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
        assert!(!rules.iter().any(|r| r.contains("runs")), "{rules:#?}");
        // A smart mode or ask review still runs what a review routinely runs.
        for rule in ["Exec(git)", "Exec(rm)", "Exec(npm install)", "Exec(gh)"] {
            assert!(!rules.iter().any(|r| r == rule), "{rule} in {rules:#?}");
        }
    }

    #[test]
    fn claude_is_denied_the_same_in_its_own_syntax() {
        let state = tempfile::tempdir().unwrap();
        let s = state.path().display();
        let rules = claude(&whooper(state.path(), json!({})));
        for rule in [
            "Bash(sudo)".to_string(),
            "Bash(sudo *)".into(),
            "Bash(git push *)".into(),
            "Bash(rm -rf / *)".into(),
            "Edit(~/.ssh/**)".into(),
            "Edit(~/.zshrc)".into(),
            format!("Edit(/{s}/approvals/**)"),
        ] {
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
    }

    #[test]
    fn the_config_adds_rules_and_replace_drops_the_defaults() {
        let state = tempfile::tempdir().unwrap();
        let added = whooper(
            state.path(),
            json!({"devin": {"review_deny": ["Exec(terraform apply)"]}}),
        );
        let rules = devin(&added, "review");
        assert!(rules.iter().any(|r| r == "Exec(terraform apply)"));
        assert!(rules.iter().any(|r| r == "Exec(sudo)"));
        // The review's list leaves the fix agent's alone.
        assert!(
            !devin(&added, "fixes")
                .iter()
                .any(|r| r == "Exec(terraform apply)")
        );
        let replaced = whooper(
            state.path(),
            json!({"devin": {"fixes_deny": ["Exec(make deploy)"], "fixes_deny_replace": true},
                   "claude": {"fixes_deny_replace": true}}),
        );
        assert_eq!(devin(&replaced, "fixes"), ["Exec(make deploy)"]);
        assert_eq!(claude(&replaced), Vec::<String>::new());
    }
}
