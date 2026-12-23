//! What a Devin review and fix agent, and Claude Code's fix agent, are refused without asking on
//! this Mac, at every level: at full, the default, where nothing asks (config::ReviewLevel), these
//! rules are all that stops the agent. README.md (What reviews and fixes may not do) says why each
//! group is here.
//!
//! The commands and the home folder's paths are eevee-chat's base deny list
//! (eevee_chat::deny::COMMANDS and HOME), which an Ask conversation's agent is refused too, so a
//! rule added there holds for every agent Whooper starts. On top of it, Whooper refuses its own
//! state, but `runs`, where the review's run folder is.
//!
//! The rules are of two kinds. A command is refused by the words it starts with, as each CLI's rules
//! match a command (Devin's `Exec(git push)`, Claude Code's `Bash(git push *)`). A file or folder is
//! refused to the CLI's own file-editing tools (Devin's `Write(...)`, Claude Code's `Edit(...)`);
//! neither CLI checks a shell command's paths against those rules, so a shell command such as
//! `rm -rf ~/.ssh` is stopped only when its words match a command rule. Deny rules beat allow rules,
//! so a folder holding the review's own run folder, as Whooper's state does, can't be denied whole:
//! each of the state's entries but `runs` is denied instead.
//!
//! A denied call ends a Devin run at once, exit 0 with no answer (seen with `pkill` on 2026-12-19),
//! rather than refusing that call and going on, so Devin gets each rule eevee's hook can evaluate as
//! a reject rule (DevinRules), which tells the agent no and lets it go on; eevee keeps them as deny
//! rules too, which still end the run on a call the hook lets through. The agent's prompt names the
//! same list (note) for it to stay clear of. On a provider an agent gets only the config's own rules: the
//! list guards this Mac's keys, settings, processes, and Whooper's state, none of which the
//! environment holds; it holds no GitHub login, and it reaches only work_network, so the
//! environment itself is the boundary there. Whooper's gh only reads and the agent holds no GitHub
//! login on this Mac either, so the list's pushes and GitHub writes fail anyway; they are refused
//! in case either changes.

use std::path::Path;

use eevee_chat::deny::{COMMANDS, HOME};

use crate::config::Whooper;

/// A path whose writes are refused: `~/`-relative or absolute, and whether it is a folder.
struct Denied {
    path: String,
    folder: bool,
}

/// The paths of HOME, and each of Whooper's state's entries but `runs`, which holds the run folder
/// the agent writes in: its approvals and its chats, where a chat's approvals wait (each even
/// before its folder exists), its sessions, locks, and records. A run folder of another review is
/// not covered, since its folder sits beside this one's.
fn paths(state: &Path) -> Vec<Denied> {
    let mut paths: Vec<Denied> = HOME
        .iter()
        .map(|p| Denied {
            path: format!("~/{}", p.trim_end_matches('/')),
            folder: p.ends_with('/'),
        })
        .collect();
    let mut entries = fs_entries(state);
    for always in ["approvals", "chats"] {
        if !entries.iter().any(|(name, _)| name == always) {
            entries.push((always.into(), true));
        }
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

/// The rules a Devin review or fix agent is refused, split as eevee's DevinOptions takes them.
#[derive(Debug, Default, PartialEq)]
pub struct DevinRules {
    /// The rules eevee's hook rejects while the run goes on: `Exec`, `Write`, and `Read`, which
    /// are all of Whooper's own.
    pub reject: Vec<String>,
    /// The config's other rules, such as `mcp__x__*`: a call one names ends the run.
    pub deny: Vec<String>,
}

/// The rules a Devin review (job `review`) or fix agent (`fixes`) is refused: Whooper's, but on a
/// provider or when [agents.devin] <job>_deny_replace drops them, then [agents.devin] <job>_deny.
/// A denied call ends a Devin run with no answer, so each rule eevee's hook can evaluate is
/// rejected instead (DevinRules::reject): the agent is told no and goes on.
pub fn devin(whooper: &Whooper, job: &str, on_provider: bool) -> DevinRules {
    let (reject, deny) = devin_rules(whooper, job, on_provider)
        .into_iter()
        .partition(|rule| rejectable(rule));
    DevinRules { reject, deny }
}

/// Whether eevee's reject hook evaluates rule: `Exec`, `Write`, or `Read`, with something inside
/// its parentheses, as eevee's DevinOptions::reject takes them.
fn rejectable(rule: &str) -> bool {
    ["Exec", "Write", "Read"].iter().any(|kind| {
        (rule.strip_prefix(kind))
            .and_then(|rest| rest.strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|inside| !inside.trim().is_empty())
    })
}

/// devin's rules, in one list.
fn devin_rules(whooper: &Whooper, job: &str, on_provider: bool) -> Vec<String> {
    with_config(whooper, "devin", job, on_provider, || {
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
pub fn claude(whooper: &Whooper, on_provider: bool) -> Vec<String> {
    with_config(whooper, "claude", "fixes", on_provider, || {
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

/// What an agent's prompt says it is refused, as devin and claude deny it for agent's job (the same
/// switches decide both), so it doesn't try them: a call they refuse ends a Devin run with no
/// answer. Nothing when nothing is refused.
pub fn note(whooper: &Whooper, agent: &str, job: &str, on_provider: bool) -> String {
    let defaults = whoopers_rules(whooper, agent, job, on_provider);
    let mut refused = Vec::new();
    if defaults {
        refused.push(format!(
            "any command that starts with {}",
            quoted(COMMANDS.iter())
        ));
        refused.push(format!(
            "writes with your file-editing tools to {}, or to anything in `{}` but its `runs` folder",
            quoted(HOME.iter().map(|p| format!("~/{p}"))),
            whooper.state.display()
        ));
    }
    let added = whooper.agent_list(agent, &format!("{job}_deny"));
    if !added.is_empty() {
        refused.push(format!("what these rules name: {}", quoted(added)));
    }
    if refused.is_empty() {
        return String::new();
    }
    let kill = if defaults {
        " To stop a process you started, `kill` its process ID."
    } else {
        ""
    };
    format!(
        "\nThis run refuses you {}. A refused call can end your run before you answer, so don't run them, not even to see whether they work.{kill}\n",
        refused.join("; and ")
    )
}

/// items, each in backticks, separated by commas.
fn quoted(items: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    items
        .into_iter()
        .map(|i| format!("`{i}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whooper's rules, unless the run is on a provider or [agents.<agent>] <job>_deny_replace drops
/// them, then the config's <job>_deny.
fn with_config(
    whooper: &Whooper,
    agent: &str,
    job: &str,
    on_provider: bool,
    defaults: impl FnOnce() -> Vec<String>,
) -> Vec<String> {
    let mut rules = if whoopers_rules(whooper, agent, job, on_provider) {
        defaults()
    } else {
        Vec::new()
    };
    rules.extend(whooper.agent_list(agent, &format!("{job}_deny")));
    rules
}

/// Whether agent's job is denied Whooper's rules: on this Mac, unless [agents.<agent>]
/// <job>_deny_replace drops them.
fn whoopers_rules(whooper: &Whooper, agent: &str, job: &str, on_provider: bool) -> bool {
    !on_provider && !whooper.agent_flag(agent, &format!("{job}_deny_replace"))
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
            fixes_auto: true,
        }
    }

    #[test]
    fn devin_is_denied_the_commands_and_the_paths_but_its_own_run_folder() {
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(state.path().join("runs/r1")).unwrap();
        std::fs::create_dir_all(state.path().join("locks")).unwrap();
        std::fs::write(state.path().join("rounds.jsonl"), "").unwrap();
        let s = state.path().display();
        let rules = devin(&whooper(state.path(), json!({})), "review", false).reject;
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
            // eevee-chat's GitHub writes and agent config, which Whooper's own list lacked.
            "Exec(gh auth)".into(),
            "Exec(gh repo delete)".into(),
            "Exec(gh secret)".into(),
            "Write(~/.claude/settings.json)".into(),
            "Write(~/.claude/hooks/**)".into(),
            "Write(~/.claude.json)".into(),
            "Write(~/.codex/**)".into(),
            // Its approvals and its chats' before their folders exist, and each other entry of
            // the state.
            format!("Write({s}/approvals/**)"),
            format!("Write({s}/chats/**)"),
            format!("Write({s}/locks/**)"),
            format!("Write({s}/rounds.jsonl)"),
        ] {
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
        assert!(!rules.iter().any(|r| r.contains("runs")), "{rules:#?}");
        // eevee-chat's base list whole: each of its commands and home paths.
        for command in COMMANDS {
            assert!(rules.contains(&format!("Exec({command})")), "no {command}");
        }
        for path in HOME {
            let rule = match path.strip_suffix('/') {
                Some(folder) => format!("Write(~/{folder}/**)"),
                None => format!("Write(~/{path})"),
            };
            assert!(rules.contains(&rule), "no {rule} in {rules:#?}");
        }
        // A smart mode or ask review still runs what a review routinely runs.
        for rule in ["Exec(git)", "Exec(rm)", "Exec(npm install)", "Exec(gh)"] {
            assert!(!rules.iter().any(|r| r == rule), "{rule} in {rules:#?}");
        }
    }

    #[test]
    fn claude_is_denied_the_same_in_its_own_syntax() {
        let state = tempfile::tempdir().unwrap();
        let s = state.path().display();
        let rules = claude(&whooper(state.path(), json!({})), false);
        for rule in [
            "Bash(sudo)".to_string(),
            "Bash(sudo *)".into(),
            "Bash(git push *)".into(),
            "Bash(rm -rf / *)".into(),
            "Edit(~/.ssh/**)".into(),
            "Edit(~/.zshrc)".into(),
            format!("Edit(/{s}/approvals/**)"),
            format!("Edit(/{s}/chats/**)"),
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
        let rules = devin(&added, "review", false).reject;
        assert!(rules.iter().any(|r| r == "Exec(terraform apply)"));
        assert!(rules.iter().any(|r| r == "Exec(sudo)"));
        // The review's list leaves the fix agent's alone.
        assert!(
            !devin(&added, "fixes", false)
                .reject
                .iter()
                .any(|r| r == "Exec(terraform apply)")
        );
        let replaced = whooper(
            state.path(),
            json!({"devin": {"fixes_deny": ["Exec(make deploy)"], "fixes_deny_replace": true},
                   "claude": {"fixes_deny_replace": true}}),
        );
        assert_eq!(
            devin(&replaced, "fixes", false).reject,
            ["Exec(make deploy)"]
        );
        assert_eq!(claude(&replaced, false), Vec::<String>::new());
    }

    #[test]
    fn devins_rules_are_rejected_but_those_the_hook_cant_evaluate() {
        let state = tempfile::tempdir().unwrap();
        let added = whooper(
            state.path(),
            json!({"devin": {"review_deny": ["Exec(terraform apply)", "mcp__deploy__*", "exec", "Exec()", "Edit(x)"]}}),
        );
        let rules = devin(&added, "review", false);
        assert!(rules.reject.iter().any(|r| r == "Exec(pkill)"), "{rules:?}");
        assert!(
            rules.reject.iter().any(|r| r == "Write(~/.ssh/**)"),
            "{rules:?}"
        );
        assert_eq!(rules.reject.last().unwrap(), "Exec(terraform apply)");
        assert_eq!(rules.deny, ["mcp__deploy__*", "exec", "Exec()", "Edit(x)"]);
    }

    #[test]
    fn on_a_provider_only_the_configs_rules_are_denied() {
        let state = tempfile::tempdir().unwrap();
        let plain = whooper(state.path(), json!({}));
        assert_eq!(devin(&plain, "review", true), DevinRules::default());
        assert_eq!(claude(&plain, true), Vec::<String>::new());
        let added = whooper(
            state.path(),
            json!({"devin": {"review_deny": ["Exec(terraform apply)"]}}),
        );
        assert_eq!(
            devin(&added, "review", true).reject,
            ["Exec(terraform apply)"]
        );
    }

    #[test]
    fn the_note_names_what_is_denied_and_on_a_provider_only_the_configs_rules() {
        let state = tempfile::tempdir().unwrap();
        let s = state.path().display();
        let added = whooper(
            state.path(),
            json!({"devin": {"fixes_deny": ["Exec(terraform apply)"]}}),
        );
        let text = note(&added, "devin", "fixes", false);
        for command in COMMANDS {
            assert!(
                text.contains(&format!("`{command}`")),
                "no {command} in {text}"
            );
        }
        for word in [
            "`~/.ssh/`".to_string(),
            "`~/.zshrc`".into(),
            format!("`{s}`"),
            "`runs`".into(),
            "`Exec(terraform apply)`".into(),
            "`kill`".into(),
        ] {
            assert!(text.contains(&word), "no {word} in {text}");
        }
        // On a provider only the config's rules are refused, and named.
        let there = note(&added, "devin", "fixes", true);
        assert!(there.contains("`Exec(terraform apply)`"), "{there}");
        assert!(!there.contains("`pkill`"), "{there}");
        assert_eq!(
            note(&whooper(state.path(), json!({})), "devin", "fixes", true),
            ""
        );
        // The review's list leaves the fix agent's note alone.
        assert!(!note(&added, "devin", "review", false).contains("terraform"));
        let replaced = whooper(
            state.path(),
            json!({"devin": {"fixes_deny": ["Exec(make deploy)"], "fixes_deny_replace": true},
                   "claude": {"fixes_deny_replace": true}}),
        );
        let text = note(&replaced, "devin", "fixes", false);
        assert!(text.contains("`Exec(make deploy)`"), "{text}");
        assert!(!text.contains("`sudo`"), "{text}");
        assert_eq!(note(&replaced, "claude", "fixes", false), "");
    }
}
