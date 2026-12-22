//! Which test files of a JavaScript or TypeScript package import some of its files, directly or
//! through other files, read from a commit with git alone, for the test-gaps step's Vitest run
//! (src/gaps.rs). Vitest's own `vitest related` finds them by putting every test file of the
//! package, and all it imports, through the package's Vite plugins first, which took past 7 minutes
//! for a 2,100-test-file frontend app (each module compiled by the React Compiler)
//! before it ran a test; this reads the import lines with one `git grep`, in about a second.
//!
//! An import counts when its line names its path in quotes after `from`, `import`, `import(`,
//! `require(`, or a test's `mock(`, as Prettier writes them, and the path leads to a file of the
//! package: relative to the importing file, or through the `paths` and `baseUrl` of the package's
//! tsconfig.json or jsconfig.json and the configs it extends by a relative path, trying the
//! extensions TypeScript tries and `index` files. A bundler's own aliases, such as Vite's
//! `resolve.alias`, aren't read, so an import only through one doesn't count.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};

use regex::Regex;
use serde_json::Value;

use crate::connections::committed;
use crate::gaps::normalize;
use eevee_sandbox::spawn::Spawn;

/// The tests that import a changed file through other files run only while that file's tests number
/// at most this many, nearest first, as one change in a large app can reach most of its tests that way:
/// about 1,300 of 2,100 for each of 40 PRs to a large frontend app, against a median of 15 that
/// import a changed file directly, which always run. 32 of that app's test files took 160 s at 8 CPUs.
pub const NEAR_TESTS: usize = 20;

/// The most tests a package's run takes for all its changed files together, nearest first: 20 a
/// file has no total, so a PR that changes many files can reach hundreds, past the step's time
/// limit, as 36 Vitest files took 187 s at 16 CPUs.
pub const MOST_TESTS: usize = 60;

/// The most tests all of a PR's packages take together, nearest first: MOST_TESTS a package has no
/// total, so a PR that changes many frontend packages can reach hundreds, and the step's time limit
/// covers all their runs.
pub const MOST_IN_ALL: usize = 120;

/// The files TypeScript and Vite resolve an import to, in the order TypeScript tries them.
const EXTENSIONS: [&str; 8] = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];

/// The tests to run, by path in the repository, nearest first, how many more import the files
/// through other files, how many of those MOST_TESTS left out, and how many MOST_IN_ALL left out
/// (cap_in_all).
pub struct Importers {
    pub tests: Vec<String>,
    pub farther: usize,
    pub capped: usize,
    pub cut: usize,
    /// Each test's place in the caps' order: its distance, its turn among its file's tests at that
    /// distance, and its file's, the least of the files that take it.
    order: HashMap<String, (usize, usize, usize)>,
}

/// The test files of the package at folder ("" for the repository's top) in commit, as tree's git
/// reads it, that import files, by path in the repository: for each file, those that import it
/// directly, then those one file further, and so on, while they number at most NEAR_TESTS, but
/// always those that import it directly, and, when none does, at least the first NEAR_TESTS of the
/// nearest that import it through other files; then, of all the files' tests, at most MOST_TESTS, the
/// nearest first, taking in turns from each file's at one distance, so each file keeps its nearest.
/// A test file's name has `.test.` or `.spec.` before its extension, as Vitest's default `include`
/// has it.
pub fn importers(
    tree: &Path,
    commit: &str,
    folder: &str,
    files: &[String],
) -> std::result::Result<Importers, String> {
    let known = sources(tree, commit, folder)?;
    let aliases = Aliases::read(tree, commit, folder);
    let mut by: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (file, spec) in imports(tree, commit, folder)? {
        if let Some(target) = aliases.resolve(&spec, &file, &known)
            && target != file
        {
            by.entry(target).or_default().insert(file);
        }
    }
    Ok(choose(&by, files))
}

/// The tests importers runs for files, with by the files that import each file.
fn choose(by: &HashMap<String, BTreeSet<String>>, files: &[String]) -> Importers {
    let (mut tests, mut farther) = (vec![], BTreeSet::new());
    let mut order: HashMap<String, (usize, usize, usize)> = HashMap::new();
    for (n, file) in files.iter().enumerate() {
        let (near, far) = nearest(by, file);
        let mut turn = (usize::MAX, 0);
        for (test, distance) in near {
            turn = match turn.0 == distance {
                true => (distance, turn.1 + 1),
                false => (distance, 0),
            };
            let key = (distance, turn.1, n);
            order
                .entry(test.clone())
                .and_modify(|k| *k = (*k).min(key))
                .or_insert(key);
            if !tests.contains(&test) {
                tests.push(test);
            }
        }
        farther.extend(far);
    }
    let mut farther = farther.iter().filter(|t| !tests.contains(t)).count();
    let mut capped = 0;
    if tests.len() > MOST_TESTS {
        let mut ranked: Vec<&String> = tests.iter().collect();
        ranked.sort_by_key(|t| (order[*t], (*t).clone()));
        let kept: HashSet<String> = ranked.into_iter().take(MOST_TESTS).cloned().collect();
        capped = tests.len() - MOST_TESTS;
        tests.retain(|t| kept.contains(t));
        farther += capped;
    }
    Importers {
        tests,
        farther,
        capped,
        cut: 0,
        order,
    }
}

/// Cuts the tests of found, each package's importers in the order the step runs them, to MOST_IN_ALL
/// in all, the nearest first, taking in turns from every package's files at one distance, as choose
/// does within a package; ties go to the earlier package.
pub fn cap_in_all(found: &mut [&mut Importers]) {
    if found.iter().map(|f| f.tests.len()).sum::<usize>() <= MOST_IN_ALL {
        return;
    }
    let mut ranked: Vec<((usize, usize, usize), usize, &String)> = found
        .iter()
        .enumerate()
        .flat_map(|(p, f)| f.tests.iter().map(move |t| (f.order[t], p, t)))
        .collect();
    ranked.sort();
    let kept: HashSet<(usize, String)> = ranked
        .into_iter()
        .take(MOST_IN_ALL)
        .map(|(_, p, t)| (p, t.clone()))
        .collect();
    for (p, f) in found.iter_mut().enumerate() {
        let before = f.tests.len();
        f.tests.retain(|t| kept.contains(&(p, t.clone())));
        f.cut = before - f.tests.len();
        f.farther += f.cut;
    }
}

/// The test files that import file, with by the files that import each file, as importers counts
/// them, nearest first, each with its distance, 0 for one that imports file directly; and those it
/// leaves out.
fn nearest(
    by: &HashMap<String, BTreeSet<String>>,
    file: &str,
) -> (Vec<(String, usize)>, Vec<String>) {
    let test = Regex::new(r"\.(?:test|spec)\.[cm]?[jt]sx?$").unwrap();
    let mut seen: HashSet<&str> = HashSet::from([file]);
    let mut level = vec![file];
    let (mut tests, mut farther, mut direct) = (vec![], vec![], true);
    let mut distance = 0;
    while !level.is_empty() {
        let (mut found, mut next) = (vec![], vec![]);
        for file in level {
            for importer in by.get(file).into_iter().flatten() {
                if seen.insert(importer) {
                    if test.is_match(importer) {
                        found.push(importer.clone());
                    } else {
                        next.push(importer.as_str());
                    }
                }
            }
        }
        found.sort();
        if !farther.is_empty() || (!direct && tests.len() + found.len() > NEAR_TESTS) {
            // With no test nearer, the first of this level by path, so some test runs the lines.
            let take = if tests.is_empty() { NEAR_TESTS } else { 0 };
            farther.extend(found.split_off(take.min(found.len())));
        }
        tests.extend(found.into_iter().map(|t| (t, distance)));
        direct = false;
        distance += 1;
        level = next;
    }
    (tests, farther)
}

/// The JavaScript and TypeScript files of folder in commit.
fn sources(
    tree: &Path,
    commit: &str,
    folder: &str,
) -> std::result::Result<HashSet<String>, String> {
    let mut args = vec!["ls-tree", "-r", "-z", "--name-only", commit];
    if !folder.is_empty() {
        args.extend(["--", folder]);
    }
    let listed = git(tree, &args, false)?;
    Ok(listed
        .split('\0')
        .filter(|p| EXTENSIONS.iter().any(|e| p.ends_with(e)))
        .map(String::from)
        .collect())
}

/// Each import in folder's files in commit, as (the importing file, the path it names).
fn imports(
    tree: &Path,
    commit: &str,
    folder: &str,
) -> std::result::Result<Vec<(String, String)>, String> {
    let named = Regex::new(r#"\b(?:from|import|require|mock)\s*\(?\s*['"]([^'"\n]+)['"]"#).unwrap();
    let mut args: Vec<String> = [
        "--no-lazy-fetch",
        "grep",
        "-z",
        "-I",
        "--no-color",
        "-E",
        "-e",
        r#"(from|import|require|mock)[[:space:]]*\(?[[:space:]]*['"]"#,
        commit,
        "--",
    ]
    .map(String::from)
    .into();
    let under = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    args.extend(EXTENSIONS.iter().map(|e| format!("{under}*{e}")));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = git(tree, &args, true)?;
    let prefix = format!("{commit}:");
    let mut found = vec![];
    for record in out.split('\n') {
        let Some((at, text)) = record.split_once('\0') else {
            continue;
        };
        let file = at.strip_prefix(&prefix).unwrap_or(at);
        for m in named.captures_iter(text) {
            found.push((file.to_string(), m[1].to_string()));
        }
    }
    Ok(found)
}

/// git in tree; what it printed, or its error output. A search, as git grep, that finds nothing
/// prints nothing.
fn git(tree: &Path, args: &[&str], search: bool) -> std::result::Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(args)
        .stdin(Stdio::null())
        .output_locked()
        .map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Some(1) if search => Ok(String::new()),
        _ => Err(format!(
            "git {} failed: {}",
            args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// The package config's `paths`, each pattern with its targets, which resolve from `from`, and the
/// folder its `baseUrl` names, all relative to the repository.
#[derive(Default)]
struct Aliases {
    paths: Vec<(String, Vec<String>)>,
    from: String,
    base: Option<String>,
}

impl Aliases {
    /// The aliases of folder's tsconfig.json, or else jsconfig.json, in commit, with what the configs
    /// it extends by a relative path give where it doesn't; none when it has neither or can't be read.
    fn read(tree: &Path, commit: &str, folder: &str) -> Aliases {
        let at = |name: &str| normalize(&format!("{folder}/{name}"));
        let mut aliases = Aliases::default();
        let (mut paths, mut base) = (None, None);
        let mut config = [at("tsconfig.json"), at("jsconfig.json")]
            .into_iter()
            .find(|c| committed(tree, commit, c).is_some());
        for _ in 0..5 {
            let Some(path) = config.take() else { break };
            let Some(json) = committed(tree, commit, &path).and_then(|t| jsonc(&t)) else {
                break;
            };
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_string();
            let options = &json["compilerOptions"];
            if paths.is_none()
                && let Some(p) = options["paths"].as_object()
            {
                paths = Some((p.clone(), dir.clone()));
            }
            if base.is_none()
                && let Some(b) = options["baseUrl"].as_str()
            {
                base = Some(normalize(&format!("{dir}/{b}")));
            }
            config = json["extends"]
                .as_str()
                .filter(|e| e.starts_with('.'))
                .map(|e| {
                    let e = normalize(&format!("{dir}/{e}"));
                    if e.ends_with(".json") {
                        e
                    } else {
                        format!("{e}.json")
                    }
                });
        }
        if let Some((p, dir)) = paths {
            aliases.from = base.clone().unwrap_or(dir);
            aliases.paths = p
                .into_iter()
                .map(|(k, v)| {
                    let targets = v.as_array().into_iter().flatten();
                    (
                        k,
                        targets
                            .filter_map(|t| t.as_str().map(String::from))
                            .collect(),
                    )
                })
                .collect();
        }
        aliases.base = base;
        aliases
    }

    /// The file of known that spec, imported in from, leads to.
    fn resolve(&self, spec: &str, from: &str, known: &HashSet<String>) -> Option<String> {
        if spec.starts_with('.') {
            let dir = from.rsplit_once('/').map_or("", |(d, _)| d);
            return file_of(&format!("{dir}/{spec}"), known);
        }
        for (pattern, targets) in &self.paths {
            let middle = match pattern.split_once('*') {
                Some((before, after)) => spec
                    .strip_prefix(before)
                    .and_then(|s| s.strip_suffix(after)),
                None => (spec == pattern).then_some(""),
            };
            if let Some(middle) = middle {
                let found = targets.iter().find_map(|t| {
                    file_of(
                        &format!("{}/{}", self.from, t.replacen('*', middle, 1)),
                        known,
                    )
                });
                if found.is_some() {
                    return found;
                }
            }
        }
        let base = self.base.as_ref()?;
        file_of(&format!("{base}/{spec}"), known)
    }
}

/// The file of known that path names, as TypeScript resolves it: the path itself, with an extension,
/// its folder's index, or, for a .js path, the TypeScript file it is compiled from.
fn file_of(path: &str, known: &HashSet<String>) -> Option<String> {
    let path = normalize(path);
    let stem = [".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .find_map(|e| path.strip_suffix(e));
    std::iter::once(path.clone())
        .chain(EXTENSIONS.iter().map(|e| format!("{path}{e}")))
        .chain(EXTENSIONS.iter().map(|e| format!("{path}/index{e}")))
        .chain(
            stem.into_iter()
                .flat_map(|s| [".ts", ".tsx", ".mts", ".cts"].map(|e| format!("{s}{e}"))),
        )
        .find(|c| known.contains(c))
}

/// JSON with comments and trailing commas, as tsconfig.json may have them.
fn jsonc(text: &str) -> Option<Value> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut string = false;
    while let Some(c) = chars.next() {
        if string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                string = true;
                out.push(c);
            }
            ('/', Some('/')) => while chars.next_if(|&c| c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (',', _) => {
                let rest: String = chars.clone().collect();
                let next = rest.trim_start().chars().next();
                if !matches!(next, Some('}' | ']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    serde_json::from_str(&out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_may_have_comments_and_trailing_commas() {
        let v = jsonc("{\n // a\n \"a\": [1, 2,], /* b, */ \"s\": \"x // y, }\",\n}").unwrap();
        assert_eq!(v, serde_json::json!({"a": [1, 2], "s": "x // y, }"}));
    }

    #[test]
    fn an_import_resolves_relative_to_its_file_or_through_the_configs_paths() {
        let known: HashSet<String> = [
            "web/src/a.ts",
            "web/src/b/index.tsx",
            "web/src/weave/c.ts",
            "web/lib/d.ts",
        ]
        .map(String::from)
        .into();
        let aliases = Aliases {
            paths: vec![("@weave/*".into(), vec!["./src/weave/*".into()])],
            from: "web".into(),
            base: Some("web/src".into()),
        };
        let r = |spec: &str| aliases.resolve(spec, "web/src/x/y.ts", &known);
        assert_eq!(r("../a").as_deref(), Some("web/src/a.ts"));
        assert_eq!(r("../a.js").as_deref(), Some("web/src/a.ts"));
        assert_eq!(r("../b").as_deref(), Some("web/src/b/index.tsx"));
        assert_eq!(r("@weave/c").as_deref(), Some("web/src/weave/c.ts"));
        assert_eq!(r("a").as_deref(), Some("web/src/a.ts"));
        assert_eq!(r("react"), None);
    }

    #[test]
    fn the_direct_tests_always_run_and_farther_ones_while_they_fit() {
        let mut by: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut add = |file: &str, importer: String| {
            by.entry(file.into()).or_default().insert(importer);
        };
        // a.ts is imported by its test and by hub.ts, which NEAR_TESTS + 1 tests import; b.ts by
        // NEAR_TESTS + 1 tests directly; c.ts only by hub.ts.
        add("a.ts", "a.test.ts".into());
        add("a.ts", "hub.ts".into());
        add("c.ts", "hub.ts".into());
        for n in 0..=NEAR_TESTS {
            add("hub.ts", format!("t{n:02}.test.ts"));
            add("b.ts", format!("b{n:02}.spec.tsx"));
        }
        let run = |file: &str| {
            let (tests, farther) = nearest(&by, file);
            let tests: Vec<String> = tests.into_iter().map(|(t, _)| t).collect();
            (tests, farther.len())
        };
        let (tests, farther) = run("a.ts");
        assert_eq!(
            (tests, farther),
            (vec!["a.test.ts".to_string()], NEAR_TESTS + 1)
        );
        let (tests, farther) = run("b.ts");
        assert_eq!((tests.len(), farther), (NEAR_TESTS + 1, 0));
        // No test imports c.ts directly, so the first NEAR_TESTS of those one file further run.
        let (tests, farther) = run("c.ts");
        assert_eq!(
            (tests.len(), tests[0].as_str(), farther),
            (NEAR_TESTS, "t00.test.ts", 1)
        );
    }

    #[test]
    fn a_package_runs_at_most_most_tests_the_nearest_first_each_file_in_turn() {
        let mut by: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut add = |file: &str, importer: String| {
            by.entry(file.into()).or_default().insert(importer);
        };
        // a.ts and b.ts are each imported directly by MOST_TESTS tests, a.ts also through hub.ts by
        // 5 more; c.ts by one test, z.test.ts, last by path, and through hub.ts.
        for n in 0..MOST_TESTS {
            add("a.ts", format!("a{n:02}.test.ts"));
            add("b.ts", format!("b{n:02}.test.ts"));
        }
        add("a.ts", "hub.ts".into());
        add("c.ts", "hub.ts".into());
        add("c.ts", "z.test.ts".into());
        for n in 0..5 {
            add("hub.ts", format!("h{n}.test.ts"));
        }
        let files = ["a.ts", "b.ts", "c.ts"].map(String::from);
        let chosen = choose(&by, &files);
        // The direct tests of each file, taken in turns: every file keeps its nearest, and the
        // farther ones through hub.ts are left out with the rest.
        assert_eq!(chosen.tests.len(), MOST_TESTS);
        assert_eq!(
            (chosen.capped, chosen.farther),
            (
                2 * MOST_TESTS + 1 + 5 - MOST_TESTS,
                2 * MOST_TESTS + 1 + 5 - MOST_TESTS
            )
        );
        assert!(chosen.tests.contains(&"z.test.ts".to_string()));
        assert!(!chosen.tests.iter().any(|t| t.starts_with('h')));
        let from = |p: char| chosen.tests.iter().filter(|t| t.starts_with(p)).count();
        assert_eq!((from('a'), from('b')), (30, 29));
        // In the order the files' tests came, as without the cap.
        assert_eq!(chosen.tests[0], "a00.test.ts");
        // At most MOST_TESTS, all run: c.ts's own and those through hub.ts.
        let few = choose(&by, &["c.ts".to_string()]);
        assert_eq!((few.tests.len(), few.capped, few.farther), (6, 0, 0));
    }

    #[test]
    fn a_prs_packages_run_at_most_most_in_all_tests_the_nearest_first_in_turns() {
        // Each package's importers of its one changed file, x.ts: `direct` tests import it
        // directly and `through` more through hub.ts.
        let package = |direct: usize, through: usize| {
            let mut by: HashMap<String, BTreeSet<String>> = HashMap::new();
            let mut add = |file: &str, importer: String| {
                by.entry(file.into()).or_default().insert(importer);
            };
            for n in 0..direct {
                add("x.ts", format!("d{n:02}.test.ts"));
            }
            add("x.ts", "hub.ts".into());
            for n in 0..through {
                add("hub.ts", format!("h{n:02}.test.ts"));
            }
            choose(&by, &["x.ts".to_string()])
        };
        let mut found = [package(60, 0), package(60, 0), package(5, 15)];
        assert_eq!(found.each_ref().map(|f| f.tests.len()), [60, 60, 20]);
        cap_in_all(&mut found.iter_mut().collect::<Vec<_>>());
        // The 125 that import x.ts directly come before the 15 through hub.ts, and each turn takes
        // one from every package that still has one: the third package's 5 direct ones, then the
        // other two in turns, the first package taking the last odd one.
        assert_eq!(found.each_ref().map(|f| f.tests.len()), [58, 57, 5]);
        assert_eq!(found.each_ref().map(|f| f.cut), [2, 3, 15]);
        assert_eq!(found.each_ref().map(|f| f.farther), [2, 3, 15]);
        assert!(found[2].tests.iter().all(|t| t.starts_with('d')));
        assert_eq!(found[0].tests[..2], ["d00.test.ts", "d01.test.ts"]);
        // At most MOST_IN_ALL in all, none is cut.
        let mut few = [package(60, 0), package(60, 0)];
        cap_in_all(&mut few.iter_mut().collect::<Vec<_>>());
        assert_eq!(
            few.each_ref().map(|f| (f.tests.len(), f.cut)),
            [(60, 0), (60, 0)]
        );
    }
}
