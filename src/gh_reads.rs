//! The GitHub reads `whooper ask-read github` makes with the user's gh login for an agent, which holds
//! no GitHub login of its own (src/agent/broker.rs): an allowlist of gh's read commands, each limited to
//! the repos the config has a [repos] table for. args turns into gh's arguments, every option as one
//! `--name=value` argument and every other word after `--`, so no value reaches gh as an option, and gh
//! runs with them as its own arguments, never through a shell.
//!
//! - `pr view|diff|checks <n>`, `pr list`, and `issue view <n>`, of one repo: -R, a PR's URL, the repo
//!   the caller's checkout fetches from (with_repo), or the config's only repo.
//! - `search prs <words>`, in the repos --repo names, or in every repo of the config. Its words, and
//!   pr list's --search, may not name a repo, org, or user, or use OR, AND, NOT, or parentheses, any of
//!   which could widen the search past those repos.
//! - `repo view <owner/repo>`.
//! - `api <endpoint>` with GET, for an endpoint under repos/<owner>/<repo>/, which an endpoint alone
//!   also names, as `ask-read github repos/example-org/widgets/pulls/12/files`. No GraphQL: a query
//!   can name any repo, and gh sends it as a POST, which could hold a mutation.
//!
//! No --jq expression may read the environment, as gh's jq can with $ENV and env.

use crate::fsx::{Exit, Result};
use eevee_sandbox::spawn::Spawn;

/// The exit code of a read ask-read refuses, which src/agent/broker.rs logs as refused.
pub const REFUSED: i32 = 2;

pub fn refuse(message: impl Into<String>) -> Exit {
    Exit::new(REFUSED, format!("whooper-ask-read: {}", message.into()))
}

/// What an option takes.
#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Nothing,
    /// A repo of the config's.
    Repo,
    /// Words that go into a GitHub search (checked_words).
    Words,
    /// A whole number.
    Number,
    /// Letters, as a state or sort order.
    Word,
    /// Field names, as --json takes.
    Fields,
    /// A jq expression.
    Jq,
    /// A query parameter of api's GET, key=value.
    Field,
}

/// An option a read takes: its names, the long one first, which gh gets.
struct Flag(&'static [&'static str], Takes);

/// What a read's words other than options are.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// A PR's or issue's number, or its URL.
    Number,
    None,
    /// Search words.
    Words,
    /// One repo.
    Repo,
    /// A REST endpoint.
    Endpoint,
}

struct Read {
    command: [&'static str; 2],
    target: Target,
    flags: &'static [Flag],
}

const REPO: Flag = Flag(&["--repo", "-R"], Takes::Repo);
const JSON: Flag = Flag(&["--json"], Takes::Fields);
const JQ: Flag = Flag(&["--jq", "-q"], Takes::Jq);
const LIMIT: Flag = Flag(&["--limit", "-L"], Takes::Number);

const READS: [Read; 8] = [
    Read {
        command: ["pr", "view"],
        target: Target::Number,
        flags: &[REPO, JSON, JQ, Flag(&["--comments", "-c"], Takes::Nothing)],
    },
    Read {
        command: ["pr", "diff"],
        target: Target::Number,
        flags: &[
            REPO,
            Flag(&["--name-only"], Takes::Nothing),
            Flag(&["--patch"], Takes::Nothing),
            Flag(&["--color"], Takes::Word),
        ],
    },
    Read {
        command: ["pr", "checks"],
        target: Target::Number,
        flags: &[REPO, JSON, JQ, Flag(&["--required"], Takes::Nothing)],
    },
    Read {
        command: ["pr", "list"],
        target: Target::None,
        flags: &[
            REPO,
            JSON,
            JQ,
            LIMIT,
            Flag(&["--state", "-s"], Takes::Word),
            Flag(&["--author", "-A"], Takes::Words),
            Flag(&["--assignee", "-a"], Takes::Words),
            Flag(&["--label", "-l"], Takes::Words),
            Flag(&["--base", "-B"], Takes::Words),
            Flag(&["--head", "-H"], Takes::Words),
            Flag(&["--search", "-S"], Takes::Words),
            Flag(&["--draft", "-d"], Takes::Nothing),
        ],
    },
    Read {
        command: ["issue", "view"],
        target: Target::Number,
        flags: &[REPO, JSON, JQ, Flag(&["--comments", "-c"], Takes::Nothing)],
    },
    Read {
        command: ["search", "prs"],
        target: Target::Words,
        flags: &[
            REPO,
            JSON,
            JQ,
            LIMIT,
            Flag(&["--state"], Takes::Word),
            Flag(&["--sort"], Takes::Word),
            Flag(&["--order"], Takes::Word),
            Flag(&["--merged"], Takes::Nothing),
            Flag(&["--draft"], Takes::Nothing),
            Flag(&["--author"], Takes::Words),
            Flag(&["--assignee"], Takes::Words),
            Flag(&["--label"], Takes::Words),
            Flag(&["--base", "-B"], Takes::Words),
            Flag(&["--head", "-H"], Takes::Words),
            Flag(&["--involves"], Takes::Words),
            Flag(&["--reviewed-by"], Takes::Words),
            Flag(&["--review-requested"], Takes::Words),
            Flag(&["--created"], Takes::Words),
            Flag(&["--updated"], Takes::Words),
            Flag(&["--merged-at"], Takes::Words),
        ],
    },
    Read {
        command: ["repo", "view"],
        target: Target::Repo,
        flags: &[JSON, JQ],
    },
    Read {
        command: ["api", ""],
        target: Target::Endpoint,
        flags: &[
            JQ,
            Flag(&["--paginate"], Takes::Nothing),
            Flag(&["--slurp"], Takes::Nothing),
            Flag(&["--include", "-i"], Takes::Nothing),
            Flag(&["--raw-field", "-f"], Takes::Field),
        ],
    },
];

/// The reads, for messages.
fn reads() -> String {
    "gh pr view|diff|checks <n>, gh pr list, gh issue view <n>, gh search prs <words>, gh repo view <owner/repo>, and gh api <repos/owner/repo/...> with GET".into()
}

/// The repo a read names, matched against the config's repos as GitHub matches names, ignoring case.
fn allowed<'a>(repo: &str, repos: &'a [String]) -> Result<&'a str> {
    repos
        .iter()
        .find(|r| r.eq_ignore_ascii_case(repo))
        .map(String::as_str)
        .ok_or_else(|| {
            refuse(format!(
                "{repo} is not a repo Whooper reviews, so ask-read does not read it; it reads {}",
                if repos.is_empty() {
                    "none, since the config has no [repos] table".to_string()
                } else {
                    repos.join(", ")
                }
            ))
        })
}

/// gh's arguments for args, `<group> <command> [args]` or `<endpoint> [args]` for api, reading only
/// repos: see the module's comment.
pub fn gh_args(args: &[String], repos: &[String]) -> Result<Vec<String>> {
    let (read, rest) = match args {
        [first, rest @ ..] if first == "api" => (&READS[7], rest),
        [first, ..] if first.contains('/') => (&READS[7], args),
        [group, command, rest @ ..] => match READS
            .iter()
            .find(|r| r.command == [group.as_str(), command.as_str()])
        {
            Some(read) => (read, rest),
            None => {
                return Err(refuse(format!(
                    "gh {group} {command} is not a read Whooper makes for agents, which hold no GitHub login of their own; Whooper reads {} for them, each of a repo it reviews",
                    reads()
                )));
            }
        },
        _ => {
            return Err(refuse(format!(
                "usage: gh or whooper ask-read github with one of {}",
                reads()
            )));
        }
    };
    let mut passed: Vec<String> = vec![];
    let mut named: Vec<&str> = vec![];
    let mut words: Vec<&str> = vec![];
    let mut rest = rest.iter();
    let mut options = true;
    while let Some(arg) = rest.next() {
        if !options || !arg.starts_with('-') || arg == "-" {
            words.push(arg);
            continue;
        }
        if arg == "--" {
            options = false;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if arg.starts_with("--") => (name, Some(value)),
            _ => (arg.as_str(), None),
        };
        let Some(Flag(names, takes)) = read.flags.iter().find(|f| f.0.contains(&name)) else {
            return Err(refuse(format!(
                "{arg} is not an option ask-read passes to gh {}, which only reads; it takes {}",
                read.command.join(" ").trim(),
                read.flags
                    .iter()
                    .map(|f| f.0.join("/"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        };
        let long = names[0];
        if *takes == Takes::Nothing {
            if inline.is_some() {
                return Err(refuse(format!("{long} takes no value")));
            }
            passed.push(long.to_string());
            continue;
        }
        let value = match inline {
            Some(value) => value,
            None => rest
                .next()
                .ok_or_else(|| refuse(format!("{arg} needs a value")))?,
        };
        checked(long, *takes, value)?;
        if *takes == Takes::Repo {
            named.push(allowed(value, repos)?);
        } else {
            passed.push(format!("{long}={value}"));
        }
    }
    let [group, command] = read.command;
    let mut gh: Vec<String> = vec![group.into()];
    match read.target {
        Target::Number | Target::None => {
            let mut repo = None;
            let mut number = None;
            if read.target == Target::Number {
                let [word] = words[..] else {
                    return Err(refuse(format!(
                        "gh {group} {command} takes one {group}'s number or URL"
                    )));
                };
                let (from_url, n) = number_of(word)?;
                repo = from_url.map(|r| allowed(&r, repos)).transpose()?;
                number = Some(n);
            } else if let Some(word) = words.first() {
                return Err(refuse(format!(
                    "gh {group} {command} takes no {word}; give what to list with its options"
                )));
            }
            let repo = match (repo, named.as_slice()) {
                (Some(url), [given]) if url != *given => {
                    return Err(refuse(format!(
                        "the URL names {url}, and --repo names {given}"
                    )));
                }
                (Some(url), [] | [_]) => url,
                (None, [given]) => given,
                (None, []) if repos.len() == 1 => repos[0].as_str(),
                _ => {
                    return Err(refuse(format!(
                        "name the repo with -R <owner/repo>, one of {}",
                        repos.join(", ")
                    )));
                }
            };
            gh.push(command.into());
            gh.extend(passed);
            gh.push(format!("--repo={repo}"));
            if let Some(n) = number {
                gh.extend(["--".into(), n]);
            }
        }
        Target::Words => {
            for word in &words {
                checked_words(word)?;
            }
            if words.is_empty() {
                return Err(refuse(
                    "gh search prs needs words to search for, such as a title's words or is:open",
                ));
            }
            gh.push(command.into());
            gh.extend(passed);
            let all: Vec<&str> = repos.iter().map(String::as_str).collect();
            for repo in if named.is_empty() { all } else { named } {
                gh.push(format!("--repo={repo}"));
            }
            gh.push("--".into());
            gh.extend(words.iter().map(|w| w.to_string()));
        }
        Target::Repo => {
            let [word] = words[..] else {
                return Err(refuse("gh repo view takes one <owner/repo>"));
            };
            let repo = allowed(word, repos)?;
            gh.push(command.into());
            gh.extend(passed);
            gh.extend(["--".into(), repo.into()]);
        }
        Target::Endpoint => {
            let [word] = words[..] else {
                return Err(refuse(
                    "gh api takes one endpoint, such as repos/<owner>/<repo>/pulls/<n>/files",
                ));
            };
            let endpoint = endpoint(word, repos)?;
            gh.push("--method=GET".into());
            gh.extend(passed);
            gh.extend(["--".into(), endpoint]);
        }
    }
    Ok(gh)
}

/// The repo a PR's or issue's URL names, if it is one, and its number.
fn number_of(word: &str) -> Result<(Option<String>, String)> {
    let digits = |s: &str| !s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit());
    if digits(word) {
        return Ok((None, word.to_string()));
    }
    let path = ["https://github.com/", "http://github.com/", "github.com/"]
        .iter()
        .find_map(|p| word.strip_prefix(p));
    if let Some(path) = path
        && let [owner, name, "pull" | "pulls" | "issues", n, ..] =
            path.split(['/', '#', '?']).collect::<Vec<_>>()[..]
        && digits(n)
    {
        return Ok((Some(format!("{owner}/{name}")), n.to_string()));
    }
    Err(refuse(format!(
        "{word} is not a PR's or issue's number or github.com URL"
    )))
}

/// Refuses a value an option of takes may not hold.
fn checked(name: &str, takes: Takes, value: &str) -> Result<()> {
    let fits = |ok: fn(char) -> bool| !value.is_empty() && value.chars().all(ok);
    let fine = match takes {
        Takes::Nothing | Takes::Repo => true,
        Takes::Words => return checked_words(value),
        Takes::Number => value.len() <= 6 && fits(|c| c.is_ascii_digit()),
        Takes::Word => fits(|c| c.is_ascii_alphabetic() || c == '-' || c == '_'),
        Takes::Fields => fits(|c| c.is_ascii_alphanumeric() || c == '_' || c == ','),
        Takes::Jq => {
            if value.to_lowercase().contains("env") {
                return Err(refuse(format!(
                    "{name} {value} could read the environment, as $ENV and env do, which ask-read refuses"
                )));
            }
            true
        }
        Takes::Field => value.split_once('=').is_some_and(|(key, _)| {
            !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_[]".contains(c))
        }),
    };
    if fine {
        Ok(())
    } else {
        Err(refuse(format!("{name} does not take {value}")))
    }
}

/// Refuses search words that could widen a search past the repos it names: a repo:, org:, or user:
/// qualifier, OR, AND, NOT, or parentheses.
fn checked_words(words: &str) -> Result<()> {
    for word in words.split_whitespace() {
        let lower = word.to_lowercase();
        if ["repo:", "org:", "user:", "owner:"]
            .iter()
            .any(|q| lower.contains(q))
        {
            return Err(refuse(format!(
                "{word} names a repo, org, or user; ask-read searches only the repos Whooper reviews, which --repo names"
            )));
        }
        if ["or", "and", "not"].contains(&lower.as_str()) || word.contains(['(', ')']) {
            return Err(refuse(format!(
                "ask-read refuses {word} in a search: OR, AND, NOT, and parentheses could widen it past the repos Whooper reviews"
            )));
        }
    }
    Ok(())
}

/// endpoint as gh api gets it, without a leading /, when it is a REST path under repos/<owner>/<repo>
/// of one of repos with no . or .. part, no % escape, and no {owner} placeholder.
fn endpoint(endpoint: &str, repos: &[String]) -> Result<String> {
    let trimmed = endpoint.strip_prefix('/').unwrap_or(endpoint);
    let (path, query) = trimmed.split_once('?').unwrap_or((trimmed, ""));
    let parts: Vec<&str> = path.split('/').collect();
    let part_ok = |p: &&str| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-@+=,~".contains(c))
    };
    let query_ok = query
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-~=&,+:%/@".contains(c));
    match parts[..] {
        ["repos", owner, name, ..] if parts.iter().all(part_ok) && query_ok => {
            allowed(&format!("{owner}/{name}"), repos)?;
            Ok(trimmed.to_string())
        }
        _ => Err(refuse(format!(
            "{endpoint} is not a REST path under repos/<owner>/<repo>/ of a repo Whooper reviews, such as repos/{}/pulls/<n>/files; ask-read reads GitHub's REST API with GET only, and no GraphQL",
            repos.first().map_or("<owner>/<repo>", String::as_str)
        ))),
    }
}

/// args with --repo=<owner/repo> added for a pr or issue read that names no repo, when the current
/// folder's git remote origin is that repo on github.com, as gh itself would find it. The trusted side
/// checks the repo like any other (gh_args).
pub fn with_repo(args: &[String]) -> Vec<String> {
    let mut args = args.to_vec();
    let names_repo = args.iter().any(|a| {
        a == "-R" || a == "--repo" || a.starts_with("--repo=") || a.contains("github.com/")
    });
    if names_repo || !matches!(args.first().map(String::as_str), Some("pr" | "issue")) {
        return args;
    }
    let out = std::process::Command::new("git")
        .args(["remote", "get-url", "origin"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn_locked()
        .and_then(std::process::Child::wait_with_output);
    let url = out
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let repo = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|p| url.strip_prefix(p))
    .map(|r| r.trim_end_matches('/').trim_end_matches(".git").to_string());
    if let Some(repo) = repo.filter(|r| r.split('/').count() == 2) {
        args.push(format!("--repo={repo}"));
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repos() -> Vec<String> {
        vec![
            "example-org/widgets".into(),
            "example-org/other-repo".into(),
        ]
    }

    fn gh(args: &[&str]) -> Result<Vec<String>> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        gh_args(&args, &repos())
    }

    fn ok(args: &[&str]) -> String {
        match gh(args) {
            Ok(gh) => gh.join(" "),
            Err(e) => panic!("{args:?}: {}", e.message),
        }
    }

    fn refused(args: &[&str], why: &str) {
        match gh(args) {
            Ok(gh) => panic!("{args:?} ran gh {gh:?}"),
            Err(e) => {
                assert_eq!(e.code, REFUSED, "{args:?}");
                assert!(e.message.contains(why), "{args:?}: {}", e.message);
            }
        }
    }

    #[test]
    fn each_read_passes_its_options_as_one_argument_each_and_its_words_after_a_double_dash() {
        assert_eq!(
            ok(&[
                "pr",
                "view",
                "12",
                "-R",
                "example-org/widgets",
                "--json",
                "title,body",
                "-c"
            ]),
            "pr view --json=title,body --comments --repo=example-org/widgets -- 12"
        );
        assert_eq!(
            ok(&[
                "pr",
                "diff",
                "https://github.com/example-org/widgets/pull/12/files",
                "--name-only"
            ]),
            "pr diff --name-only --repo=example-org/widgets -- 12"
        );
        assert_eq!(
            ok(&["pr", "checks", "12", "--repo=EXAMPLE-ORG/WIDGETS"]),
            "pr checks --repo=example-org/widgets -- 12"
        );
        assert_eq!(
            ok(&[
                "pr",
                "list",
                "-R",
                "example-org/widgets",
                "--author",
                "@me",
                "--state",
                "open",
                "-L",
                "5"
            ]),
            "pr list --author=@me --state=open --limit=5 --repo=example-org/widgets"
        );
        assert_eq!(
            ok(&["issue", "view", "7", "-R", "example-org/other-repo"]),
            "issue view --repo=example-org/other-repo -- 7"
        );
        assert_eq!(
            ok(&[
                "search", "prs", "rows", "stack", "--state", "open", "--json", "number"
            ]),
            "search prs --state=open --json=number --repo=example-org/widgets --repo=example-org/other-repo -- rows stack"
        );
        assert_eq!(
            ok(&[
                "search",
                "prs",
                "--repo",
                "example-org/widgets",
                "--",
                "-label:bug",
                "rows"
            ]),
            "search prs --repo=example-org/widgets -- -label:bug rows"
        );
        assert_eq!(
            ok(&[
                "repo",
                "view",
                "example-org/widgets",
                "--json",
                "defaultBranchRef"
            ]),
            "repo view --json=defaultBranchRef -- example-org/widgets"
        );
        assert_eq!(
            ok(&[
                "repos/example-org/widgets/pulls/12/files",
                "--jq",
                ".[].filename",
                "-f",
                "per_page=100",
                "--paginate"
            ]),
            "api --method=GET --jq=.[].filename --raw-field=per_page=100 --paginate -- repos/example-org/widgets/pulls/12/files"
        );
        assert_eq!(
            ok(&[
                "api",
                "/repos/example-org/widgets/contents/a/b.go?ref=feature/x"
            ]),
            "api --method=GET -- repos/example-org/widgets/contents/a/b.go?ref=feature/x"
        );
        // A GitHub stack's PRs, which a stack link names.
        assert_eq!(
            ok(&["api", "repos/example-org/widgets/stacks/4620"]),
            "api --method=GET -- repos/example-org/widgets/stacks/4620"
        );
    }

    #[test]
    fn a_read_that_names_no_repo_reads_the_only_repo_of_the_config_or_is_refused() {
        let one = vec!["example-org/widgets".to_string()];
        let args: Vec<String> = ["pr", "view", "3"].iter().map(|a| a.to_string()).collect();
        assert_eq!(
            gh_args(&args, &one).unwrap().join(" "),
            "pr view --repo=example-org/widgets -- 3"
        );
        refused(&["pr", "view", "3"], "name the repo with -R <owner/repo>");
    }

    #[test]
    fn reads_of_other_repos_writes_and_unknown_commands_and_options_are_refused() {
        let other = "is not a repo Whooper reviews";
        refused(&["pr", "view", "1", "-R", "other/repo"], other);
        refused(
            &["pr", "view", "https://github.com/other/repo/pull/1"],
            other,
        );
        refused(
            &[
                "pr",
                "view",
                "https://github.com/example-org/widgets/pull/1",
                "-R",
                "example-org/other-repo",
            ],
            "the URL names example-org/widgets",
        );
        refused(&["search", "prs", "x", "--repo", "other/repo"], other);
        refused(&["repo", "view", "other/repo"], other);
        refused(&["api", "repos/other/repo/pulls"], other);
        let not_read = "is not a read Whooper makes for agents";
        for args in [
            &["pr", "comment", "1", "--body", "hi"][..],
            &["pr", "review", "1", "--approve"],
            &["pr", "merge", "1"],
            &["pr", "checkout", "1"],
            &["issue", "create"],
            &["auth", "token"],
            &["repo", "clone", "example-org/widgets"],
            &["auth", "status"],
        ] {
            refused(args, not_read);
        }
        refused(
            &["pr", "view", "1", "--web"],
            "is not an option ask-read passes to gh pr view",
        );
        refused(
            &["pr", "view", "1", "-Rexample-org/widgets"],
            "is not an option",
        );
        refused(
            &["pr", "view", "1; rm -rf /"],
            "is not a PR's or issue's number",
        );
        refused(
            &["pr", "view", "--", "-R"],
            "is not a PR's or issue's number",
        );
        refused(&["pr", "view", "1", "2"], "takes one pr's number");
        refused(&["pr", "list", "--limit", "5; x"], "--limit does not take");
        refused(
            &["pr", "view", "1", "--json", "title --web"],
            "--json does not take",
        );
    }

    #[test]
    fn api_reads_only_rest_paths_of_the_configs_repos_with_get() {
        let path = "is not a REST path under repos/<owner>/<repo>/";
        for endpoint in [
            "graphql",
            "user",
            "search/code",
            "https://api.github.com/repos/example-org/widgets",
            "repos/example-org/widgets/../../user",
            "repos/example-org/widgets/./pulls",
            "repos/example-org/widgets/%2e%2e/x",
            "repos/{owner}/{repo}/pulls",
            "repos/example-org/widgets/pulls#x",
            "repos/example-org/widgets//pulls",
            "repos/example-org",
            "orgs/example-org/members",
        ] {
            refused(&["api", endpoint], path);
        }
        for args in [
            &[
                "api",
                "repos/example-org/widgets/issues/1/comments",
                "-X",
                "POST",
            ][..],
            &[
                "api",
                "repos/example-org/widgets/issues/1/comments",
                "--method=PATCH",
            ],
            &[
                "api",
                "repos/example-org/widgets/pulls/1",
                "--input",
                "body.json",
            ],
            &[
                "api",
                "repos/example-org/widgets/issues/1/comments",
                "-F",
                "body=@/etc/passwd",
            ],
            &[
                "api",
                "repos/example-org/widgets/pulls/1",
                "-H",
                "X-HTTP-Method-Override: DELETE",
            ],
            &[
                "api",
                "repos/example-org/widgets/pulls/1",
                "--hostname",
                "evil.example.com",
            ],
        ] {
            refused(args, "is not an option ask-read passes to gh api");
        }
        refused(
            &["api", "repos/example-org/widgets", "-f", "=x"],
            "--raw-field does not take",
        );
        refused(
            &[
                "api",
                "repos/example-org/widgets",
                "repos/example-org/other-repo",
            ],
            "takes one endpoint",
        );
    }

    #[test]
    fn search_words_that_could_widen_a_search_past_the_repos_are_refused() {
        let names = "names a repo, org, or user";
        refused(&["search", "prs", "x", "repo:other/repo"], names);
        refused(&["search", "prs", "--", "-repo:example-org/widgets"], names);
        refused(&["search", "prs", "x org:other"], names);
        refused(&["search", "prs", "x", "--author", "me user:other"], names);
        refused(
            &[
                "pr",
                "list",
                "-R",
                "example-org/widgets",
                "--search",
                "x repo:other/repo",
            ],
            names,
        );
        let widen = "could widen it past the repos Whooper reviews";
        refused(&["search", "prs", "a", "OR", "b"], widen);
        refused(&["search", "prs", "a not b"], widen);
        refused(&["search", "prs", "(a)"], widen);
        refused(
            &[
                "pr",
                "list",
                "--search",
                "a OR b",
                "-R",
                "example-org/widgets",
            ],
            widen,
        );
        refused(&["search", "prs"], "needs words to search for");
    }

    #[test]
    fn a_jq_expression_that_reads_the_environment_is_refused() {
        for jq in ["$ENV.HOME", "env.HOME", "$ENV | keys"] {
            refused(
                &[
                    "pr",
                    "view",
                    "1",
                    "-R",
                    "example-org/widgets",
                    "--json",
                    "number",
                    "--jq",
                    jq,
                ],
                "could read the environment",
            );
        }
        refused(
            &["api", "repos/example-org/widgets", "-q", "$ENV"],
            "could read the environment",
        );
    }
}
