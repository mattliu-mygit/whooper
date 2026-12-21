//! Which skills a review loads. Each [[review.skill_sets]] rule names path globs and the skills for
//! the files they match, and [review] skills covers every file no rule matches. A PR whose files
//! fall under one rule, or under none, loads that one list; a PR whose files fall under several
//! loads them all, and its prompt says which skills go with which files.

use regex::Regex;
use serde_json::Value;

use crate::config::{config_path, table};
use crate::fail;
use crate::fsx::{Object, Result};

/// The skill whose Peer mode drops findings that are cheap to change later. A rule's skills that
/// leave it out, such as a frontend skill that wants every nit raised, are reviewed outside it.
const PEER: &str = "multi-angle-review";

/// One list of skills and the files it covers: those matching `paths`, or with None the files no
/// rule matched.
#[derive(Debug, PartialEq)]
pub struct Group {
    pub paths: Option<Vec<String>>,
    pub skills: Vec<String>,
}

/// The skill lists a review's changed files fall under: the rules in config order, then [review]
/// skills.
#[derive(Debug, PartialEq)]
pub struct Selection {
    pub groups: Vec<Group>,
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(String::from))
        .collect()
}

/// [review] skills, the list for the files no rule matches.
pub fn default(values: &Object) -> Vec<String> {
    strings(table(values, "review").get("skills")).unwrap_or_default()
}

fn rules(values: &Object) -> Vec<Group> {
    let Some(sets) = table(values, "review")
        .get("skill_sets")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    sets.iter()
        .filter_map(|set| {
            Some(Group {
                paths: Some(strings(set.get("paths"))?),
                skills: strings(set.get("skills"))?,
            })
        })
        .collect()
}

/// Fails unless each [[review.skill_sets]] has `paths` and `skills`, each a list of one or more
/// strings.
pub fn check(values: &Object) -> Result<()> {
    let Some(sets) = table(values, "review").get("skill_sets") else {
        return Ok(());
    };
    let listed = |set: &Value, key: &str| strings(set.get(key)).is_some_and(|l| !l.is_empty());
    let fits = sets.as_array().is_some_and(|sets| {
        sets.iter()
            .all(|s| listed(s, "paths") && listed(s, "skills"))
    });
    if !fits {
        fail!(
            "whooper: each [[review.skill_sets]] takes paths, a list of path globs such as [\"frontends/**\"], and skills, a list of skill names; see {}",
            config_path().display()
        )
    }
    Ok(())
}

/// A path glob as a regex over a whole path: `**` matches any run of folders, `*` and `?` match
/// within one folder or file name, and every other character matches itself.
pub(crate) fn glob(pattern: &str) -> Regex {
    let mut re = String::from("^");
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        let (part, len) = if rest.starts_with("**/") {
            ("(?:.*/)?".to_string(), 3)
        } else if rest.starts_with("**") {
            (".*".to_string(), 2)
        } else if c == '*' {
            ("[^/]*".to_string(), 1)
        } else if c == '?' {
            ("[^/]".to_string(), 1)
        } else {
            (regex::escape(&c.to_string()), c.len_utf8())
        };
        re.push_str(&part);
        rest = &rest[len..];
    }
    re.push('$');
    Regex::new(&re).expect("every literal character is escaped")
}

/// The skill lists for a PR's changed files. Each file takes the first rule with a glob that matches
/// it, else [review] skills. A PR with no changed files takes [review] skills.
pub fn select(values: &Object, changed: &[&str]) -> Selection {
    let rules: Vec<(Vec<Regex>, Group)> = rules(values)
        .into_iter()
        .map(|g| (g.paths.iter().flatten().map(|p| glob(p)).collect(), g))
        .collect();
    let mut used = vec![false; rules.len()];
    let mut rest = changed.is_empty();
    for file in changed {
        match rules
            .iter()
            .position(|(globs, _)| globs.iter().any(|g| g.is_match(file)))
        {
            Some(i) => used[i] = true,
            None => rest = true,
        }
    }
    let mut groups: Vec<Group> = rules
        .into_iter()
        .zip(used)
        .filter(|(_, used)| *used)
        .map(|((_, g), _)| g)
        .collect();
    if rest {
        groups.push(Group {
            paths: None,
            skills: default(values),
        });
    }
    Selection { groups }
}

/// Skill names as a prompt names them: "`a`, `b`".
pub fn quoted(skills: &[String]) -> String {
    skills
        .iter()
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Group {
    fn files(&self) -> String {
        match &self.paths {
            None => "the other files".into(),
            Some(paths) => format!(
                "the files matching {}",
                paths
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
        }
    }
}

impl Selection {
    /// Every skill the review loads, in order, each once.
    pub fn all(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for skill in self.groups.iter().flat_map(|g| &g.skills) {
            if !all.contains(skill) {
                all.push(skill.clone());
            }
        }
        all
    }

    /// The start of the review prompt's step that loads the skills: which to load and how
    /// (skill_source::reading), which files each list is for when there are several, and where
    /// multi-angle-review's Peer mode applies. Peer
    /// mode drops findings that are cheap to change later, so the files whose skills leave it out
    /// are reviewed outside it, with every finding their skills say to raise.
    pub fn review_step(&self, reading: &str) -> String {
        let mut text = format!(
            "Load the skills {} before you read the diff. {reading}",
            quoted(&self.all())
        );
        if self.groups.len() > 1 {
            let uses: Vec<String> = self
                .groups
                .iter()
                .map(|g| format!("{} for {}", quoted(&g.skills), g.files()))
                .collect();
            text.push_str(&format!(" Use {}.", uses.join(", and ")));
        }
        let (peer, alone): (Vec<&Group>, Vec<&Group>) = self
            .groups
            .iter()
            .partition(|g| g.skills.iter().any(|s| s == PEER));
        let files = |groups: &[&Group]| {
            groups
                .iter()
                .map(|g| g.files())
                .collect::<Vec<_>>()
                .join(" and ")
        };
        let rest = "with these changes for a run nobody watches:";
        text.push_str(&match (peer.is_empty(), alone.is_empty()) {
            (false, true) => format!(" Review in {PEER}'s Peer mode, {rest}"),
            (true, _) => format!(" Review as the skills say, {rest}"),
            (false, false) => format!(
                " Review {} in {PEER}'s Peer mode. Review {} with their own skills alone, outside Peer mode, and report every finding those skills say to raise. Review both {rest}",
                files(&peer),
                files(&alone)
            ),
        });
        text
    }
}

/// run.json's key for the skills the review loaded.
pub const RECORD: &str = "review_skills";

/// The skills an ask about the review in run loads: those run.json says the review loaded, else, for
/// a review from before Whooper recorded them or one stopped before run.json, [review] skills.
pub fn of_run(values: &Object, run: &std::path::Path) -> Vec<String> {
    crate::fsx::read_object(&run.join("run.json"))
        .and_then(|r| strings(r.get(RECORD)))
        .unwrap_or_else(|| default(values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BACKEND: [&str; 2] = ["multi-angle-review", "go-engineering"];

    fn values(sets: Value) -> Object {
        json!({"review": {"skills": BACKEND, "skill_sets": sets}})
            .as_object()
            .unwrap()
            .clone()
    }

    fn frontend() -> Object {
        values(json!([{"paths": ["frontends/**"], "skills": ["frontend-review"]}]))
    }

    fn group(paths: Option<&[&str]>, skills: &[&str]) -> Group {
        Group {
            paths: paths.map(|p| p.iter().map(|s| s.to_string()).collect()),
            skills: skills.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_pr_wholly_under_one_rule_loads_only_that_rules_skills() {
        let s = select(&frontend(), &["frontends/web/a.tsx", "frontends/b.ts"]);
        assert_eq!(
            s.groups,
            [group(Some(&["frontends/**"]), &["frontend-review"])]
        );
        assert_eq!(s.all(), ["frontend-review"]);
        let step = s.review_step("Read them.");
        assert_eq!(
            step,
            "Load the skills `frontend-review` before you read the diff. Read them. Review as the skills say, with these changes for a run nobody watches:"
        );
    }

    #[test]
    fn a_pr_no_rule_matches_and_a_config_without_rules_load_review_skills_in_peer_mode() {
        let backend = select(&frontend(), &["services/api/main.go", "frontendsX/a.ts"]);
        let none = select(&values(json!([])), &["frontends/a.ts"]);
        let empty = select(&frontend(), &[]);
        for s in [&backend, &none, &empty] {
            assert_eq!(s.groups, [group(None, &BACKEND)]);
            assert_eq!(
                s.review_step("Read them."),
                "Load the skills `multi-angle-review`, `go-engineering` before you read the diff. Read them. Review in multi-angle-review's Peer mode, with these changes for a run nobody watches:"
            );
        }
        let unset = json!({"review": {"skills": BACKEND}});
        assert_eq!(
            select(unset.as_object().unwrap(), &["frontends/a.ts"]).groups,
            [group(None, &BACKEND)]
        );
    }

    #[test]
    fn a_mixed_pr_loads_every_list_once_and_says_which_files_each_is_for() {
        let s = select(
            &values(json!([
                {"paths": ["frontends/**"], "skills": ["frontend-review", "go-engineering"]},
                {"paths": ["docs/*.md"], "skills": ["docs"]},
            ])),
            &["main.go", "frontends/a.tsx", "docs/sub/x.md"],
        );
        assert_eq!(
            s.all(),
            ["frontend-review", "go-engineering", "multi-angle-review"]
        );
        assert_eq!(
            s.review_step("Read them."),
            "Load the skills `frontend-review`, `go-engineering`, `multi-angle-review` before you read the diff. Read them. \
             Use `frontend-review`, `go-engineering` for the files matching `frontends/**`, and `multi-angle-review`, `go-engineering` for the other files. \
             Review the other files in multi-angle-review's Peer mode. Review the files matching `frontends/**` with their own skills alone, outside Peer mode, and report every finding those skills say to raise. \
             Review both with these changes for a run nobody watches:"
        );
    }

    #[test]
    fn each_file_takes_the_first_rule_that_matches_it() {
        let s = select(
            &values(json!([
                {"paths": ["frontends/weave/**"], "skills": ["weave"]},
                {"paths": ["frontends/**", "**/*.css"], "skills": ["frontend-review"]},
            ])),
            &["frontends/weave/a.ts", "lib/x.css"],
        );
        assert_eq!(
            s.groups,
            [
                group(Some(&["frontends/weave/**"]), &["weave"]),
                group(Some(&["frontends/**", "**/*.css"]), &["frontend-review"]),
            ]
        );
        assert!(s.review_step("t").contains(
            "Use `weave` for the files matching `frontends/weave/**`, and `frontend-review` for the files matching `frontends/**` or `**/*.css`. Review as the skills say"
        ));
    }

    #[test]
    fn globs_match_whole_paths() {
        assert!(glob("frontends/**").is_match("frontends/a/b.ts"));
        assert!(!glob("frontends/**").is_match("x/frontends/a.ts"));
        assert!(glob("**/*.css").is_match("a.css"));
        assert!(glob("**/*.css").is_match("a/b/c.css"));
        assert!(!glob("src/*.rs").is_match("src/a/b.rs"));
        assert!(glob("a?.md").is_match("ab.md"));
        assert!(!glob("a.md").is_match("aXmd"));
    }

    #[test]
    fn skill_sets_need_paths_and_skills() {
        assert!(check(&frontend()).is_ok());
        assert!(check(&values(json!([]))).is_ok());
        for bad in [
            json!([{"paths": ["frontends/**"]}]),
            json!([{"paths": [], "skills": ["x"]}]),
            json!([{"paths": "frontends/**", "skills": ["x"]}]),
            json!([{"paths": ["a"], "skills": [1]}]),
            json!({"paths": ["a"], "skills": ["x"]}),
        ] {
            assert!(check(&values(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_ask_loads_the_skills_its_review_recorded_else_review_skills() {
        let dir = tempfile::tempdir().unwrap();
        let config = frontend();
        assert_eq!(of_run(&config, dir.path()), BACKEND);
        std::fs::write(dir.path().join("run.json"), r#"{"skills": {}}"#).unwrap();
        assert_eq!(of_run(&config, dir.path()), BACKEND);
        std::fs::write(
            dir.path().join("run.json"),
            r#"{"review_skills": ["frontend-review"]}"#,
        )
        .unwrap();
        assert_eq!(of_run(&config, dir.path()), ["frontend-review"]);
    }
}
