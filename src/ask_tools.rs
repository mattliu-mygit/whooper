//! Whooper's tools for an Ask conversation's agent (src/ask_chat.rs), served over MCP by
//! `whooper mcp --state <state>`, which the agent's CLI starts for each session with the chat's id in
//! eevee-chat's EEVEE_CHAT_ID. Each tool is one of whooper ask-read's reads (src/ask_read.rs), sent to
//! the chat's GitHub reader, the broker its session started (src/agent/broker.rs), which runs it with
//! the user's gh login for the config's repos only: the tool server holds no login, as the agent
//! doesn't. The agent calls them without asking (eevee-chat pre-allows a product's tools), as it may
//! run ask-read itself; they write nothing on GitHub.

use std::path::Path;
use std::sync::OnceLock;

use eevee_chat::tools::{self, Tool};
use serde_json::{Value, json};

use crate::fsx::{self, Result};

/// The chat's GitHub reader, broker::VAR's value: the variable when the CLI passed it on, else the
/// file the host wrote in the chat's folder (ask_chat::READER).
static READER: OnceLock<String> = OnceLock::new();

/// The most of a read's output a tool returns: about 25,000 tokens.
const MOST: usize = 100_000;

/// whooper mcp --state <state>: serves the tools to the CLI on stdin and stdout until it closes them.
pub fn mcp(args: &[String]) -> Result<()> {
    let [flag, state] = args else {
        crate::fail!("usage: whooper mcp --state <state folder>")
    };
    if flag != "--state" {
        crate::fail!("usage: whooper mcp --state <state folder>")
    }
    let state = Path::new(state);
    let failed = |e: eevee_chat::Error| fsx::Exit::new(1, format!("whooper-mcp: {}", e.message));
    let store = eevee_chat::store::FileStore::new(state).map_err(failed)?;
    let chat = tools::chat_from_env().map_err(failed)?;
    let reader = std::env::var(crate::agent::broker::VAR)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            fsx::read_text(
                &eevee_chat::store::FileStore::folder(&store, &chat).join(crate::ask_chat::READER),
            )
        })
        .unwrap_or_default();
    let _ = READER.set(reader.trim().to_string());
    let (input, output) = (std::io::stdin().lock(), std::io::stdout().lock());
    tools::serve(&all(), &store, &chat, input, output).map_err(failed)
}

/// The tools: github_read, pr_checkout, and git_read.
pub fn all() -> Vec<Tool> {
    vec![
        Tool {
            name: "github_read",
            description: "Reads GitHub, read-only, for a repo Whooper reviews, as `ask-read github` does: one of gh's read commands, such as [\"pr\", \"view\", \"12\", \"-R\", \"owner/repo\", \"--comments\"], [\"pr\", \"diff\", \"12\", \"-R\", \"owner/repo\"], [\"pr\", \"list\", \"-R\", \"owner/repo\", \"--search\", \"words\"], [\"search\", \"prs\", \"words\"], or a REST endpoint read with GET, such as [\"repos/owner/repo/pulls/12/files\", \"--jq\", \".[].filename\"]. Returns what gh prints.",
            input_schema: json!({
                "type": "object",
                "properties": {"args": {"type": "array", "items": {"type": "string"}, "minItems": 1}},
                "required": ["args"],
                "additionalProperties": false,
            }),
            run: github_read,
        },
        Tool {
            name: "pr_checkout",
            description: "Fetches pull request `number`'s head into Whooper's clone of `repo` (owner/repo), a repo Whooper reviews, and checks every file of it out read-only, as `ask-read pr` does. Returns the head's commit on its first line and the folder on its second.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {"type": "string"},
                    "number": {"type": "integer", "minimum": 1},
                },
                "required": ["repo", "number"],
                "additionalProperties": false,
            }),
            run: pr_checkout,
        },
        Tool {
            name: "git_read",
            description: "Runs one of git's read commands in Whooper's clone of `repo` (owner/repo), as `ask-read git` does: `subcommand` is log, show, diff, grep, ls-tree, blame, merge-base, or rev-parse, and `args` its arguments, such as [\"--oneline\", \"-n\", \"20\", \"--\", \"src/app.ts\"]. The clone holds the default branch's recent history; bound `-S` and `-G` with `--since` and a path.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {"type": "string"},
                    "subcommand": {"type": "string", "enum": ["log", "show", "diff", "grep", "ls-tree", "blame", "merge-base", "rev-parse"]},
                    "args": {"type": "array", "items": {"type": "string"}},
                },
                "required": ["repo", "subcommand"],
                "additionalProperties": false,
            }),
            run: git_read,
        },
    ]
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn github_read(input: &Value) -> std::result::Result<Value, String> {
    let args = strings(&input["args"]);
    read(
        [
            vec!["github".to_string()],
            crate::gh_reads::with_repo(&args),
        ]
        .concat(),
    )
}

fn pr_checkout(input: &Value) -> std::result::Result<Value, String> {
    let repo = input["repo"].as_str().unwrap_or_default().to_string();
    let number = input["number"].as_u64().unwrap_or_default().to_string();
    read(vec!["pr".into(), repo, number])
}

fn git_read(input: &Value) -> std::result::Result<Value, String> {
    let repo = input["repo"].as_str().unwrap_or_default().to_string();
    let sub = input["subcommand"].as_str().unwrap_or_default().to_string();
    read([vec!["git".into(), repo, sub], strings(&input["args"])].concat())
}

/// Sends args to the chat's GitHub reader and returns what the read printed, or, when it failed,
/// what it printed and why.
fn read(args: Vec<String>) -> std::result::Result<Value, String> {
    let reader = READER.get().map(String::as_str).unwrap_or_default();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = crate::agent::broker::forward_to(reader, &args, &mut out, &mut err)
        .map_err(|e| e.message)?;
    let text = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        match text.char_indices().nth(MOST) {
            Some((at, _)) => format!(
                "{}\n[cut at {MOST} characters; narrow the read]",
                &text[..at]
            ),
            None => text,
        }
    };
    if code == 0 {
        return Ok(json!(text(&out)));
    }
    Err(format!(
        "the read exited {code}: {}{}",
        text(&err),
        text(&out)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tool_has_a_schema_eevee_chat_takes() {
        let tools = all();
        let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
        assert_eq!(names, ["github_read", "pr_checkout", "git_read"]);
        for tool in &tools {
            jsonschema::validator_for(&tool.input_schema).unwrap();
        }
    }

    #[test]
    fn a_read_without_a_reader_says_so() {
        let error = git_read(&json!({"repo": "o/r", "subcommand": "log"})).unwrap_err();
        assert!(error.contains("gets no such reads"), "{error}");
    }
}
