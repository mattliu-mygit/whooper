//! whooper review-local-work: reviews work in one of the user's checkouts before it is a pull
//! request, with the same review a PR gets (src/review.rs), for an agent's development loop and for
//! the user's page.
//!
//! The checkout is never changed: its HEAD is the head, and with uncommitted changes, tracked and
//! untracked files that are not ignored, a commit made from a temporary index on top of HEAD, which no
//! ref names, so the branch, the index, and the files stay as they are. The review fetches that commit
//! and the base from the checkout into Whooper's clone, so nothing is pushed anywhere.
//!
//! With --follow-up RUN it is a follow-up of RUN, an earlier local review that finished: a review of
//! kind follow_up, as a PR's (src/follow_up.rs), whose follow-up.patch is what changed since RUN's
//! head and whose items are the findings of RUN and of each review RUN followed up on. Only a named
//! run makes one, never Whooper on its own. It reviews RUN's checkout, as RUN's repo, unless a path
//! says, compares to RUN's base unless --base says, and refuses, before any review starts, a run that is no finished
//! review of local work, one of another repo, work with no change since RUN, and work whose history
//! lacks the commit RUN's work sat on (rebased, amended, or other work): a diff from RUN's head would
//! then hold what the rebase brought, so the work is reviewed afresh instead. The page's "Review
//! again as a follow-up" runs it as --from-page RUN, which takes nothing else (FROM_PAGE).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use eevee::events::EndReason;
use serde_json::{Value, json};

use crate::ask_chat::Kind;

use crate::config::{self, Whooper};
use crate::fsx::{self, Exit, Result};
use crate::proc::{self, Ended};
use eevee_os::signals;
use eevee_os::spawn::Spawn;

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-review-local-work: {}", message.into()))
}

const USAGE: &str = "usage: whooper review-local-work [path] [--repo owner/repo] [--base REF] [--committed] [--ai AI] [--model M] [--sessions N] [--skills a,b] [--timeout MIN] [--skip steps] [--swarm N] [--swarm-ai AI] [--swarm-model M] [--swarm-angles a,b] [--swarm-timeout MIN] [--capture] [--follow-up RUN] [--wait] [--json]";

/// What whooper review-local-work was asked to do.
#[derive(Default)]
struct Options {
    path: Option<PathBuf>,
    repo: Option<String>,
    base: Option<String>,
    committed: bool,
    ai: Option<String>,
    model: Option<String>,
    sessions: Option<i64>,
    skills: Option<Vec<String>>,
    minutes: Option<i64>,
    skip: Option<Vec<String>>,
    swarm: crate::swarm::Options,
    capture: bool,
    /// The run ID of the finished local review this one follows up on (--follow-up).
    follow_up: Option<String>,
    wait: bool,
    json: bool,
}

/// The option the page's "Review again as a follow-up" runs with (prompting-time-plugin.json): it takes
/// the run ID alone and no other argument, so the page, which nothing confirms, can start only a
/// follow-up of a review Whooper ran, of the checkout that review read, with the [local] settings, and
/// never a review of another folder or with other options.
const FROM_PAGE: &str = "--from-page";

fn parse(args: &[String]) -> Result<Options> {
    if args.first().map(String::as_str) == Some(FROM_PAGE) {
        return match args {
            [_, run] if !run.starts_with('-') => Ok(Options {
                follow_up: Some(run.clone()),
                ..Options::default()
            }),
            _ => Err(die(format!("{FROM_PAGE} takes a run ID and nothing else"))),
        };
    }
    let mut o = Options::default();
    let mut rest = args.iter();
    let list = |value: &str| -> Vec<String> {
        value
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| die(format!("{arg} needs a value; {USAGE}")))
        };
        match arg.as_str() {
            "--repo" => o.repo = Some(value()?),
            "--base" => o.base = Some(value()?),
            "--committed" => o.committed = true,
            "--ai" => {
                let ai = value()?;
                if crate::agent::Agent::from_name(&ai).is_none() {
                    return Err(die(format!(
                        "--ai takes {}, not {ai}",
                        crate::agent::names()
                    )));
                }
                o.ai = Some(ai);
            }
            "--model" => o.model = Some(value()?),
            "--sessions" => {
                let n = value()?;
                o.sessions = Some(
                    n.parse()
                        .map_err(|_| die(format!("--sessions takes a whole number, not {n}")))?,
                );
            }
            "--skills" => o.skills = Some(list(&value()?)),
            "--timeout" => {
                let n = value()?;
                o.minutes = Some(n.parse().ok().filter(|&n| n >= 1).ok_or_else(|| {
                    die(format!(
                        "--timeout takes a whole number of minutes, at least 1, not {n}"
                    ))
                })?);
            }
            "--skip" => {
                let steps = list(&value()?);
                if let Some(bad) = steps.iter().find(|s| !config::STEPS.contains(&s.as_str())) {
                    return Err(die(format!(
                        "--skip takes steps from {}, not {bad}",
                        config::STEPS.join(", ")
                    )));
                }
                o.skip = Some(steps);
            }
            "--swarm" => {
                let n = value()?;
                let agents: usize = n
                    .parse()
                    .ok()
                    .filter(|&n| n <= crate::swarm::ANGLES.len())
                    .ok_or_else(|| {
                        die(format!(
                            "--swarm takes a number of agents from 0 to {}, not {n}",
                            crate::swarm::ANGLES.len()
                        ))
                    })?;
                o.swarm.agents = Some(agents);
            }
            "--capture" => o.capture = true,
            "--follow-up" => o.follow_up = Some(value()?),
            "--wait" => o.wait = true,
            "--json" => o.json = true,
            _ if o.swarm.take("swarm-", arg, &mut rest)? => {}
            _ if o.path.is_none() && !arg.starts_with("--") => o.path = Some(PathBuf::from(arg)),
            _ => return Err(die(USAGE)),
        }
    }
    // The swarm and the capture start once the review ends, which only a command that waits sees.
    if !o.wait && (o.capture || o.swarm.agents.is_some_and(|n| n > 0)) {
        return Err(die(
            "--swarm and --capture start once the review ends, so they need --wait",
        ));
    }
    Ok(o)
}

/// git in folder, with no GIT_DIR or GIT_INDEX_FILE from the environment.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null());
    command
}

/// What git printed, trimmed, or why it failed.
fn output(command: &mut Command) -> Result<String> {
    let out = command.output_locked()?;
    if !out.status.success() {
        return Err(die(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The owner/repo a remote URL names on GitHub, as https://github.com/o/r.git or git@github.com:o/r.
fn github_repo(url: &str) -> Option<String> {
    let rest = url
        .split_once("github.com")?
        .1
        .trim_start_matches([':', '/']);
    let name = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = name.split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !repo.is_empty() && parts.next().is_none())
        .then(|| format!("{owner}/{repo}"))
}

/// The configured repo the checkout at top is a clone of: --repo, else the one a remote names, origin
/// first.
fn find_repo(whooper: &Whooper, top: &Path, named: Option<&str>) -> Result<String> {
    let configured: Vec<String> = config::table(&whooper.values, "repos")
        .keys()
        .cloned()
        .collect();
    if let Some(name) = named {
        if !configured.iter().any(|r| r == name) {
            return Err(die(format!(
                "{name} has no [repos.\"{name}\"] table in Whooper's config; it has {}",
                configured.join(", ")
            )));
        }
        return Ok(name.to_string());
    }
    let remotes = output(git(top).args(["remote", "-v"]))?;
    let mut found: Vec<(bool, String)> = remotes
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, url) = (words.next()?, words.next()?);
            Some((name != "origin", github_repo(url)?))
        })
        .filter(|(_, repo)| configured.iter().any(|r| r.eq_ignore_ascii_case(repo)))
        .collect();
    found.sort();
    let repo = found.into_iter().next().map(|(_, r)| r).ok_or_else(|| {
        die(format!(
            "no remote of {} names a repo in Whooper's config ({}); pass --repo owner/repo",
            top.display(),
            configured.join(", ")
        ))
    })?;
    Ok(configured
        .into_iter()
        .find(|r| r.eq_ignore_ascii_case(&repo))
        .unwrap_or(repo))
}

/// The arguments of the `git add` that takes a checkout's files into a commit of its own: all of them,
/// untracked ones too, but a node_modules link. A worktree often links its node_modules to another
/// checkout's, which `node_modules/` in .gitignore doesn't match, as it isn't a folder; on a provider
/// the repo's dependency store puts its own node_modules in place, and the link would clash with it.
/// The pattern names the entry alone, so changes to files a repo commits under a node_modules folder
/// still go in.
pub const ADD_FILES: [&str; 5] = ["add", "--all", "--", ".", ":(exclude,glob)**/node_modules"];

/// The commit that holds the checkout's work: HEAD, or with uncommitted changes and uncommitted on, a
/// commit of them on top of HEAD made from a temporary index, which leaves the checkout, its index,
/// and its refs as they were. Returns the commit and whether it is such a snapshot.
fn snapshot(top: &Path, uncommitted: bool) -> Result<(String, bool)> {
    let head = output(git(top).args(["rev-parse", "HEAD"]))?;
    if !uncommitted || output(git(top).args(["status", "--porcelain"]))?.is_empty() {
        return Ok((head, false));
    }
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let with_index = |args: &[&str]| -> Result<String> {
        output(git(top).env("GIT_INDEX_FILE", &index).args(args))
    };
    with_index(&["read-tree", "HEAD"])?;
    with_index(&ADD_FILES)?;
    let tree = with_index(&["write-tree"])?;
    // Only what ADD_FILES leaves out changed, such as a linked node_modules.
    if tree == output(git(top).args(["rev-parse", "HEAD^{tree}"]))? {
        return Ok((head, false));
    }
    let commit = output(
        git(top)
            .args(["commit-tree", &tree, "-p", &head, "-m"])
            .arg("Uncommitted changes, as Whooper's local review saw them")
            .envs([
                ("GIT_AUTHOR_NAME", "Whooper"),
                ("GIT_AUTHOR_EMAIL", "whooper@localhost"),
                ("GIT_COMMITTER_NAME", "Whooper"),
                ("GIT_COMMITTER_EMAIL", "whooper@localhost"),
            ]),
    )?;
    Ok((commit, true))
}

/// The ref local work is compared to: --base, else [local] base, else the default branch origin
/// names (refs/remotes/origin/HEAD), else main.
fn base_ref(top: &Path, given: Option<&str>) -> String {
    given.map(str::to_string).unwrap_or_else(|| {
        output(git(top).args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]))
            .unwrap_or_else(|_| "main".into())
    })
}

/// The settings the options lay over the config for the review (config::OVERLAY), over any this
/// command runs with: the AI as [jobs] review, the model as that AI's review_model, and the sessions,
/// skills, and time limit in [review]; --skills also drops the [[review.skill_sets]] rules, so the
/// review loads those skills alone.
fn overlay(whooper: &Whooper, o: &Options) -> fsx::Object {
    let mut overlay = std::env::var(config::OVERLAY)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut mine = json!({});
    if let Some(ai) = &o.ai {
        mine["jobs"] = json!({"review": ai});
    }
    if let Some(model) = &o.model {
        let ai = o.ai.clone().unwrap_or_else(|| whooper.agent("review"));
        mine["agents"] = json!({ ai: {"review_model": model} });
    }
    let mut review = json!({});
    if let Some(n) = o.sessions {
        review["sessions"] = json!(n);
    }
    if let Some(skills) = &o.skills {
        review["skills"] = json!(skills);
        review["skill_sets"] = json!([]);
    }
    if let Some(minutes) = o.minutes {
        review["timeout_minutes"] = json!(minutes);
    }
    if review != json!({}) {
        mine["review"] = review;
    }
    if let Value::Object(mine) = mine {
        config::lay_over(&mut overlay, &mine);
    }
    overlay
}

/// The finished local review a follow-up names (--follow-up): its run, repo, checkout, head, the base
/// it compared to, and the checkout's HEAD the work it read sat on.
struct Earlier {
    run_id: String,
    repo: String,
    path: PathBuf,
    head: String,
    base_ref: Option<String>,
    /// The checkout's HEAD when it ran: its head, or below a snapshot of uncommitted changes, the
    /// snapshot's parent. None for a snapshot from before Whooper saved it, whose parent the
    /// checkout gives (follows).
    checkout_head: Option<String>,
}

/// The local review run_id names, which a follow-up builds on; refused, with what to do instead,
/// unless it is a review of local work that finished with findings. A run ID never names a folder
/// outside the runs folder.
fn earlier(state: &Path, run_id: &str) -> Result<Earlier> {
    let run = state.join("runs").join(run_id);
    let named = !run_id.is_empty() && !run_id.starts_with('.') && !run_id.contains('/');
    let ran = named
        .then(|| fsx::read_object(&run.join("run.json")))
        .flatten()
        .ok_or_else(|| {
            die(format!(
                "--follow-up names no review: Whooper has no run {run_id}"
            ))
        })?;
    let local = ran.get("local").and_then(Value::as_object).ok_or_else(|| {
        die(format!(
            "{run_id} is a review of a pull request, not of local work; a PR's follow-ups come from whooper sync"
        ))
    })?;
    let review = crate::status::read_review(
        &run,
        &std::collections::HashMap::new(),
        &crate::status::findings_schema()?,
    );
    if review.outcome != "reviewed" {
        return Err(die(if run.join("failure.txt").is_file() {
            format!(
                "{run_id} failed, so it has no findings to follow up on; review the work again without --follow-up"
            )
        } else {
            format!(
                "{run_id} has not finished; a follow-up needs its findings, so wait for it first (whooper review-local-work --wait)"
            )
        }));
    }
    let text = |object: &fsx::Object, key: &str| fsx::str_of(object, key).map(String::from);
    let (Some(repo), Some(path), Some(head)) = (
        text(&ran, "repo"),
        text(local, "path"),
        text(&ran, "head_sha"),
    ) else {
        return Err(die(format!(
            "{run_id}'s run.json names no repo, checkout, or head"
        )));
    };
    let checkout_head = text(local, "checkout_head")
        .or_else(|| (local.get("snapshot") != Some(&json!(true))).then(|| head.clone()));
    Ok(Earlier {
        run_id: run_id.to_string(),
        repo,
        path: PathBuf::from(path),
        head,
        base_ref: text(&ran, "base_ref"),
        checkout_head,
    })
}

/// Refuses a follow-up of earlier for head, the commit that holds the checkout's work at top now,
/// unless the work earlier read is in head's history: earlier's checkout HEAD (a snapshot's parent,
/// which the checkout gives when earlier did not save it) is an ancestor of head, so what changed
/// since earlier is new work on top of it, uncommitted or not. Work rebased or amended since, or other
/// work, is refused rather than followed up on with a diff that holds what the rebase brought; and
/// so is work with no change at all since earlier, which has nothing new to check.
fn follows(top: &Path, earlier: &Earlier, head: &str) -> Result<()> {
    let short = |sha: &str| sha[..sha.len().min(12)].to_string();
    let below = match &earlier.checkout_head {
        Some(commit) => commit.clone(),
        None => output(git(top).args(["rev-parse", &format!("{}^", earlier.head)])).map_err(|_| {
            die(format!(
                "{} reviewed uncommitted changes in snapshot {}, which {} no longer has, so Whooper can't tell what changed since; review the work again without --follow-up",
                earlier.run_id,
                short(&earlier.head),
                top.display()
            ))
        })?,
    };
    let ancestor = git(top)
        .args(["merge-base", "--is-ancestor", &below, head])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_locked()?;
    match ancestor.code() {
        Some(0) => {}
        Some(1) => {
            return Err(die(format!(
                "{} reviewed work on {}, which is not in the history of the work in {} now: it was rebased or amended since, or is other work. A follow-up reviews what changed on top of the reviewed commit; review the work again without --follow-up",
                earlier.run_id,
                short(&below),
                top.display()
            )));
        }
        _ => {
            return Err(die(format!(
                "{} reviewed work on {}, which {} doesn't have; review the work again without --follow-up",
                earlier.run_id,
                short(&below),
                top.display()
            )));
        }
    }
    // The reviewed head itself may be a snapshot the checkout no longer has; then the diff can't be
    // told here, and the review's follow-up.patch says what changed.
    let same = git(top)
        .args(["diff", "--quiet", &earlier.head, head, "--"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_locked()?;
    if same.success() {
        return Err(die(format!(
            "nothing changed since {}: the work in {} is the work it reviewed",
            earlier.run_id,
            top.display()
        )));
    }
    Ok(())
}

/// whooper review-local-work: snapshots the checkout's work, writes a work item for it in
/// <state>/local/, and runs `whooper review` on it with the options laid over the config. Without
/// --wait it prints the run ID once the review made its run folder and leaves it running in a session
/// of its own; with --wait it waits for the review, and with --swarm N for the swarm it then starts,
/// and prints the result (result). Exits 1 when the review failed.
pub fn review_local(args: &[String]) -> Result<()> {
    let o = parse(args)?;
    let whooper = Whooper::load()?;
    let earlier = o
        .follow_up
        .as_deref()
        .map(|id| earlier(&whooper.state, id))
        .transpose()?;
    // A follow-up reviews the checkout its earlier review read, unless a path says otherwise.
    let start = o
        .path
        .clone()
        .or_else(|| earlier.as_ref().map(|e| e.path.clone()))
        .unwrap_or_else(|| PathBuf::from("."));
    let top = PathBuf::from(
        output(git(&start).args(["rev-parse", "--show-toplevel"]))
            .map_err(|_| die(format!("{} is not in a git checkout", start.display())))?,
    );
    // A follow-up of the checkout its earlier review read is of the repo that review named, which
    // --repo may have given: the page's --from-page can't give it again.
    let repo = match earlier
        .as_ref()
        .filter(|e| o.repo.is_none() && e.path == top)
    {
        Some(e) => e.repo.clone(),
        None => find_repo(&whooper, &top, o.repo.as_deref())?,
    };
    whooper.repo(&repo)?;
    if let Some(e) = earlier.as_ref().filter(|e| e.repo != repo) {
        return Err(die(format!(
            "{} reviewed {}, not {repo}; a follow-up reviews the same repo's work",
            e.run_id, e.repo
        )));
    }
    let settings = &whooper.limits.local;
    let branch = output(git(&top).args(["rev-parse", "--abbrev-ref", "HEAD"]))?;
    let checkout_head = output(git(&top).args(["rev-parse", "HEAD"]))?;
    let (head, snapshot) = snapshot(&top, settings.uncommitted && !o.committed)?;
    if let Some(e) = &earlier {
        follows(&top, e, &head)?;
    }
    // A follow-up compares the work to the base its earlier review did, unless --base says.
    let base_ref = base_ref(
        &top,
        o.base
            .as_deref()
            .or(earlier.as_ref().and_then(|e| e.base_ref.as_deref()))
            .or(settings.base.as_deref()),
    );
    let base_sha = output(git(&top).args(["rev-parse", &format!("{base_ref}^{{commit}}")]))
        .map_err(|_| die(format!("{base_ref} names no commit in {}", top.display())))?;
    let merge_base = output(git(&top).args(["merge-base", &head, &base_sha]))?;
    if output(git(&top).args(["diff", "--name-only", &merge_base, &head]))?.is_empty() {
        return Err(die(format!(
            "nothing to review: {} has no changes since {base_ref}",
            top.display()
        )));
    }
    let skip = o.skip.clone().unwrap_or_else(|| settings.skip.clone());
    // The swarm's agents and the capture's run once the review ends, on the swarm's settings; a swarm
    // that cannot start is refused now rather than after the review.
    let agents = o.swarm.agents.unwrap_or(settings.swarm);
    let options = crate::swarm::Options {
        agents: Some(agents),
        angles: o.swarm.angles.clone(),
        ai: o.swarm.ai.clone(),
        model: o.swarm.model.clone(),
        minutes: o.swarm.minutes,
    };
    crate::swarm::agents_and_angles(&whooper, &options)?;
    // A swarm on a provider whose repo or AI can't run there is refused now too. When the review runs
    // on the same provider, the swarm starts from the setup snapshot the review keeps.
    if o.wait && agents > 0 {
        let ai = o.swarm.ai.clone().unwrap_or_else(|| whooper.agent("swarm"));
        crate::swarm_place::for_repo(&whooper, &repo, &ai)?;
    }
    // A revision that names no branch, such as HEAD~1 or @{u}, goes to the review as its commit,
    // which the review takes as a base as it does a branch's name.
    let branch_name = git(&top)
        .args(["check-ref-format", "--branch", &base_ref])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_locked()
        .is_ok_and(|s| s.success());
    let mut item = json!({
        "repo": repo,
        "kind": "local",
        "head_sha": head,
        "base_ref": if branch_name { &base_ref } else { &base_sha },
        "base_sha": base_sha,
        "reason": "you asked for a review of your local work",
        "local": {"path": top, "branch": branch, "snapshot": snapshot, "skip": skip,
                  "checkout_head": checkout_head},
    });
    // A follow-up is a review of kind follow_up, as a PR's is (src/follow_up.rs), whose diff starts at
    // the earlier review's head and whose items are its chain's findings.
    if let Some(e) = &earlier {
        item["kind"] = json!(crate::follow_up::KIND);
        item["reason"] = json!(format!(
            "you asked for a follow-up of your local review {}",
            e.run_id
        ));
        item["follow_up"] = json!({"run_id": e.run_id, "head_sha": e.head, "since_head": e.head,
                                   "since_run": e.run_id});
    }
    let folder = whooper.state.join("local");
    fs::create_dir_all(&folder)?;
    let (stamp, item_path) = new_item(&folder, &fsx::pretty(&item))?;
    let printed = folder.join(format!("{stamp}.out"));
    let errors = folder.join(format!("{stamp}.log"));
    let mut command = Command::new(fsx::me()?);
    command
        .arg("review")
        .arg(&item_path)
        .env(
            config::OVERLAY,
            Value::Object(overlay(&whooper, &o)).to_string(),
        )
        .stdin(Stdio::null())
        .stdout(fs::File::create(&printed)?)
        .stderr(fs::File::create(&errors)?);
    signals::catch();
    let mut child = eevee_os::process::spawn_in_session(&mut command)?;
    // The review prints its run folder as soon as it makes it.
    let run = loop {
        if let Some(line) =
            fsx::read_text(&printed).and_then(|t| t.lines().next().map(String::from))
        {
            break PathBuf::from(line.trim());
        }
        if child.try_wait()?.is_some() {
            let said = fsx::read_text(&errors).unwrap_or_default();
            return Err(die(format!(
                "the review ended before it started: {}",
                said.trim()
            )));
        }
        if signals::stopping() {
            proc::stop_tree(child.id() as i32);
            return Err(proc::stopped());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let run_id = fsx::name_of(&run);
    if !o.wait {
        if o.json {
            println!(
                "{}",
                fsx::pretty(&json!({"run_id": run_id, "status": "reviewing", "run": run}))
            );
        } else {
            println!(
                "Reviewing {repo} {branch} as run {run_id}; whooper review-local-work --wait waits for the result, and Whooper's page shows it."
            );
        }
        return Ok(());
    }
    // The swarm's agents start from the review's snapshot on a provider (a capture runs on this
    // Mac): this process uses it, so the review, which otherwise deletes it as it ends, leaves it
    // to them.
    let follows = agents > 0;
    let review_ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let holding = follows.then(|| {
        let (run, review_ended) = (run.clone(), review_ended.clone());
        std::thread::spawn(move || {
            crate::swarm_place::hold(&run, &|| {
                review_ended.load(std::sync::atomic::Ordering::SeqCst)
            })
        })
    });
    let group = child.id() as i32;
    let ended = proc::wait_ticking(&mut child, None, &mut || {
        if signals::stopping() {
            proc::stop_tree(group);
        }
    });
    review_ended.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(holding) = holding {
        let _ = holding.join();
    }
    // Once the swarm ends, or the review didn't, the snapshot is theirs to let go.
    let _release = Release(follows.then(|| run.clone()));
    if ended == Ended::Stopped {
        return Err(proc::stopped());
    }
    let reviewed = matches!(ended, Ended::Exited(0)) && run.join("findings.json").is_file();
    if !reviewed {
        crate::review::keep_error_output(&run, &fsx::read_text(&errors).unwrap_or_default());
    }
    // Once the review ends, the swarm's agents and the capture's run at once. One that can't start
    // goes in the result beside the review's findings, which the agent needs either way.
    let mut swarm_error = None;
    let mut capture = None;
    if reviewed
        && agents > 0
        && let Err(e) = crate::swarm::start(&whooper, &run, &run_id, &options)
    {
        swarm_error = Some(e.message);
    }
    if reviewed && o.capture {
        capture = Some(crate::capture::start(&whooper, &run, &run_id, &options).map(|(n, _)| n));
    }
    let jobs = wait_for_jobs(&whooper.state, &run)?;
    let swarm = jobs
        .iter()
        .filter_map(|job| {
            let Kind::Swarm { angle } = &job.settings.kind else {
                return None;
            };
            let (status, error) = match &job.ended {
                Some((EndReason::Completed, _)) => ("answered", None),
                Some((EndReason::Interrupted, _)) => ("stopped", None),
                Some((_, error)) => ("failed", error.clone()),
                None => ("failed", None),
            };
            Some(json!({"chat": job.id.as_str(), "angle": angle,
                        "title": crate::swarm::angle(angle).map(|a| a.title),
                        "status": status, "answer": job.answer, "error": error}))
        })
        .collect();
    let capture = capture.map(|started| match started {
        Ok(n) => captured(&run, n),
        Err(e) => json!({"id": null, "status": "failed", "problem": e.message, "frames": []}),
    });
    let mut result = result(&run, &run_id, &repo, &branch, snapshot, swarm, capture);
    result["swarm_error"] = json!(swarm_error);
    if o.json {
        println!("{}", fsx::pretty(&result));
    } else {
        print!("{}", words(&result));
    }
    if reviewed {
        Ok(())
    } else {
        Err(Exit::new(1, ""))
    }
}

/// Writes the work item text as a new file in folder, named by the UTC time to the millisecond, with
/// -2, -3, and so on when a review-local-work started in the same millisecond took that name, and
/// returns the name and the file. Its .out and .log beside it are this review's alone: two reviews
/// that wrote one item would review the same work and print one run folder, so each would report the
/// same run.
fn new_item(folder: &Path, text: &str) -> Result<(String, PathBuf)> {
    use std::io::Write;
    let stamp = crate::status::run_clock()
        .strftime("%Y%m%dT%H%M%S%.3fZ")
        .to_string();
    let mut n = 1;
    loop {
        let name = match n {
            1 => stamp.clone(),
            _ => format!("{stamp}-{n}"),
        };
        let path = folder.join(format!("{name}.json"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(text.as_bytes())?;
                return Ok((name, path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    }
}

/// The run's job chats (ask_chat::jobs), the swarm's and the capture's, once none is busy.
fn wait_for_jobs(state: &Path, run: &Path) -> Result<Vec<crate::ask_chat::JobChat>> {
    loop {
        let jobs = crate::ask_chat::jobs(state, run);
        if jobs.iter().all(|job| !job.busy) {
            return Ok(jobs);
        }
        proc::check()?;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Capture n of run as --json prints it: its status, summary, and frames, each frame's files relative
/// to folder, the capture's absolute folder, with Whooper's boxes or changed lines
/// (capture::read_all), and the capture agent's answer.
fn captured(run: &Path, n: u64) -> Value {
    let mut capture = crate::capture::read_all(run)
        .as_array()
        .and_then(|all| all.iter().find(|c| c["id"] == json!(n)).cloned())
        .unwrap_or_else(|| json!({"id": n, "status": "failed", "problem": "its chat is gone"}));
    capture["folder"] = json!(std::path::absolute(crate::capture::folder(run, n)).ok());
    capture
}

/// What --wait --json prints: the run, the work, the review's status and verdict, its findings, and
/// the swarm's answers; a failed review says why.
fn result(
    run: &Path,
    run_id: &str,
    repo: &str,
    branch: &str,
    snapshot: bool,
    swarm: Vec<Value>,
    capture: Option<Value>,
) -> Value {
    let ran = fsx::read_json(&run.join("run.json")).unwrap_or_default();
    let findings = fsx::read_json(&run.join("findings.json"));
    let status = match &findings {
        Some(f) => f["status"].clone(),
        None => json!("failed"),
    };
    let listed: Vec<Value> = findings
        .as_ref()
        .and_then(|f| f["findings"].as_array())
        .into_iter()
        .flatten()
        .map(|f| {
            json!({"id": f["id"], "path": f["path"], "line": f["line"], "side": f["side"],
                   "kind": f["kind"], "title": f["title"], "draft": f["draft"]})
        })
        .collect();
    json!({
        "run_id": run_id,
        "run": run,
        "repo": repo,
        "branch": branch,
        "head_sha": ran["head_sha"],
        "merge_base": ran["merge_base"],
        "snapshot": snapshot,
        "status": status,
        "verdict": findings.as_ref().map(|f| f["approval"]["verdict"].clone()),
        "verdict_reason": findings.as_ref().map(|f| f["approval"]["reason"].clone()),
        "skip_reason": findings.as_ref().map(|f| f["skip_reason"].clone()),
        "findings": listed,
        "failure": fsx::read_text(&run.join("failure.txt")).map(|t| t.trim().to_string()),
        "swarm": swarm,
        "capture": capture,
        // A follow-up's judgments of the earlier findings (follow_up::report); null for a first review.
        "follow_up": crate::follow_up::report(run),
    })
}

/// The result in words, for a terminal.
fn words(result: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    if result["status"] == "failed" {
        return format!(
            "The review of {} {} failed: {}\n",
            text(&result["repo"]),
            text(&result["branch"]),
            text(&result["failure"])
        );
    }
    let mut out = format!(
        "Reviewed {} {} (run {}): {}: {}\n",
        text(&result["repo"]),
        text(&result["branch"]),
        text(&result["run_id"]),
        text(&result["verdict"]),
        text(&result["verdict_reason"])
    );
    // A follow-up says first what became of the earlier findings, each with its status.
    if let Some(f) = result["follow_up"].as_object() {
        out += &format!(
            "\nFollow-up of {}: {}\n",
            text(&f["of_run"]),
            f["words"]
                .as_str()
                .unwrap_or("the review said nothing of the earlier findings")
        );
        if let Some(summary) = f["summary"].as_str() {
            out += &format!("{summary}\n");
        }
        for i in f["items"].as_array().into_iter().flatten() {
            let said = i["problem"].as_str().or(i["evidence"].as_str());
            out += &format!(
                "- {} [{}] {}:{} {}{}\n",
                text(&i["id"]),
                text(&i["status"]),
                text(&i["path"]),
                i["line"],
                text(&i["title"]),
                said.map_or(String::new(), |s| format!(": {s}"))
            );
        }
    }
    for f in result["findings"].as_array().into_iter().flatten() {
        out += &format!(
            "\n{}:{} [{}] {}\n{}\n",
            text(&f["path"]),
            f["line"],
            text(&f["kind"]),
            text(&f["title"]),
            text(&f["draft"])
        );
    }
    if let Some(c) = result["capture"].as_object() {
        let folder = c["folder"]
            .as_str()
            .map_or(String::new(), |f| format!(", in {f}"));
        out += &format!(
            "\nChange capture ({}){folder}: {}\n",
            text(&c["status"]),
            text(if c["summary"].is_string() {
                &c["summary"]
            } else {
                &c["problem"]
            })
        );
        for f in c["frames"].as_array().into_iter().flatten() {
            let differs = match f["kind"].as_str() {
                Some("image") => format!("{} boxes", f["boxes"].as_array().map_or(0, Vec::len)),
                _ => format!(
                    "{} changed lines",
                    f["head_changed"].as_array().map_or(0, Vec::len)
                ),
            };
            out += &format!(
                "- {}: base {}, head {}, {differs}\n",
                text(&f["title"]),
                f["base"].as_str().unwrap_or("none"),
                f["head"].as_str().unwrap_or("none")
            );
        }
    }
    for a in result["swarm"].as_array().into_iter().flatten() {
        out += &format!(
            "\nSwarm agent, {} ({}):\n{}\n",
            text(&a["title"]),
            text(&a["status"]),
            text(&a["answer"])
        );
    }
    if let Some(e) = result["swarm_error"].as_str() {
        out += &format!("\nThe swarm didn't start: {e}\n");
    }
    out
}

/// Takes this process out of the users of the snapshot of the review whose run directory it holds,
/// as it ends (swarm_place::hold, swarm_place::release).
struct Release(Option<PathBuf>);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(run) = &self.0 {
            crate::swarm_place::release(run, std::process::id() as i64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remotes_url_names_its_github_repo() {
        for (url, repo) in [
            (
                "https://github.com/example-org/widgets.git",
                Some("example-org/widgets"),
            ),
            (
                "git@github.com:example-org/widgets.git",
                Some("example-org/widgets"),
            ),
            (
                "https://github.com/example-org/widgets",
                Some("example-org/widgets"),
            ),
            (
                "ssh://git@github.com/example-org/widgets/",
                Some("example-org/widgets"),
            ),
            ("https://gitlab.com/example-org/widgets.git", None),
            ("https://github.com/example-org", None),
        ] {
            assert_eq!(github_repo(url).as_deref(), repo, "{url}");
        }
    }
}
