//! Wooper: finds the pull requests that are the user's review work, reviews each with an agent, and
//! answers Prompting Time's plugin actions. One program; each command is a subcommand, such as
//! `wooper status`.

mod activity;
mod agent;
mod answer;
mod ask;
mod ask_chat;
mod ask_place;
mod ask_read;
mod ask_tools;
mod ask_trees;
mod ask_workspace;
mod backfill;
mod base_change;
mod cache;
mod capture;
mod carried;
mod check;
mod checkouts;
mod clean;
mod cleanups;
mod code_explain;
mod config;
mod connections;
mod decide;
mod description;
mod details;
mod diff;
mod env_init;
mod environment_file;
mod examples;
mod fixes;
mod fixing;
mod follow_up;
mod fsx;
mod gaps;
mod gh;
mod gh_reads;
mod importers;
mod intent;
mod kept;
mod local;
mod lock;
mod poll;
mod proc;
mod processes;
mod prompt;
mod push;
mod queue_order;
mod rebase;
mod request;
mod rereview;
mod review;
mod review_decision;
mod review_message;
mod round;
mod sandbox_check;
mod sandbox_host;
mod schema;
mod select;
mod sessions;
mod settle;
mod since;
mod skill_source;
mod skills;
mod stack;
mod status;
mod stores;
mod streaming;
mod submit;
mod swarm;
mod swarm_place;
mod sync;
mod watch;
mod work;

use eevee_os::signals;
use std::ffi::OsString;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use fsx::Result;

#[derive(Parser)]
#[command(
    name = "wooper",
    about = "Reviews the pull requests that are your review work"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prints Wooper's status as JSON.
    Status {
        /// Adds reviews: every review of the last 30 days, each PR's older ones too, which the page
        /// reads from wooper reviews and wooper show --versions instead.
        #[arg(long)]
        reviews: bool,
    },
    /// Lists what is stuck, the Wooper processes that run, and what stopped reviews left behind;
    /// as JSON with --json. --stop <id> stops one running item it lists, and --clear removes what it
    /// lists as left behind.
    Processes {
        #[arg(long, conflicts_with_all = ["stop", "clear"])]
        json: bool,
        /// Stops the running item with this ID, as wooper processes lists it: a review, an ask or
        /// fix agent, a sync, a wooper sandbox run, or a sandbox keeper, whose sandbox it deletes.
        #[arg(long, conflicts_with = "clear")]
        stop: Option<String>,
        /// Removes what wooper processes lists as left behind.
        #[arg(long)]
        clear: bool,
    },
    /// Prints one review run as JSON, or with --asks only its chats, each its newest items, or with
    /// --activity only its steps and setup.log's last lines, or with --versions every review of its
    /// PR, or with --diff parts of its diff.patch, or with --file lines of one of its changed files at
    /// its head or merge base, or with --image one image of its PR description.
    Show {
        run_id: String,
        #[arg(long, conflicts_with_all = ["file", "image", "capture", "activity"])]
        asks: bool,
        /// With --asks: only this chat of the run, by its id.
        #[arg(long, requires = "asks")]
        chat: Option<String>,
        /// With --asks --chat: only the chat's items before this seq, the newest --limit of them, as
        /// the page reads a long chat's older items.
        #[arg(long, requires = "chat")]
        before: Option<u64>,
        /// With --asks: the most items of each chat, its newest, from 1; 80 without it, at most 500.
        #[arg(long, requires = "asks", value_parser = clap::value_parser!(u64).range(1..))]
        limit: Option<u64>,
        /// Every review of the run's PR, or of its checkout's branch for local work, newest first,
        /// as wooper status --reviews gives them.
        #[arg(long, conflicts_with_all = ["asks", "activity", "file", "image", "capture"])]
        versions: bool,
        #[arg(long, conflicts_with_all = ["asks", "file", "image", "capture"])]
        activity: bool,
        /// One side, base or head, of a frame of a capture, both counted from 0: <n> <frame> <side>.
        #[arg(long, num_args = 3, value_names = ["N", "FRAME", "SIDE"], conflicts_with_all = ["file", "image"])]
        capture: Option<Vec<String>>,
        /// Image <n> of the PR's description as Wooper saved it, as a data URL, counted from 0.
        #[arg(long, conflicts_with = "file")]
        image: Option<usize>,
        /// A file the review's diff changes, by its path at --side.
        #[arg(long, conflicts_with = "diff")]
        file: Option<String>,
        /// Parts of the review's diff.patch, each a file's diff, by their numbers in the patch, as
        /// wooper show lists them in diff_files for a diff too big to print whole: such as 0-3,7.
        #[arg(long, conflicts_with_all = ["asks", "versions", "activity", "image", "capture"])]
        diff: Option<String>,
        /// head, the PR's head commit (the default), or base, the merge base.
        #[arg(long, requires = "file", value_parser = ["head", "base"])]
        side: Option<String>,
        /// The lines to print, first and last inclusive, such as 40-59; every line without it.
        #[arg(long, requires = "file")]
        lines: Option<String>,
    },
    /// Reads the review's PR description, labels, branches, reviewers, and CI checks from GitHub
    /// now, saves them in its run folder, and prints them as JSON. Posts nothing.
    Details { run_id: String },
    /// Prints a review's drafts, or changes them: include, leave-out, include-fix, leave-out-fix, text, add, remove, approve, comment, message.
    Draft {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Posts a review's drafts to GitHub as the user.
    Submit {
        run_id: String,
        #[arg(long)]
        print: bool,
        #[arg(long)]
        allow_mentions: bool,
        #[arg(long)]
        approve_anyway: bool,
        #[arg(long)]
        expect: Option<String>,
        /// Push the included fixes to the PR's branch first, one commit each.
        #[arg(long)]
        with_fixes: bool,
        /// Post the review a submit saved after it pushed the fixes and GitHub refused the review,
        /// at the head the push made, pushing nothing.
        #[arg(long, conflicts_with_all = ["allow_mentions", "approve_anyway", "with_fixes", "posted_by_hand"])]
        post_only: bool,
        /// Record that you posted on GitHub yourself the review a submit pushed the fixes of and
        /// couldn't post, so it no longer waits on you; posts nothing.
        #[arg(long, conflicts_with_all = ["print", "expect", "allow_mentions", "approve_anyway", "with_fixes"])]
        posted_by_hand: bool,
    },
    /// Reads, or replaces, the message of the review wooper submit posted, on GitHub, or posts a
    /// comment on the PR for a review submitted without one.
    ReviewMessage {
        #[command(subcommand)]
        action: ReviewMessageAction,
    },
    /// Reads, or changes, the decision of the review wooper submit posted: approves the PR with a new
    /// review, or withdraws an approval, since GitHub can't change a submitted review's state.
    ReviewDecision {
        #[command(subcommand)]
        action: ReviewDecisionAction,
    },
    /// Prints each PR's newest review that started since a time, and each older one that still waits
    /// on you, as JSON; with --past, a page of those you removed.
    Reviews {
        #[arg(long)]
        since: Option<String>,
        /// A page of the reviews you removed that started since, newest first, which Past reviews
        /// shows, in place of the Reviews tab's.
        #[arg(long)]
        past: bool,
        /// With --past: only the reviews whose title, repo, PR number, author, or branch hold every
        /// word of it, ignoring case.
        #[arg(long, requires = "past")]
        query: Option<String>,
        /// With --past: the most reviews the page holds, 50 without it, at most 500.
        #[arg(long, requires = "past", value_parser = clap::value_parser!(u64).range(1..=500))]
        limit: Option<u64>,
        /// With --past: the next_cursor the page before printed, for the page after it.
        #[arg(long, requires = "past")]
        cursor: Option<String>,
    },
    /// Queues another review of each PR, by a run ID or owner/repo#123, and asks wooper run to start
    /// it now; it unparks the PR, and unmarks it as done or removed.
    Rerun {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
        /// Asks for a full review, of the whole PR rather than what changed since its earlier review,
        /// which the review agent may not skip, as Review anyway does.
        #[arg(long)]
        full: bool,
    },
    /// Stops running reviews, by a run ID or owner/repo#123, which then show as stopped by you, and
    /// fail as any review does: the next round retries each, at most 3 times at its head.
    Stop {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
    },
    /// Parks PRs, by a run ID or owner/repo#123, stopping a review that runs, so Wooper reviews none
    /// of them until --undo unparks them or a rerun.
    Park {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
        #[arg(long)]
        undo: bool,
    },
    /// Marks PRs done, by a run ID or owner/repo#123, at the head their review reviewed, without
    /// posting it, so no round reviews them at that head; new commits bring a re-review. --undo
    /// unmarks them.
    Done {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
        #[arg(long)]
        undo: bool,
    },
    /// Takes PRs off the lists, by a run ID or owner/repo#123, at the head of their review, or of
    /// their review that waits to start, so no round reviews them at that head; new commits or a new
    /// request bring them back. --undo puts them back.
    Remove {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
        #[arg(long)]
        undo: bool,
    },
    /// Takes PRs' reviews that wait to start off the queue, by owner/repo#123 or a run ID, holding
    /// nothing back: the next poll, sync, or request may queue them again.
    Unqueue {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
    },
    /// Finds the pull requests a request names and the rest of their stacks, as JSON; with --queue,
    /// queues reviews of them and asks wooper run to start them now. Reads GitHub; posts nothing.
    Request {
        #[arg(num_args = 0.., allow_hyphen_values = false)]
        text: Vec<String>,
        #[arg(long)]
        queue: bool,
        #[arg(long = "pick")]
        pick: Vec<String>,
        /// With --queue: review each PR again once new commits change its code, as Slack asks are;
        /// without it each requested review runs once.
        #[arg(long)]
        rereview: bool,
    },
    /// Pauses wooper-run's scheduled rounds.
    Pause,
    /// Resumes wooper-run's scheduled rounds.
    Resume,
    /// Prints or saves the settings a settings form edits: get, or set <json>.
    Settings {
        #[arg(num_args = 0..)]
        args: Vec<String>,
    },
    /// Runs rounds on the config's [schedule] until stopped.
    Run,
    /// Restarts wooper run in place with bin/wooper as it is now, as after an update; the round it
    /// runs and the round's reviews go on.
    Restart,
    /// Reads whether each listed review's PR is open, merged, or closed, and whether it has new
    /// commits, and skips the reviews of merged PRs; then starts the recheck list's reviews a round
    /// would start, whatever the hours. Reads GitHub; posts nothing.
    Sync {
        /// Reads only this review's PR, now, as the page does when it opens the review.
        #[arg(long)]
        run: Option<String>,
        /// Starts none of the recheck list's reviews afterwards, as wooper run's own syncs do outside
        /// the [schedule] hours and while paused.
        #[arg(long, hide = true)]
        no_start: bool,
        /// Starts only the re-reviews and follow-ups syncs queued, as wooper run's own syncs do within
        /// the [schedule] hours.
        #[arg(long, hide = true, conflicts_with = "no_start")]
        start_synced: bool,
    },
    /// Starts now the review the recheck list holds for each PR, by a run ID or owner/repo#123, such
    /// as a re-review a sync queued, keeping the list's holds.
    Start {
        #[arg(long = "item")]
        item: Vec<String>,
        pr_ref: Option<String>,
    },
    /// Changes the order the reviews that wait start in: move <owner/repo#123> --before
    /// <owner/repo#123> | --top | --bottom. Running reviews go on; the holds, the hours, and
    /// which round starts a review stay as they were.
    Queue {
        #[command(subcommand)]
        action: QueueAction,
    },
    /// Asks wooper run for a whole round now, whatever the hours and a pause: sync, fetch, poll,
    /// select, and reviews. Says each step as it goes, then what the round started; while a round
    /// already runs, follows that one instead. Posts nothing.
    Check {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0.., hide = true)]
        args: Vec<String>,
    },
    /// Runs a build or test command of this checkout in a sandbox on the reviews' provider, rather
    /// than on this Mac: run [--fresh] [--pr <n>] [--repo <owner/name>] -- <command> runs it in the
    /// sandbox the PR's review kept, else in one from the repo's dependency store, and exits with
    /// its exit code; delete [--repo <owner/name>] deletes this checkout's check sandbox.
    Sandbox {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Keeps a sandbox for follow-ups until it is due (src/kept.rs): <id> | --sweep [--list] |
    /// --run <run-id>.
    #[command(name = "sandbox-keeper", hide = true)]
    SandboxKeeper {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Runs one round now, in this process: fetch, poll, select, and a review of each selected item.
    /// Posts nothing. wooper run starts one for each round; to start a round now, use wooper check.
    #[command(hide = true)]
    Round {
        /// Reviews only what the user queued, with no poll, as wooper run does once the user queues a review.
        #[arg(long, hide = true)]
        user: bool,
    },
    /// Starts an Ask conversation about a review: <run-id> <question> [--finding <finding-id>] [--quote <text> [--from <where>]] [--wait] [--json], or goes on with one: <run-id> --chat <id> (<message> [--wait] | --stop | --steer <text> | --steer-queued <queued-id> | --queue-edit <queued-id> <text> | --queue-remove <queued-id> | --queue-resume) [--json].
    Ask {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Prints as JSON the models and efforts an AI (claude, codex, or devin) offers an Ask
    /// conversation, as eevee-chat lists them from its CLI, kept in $XDG_CACHE_HOME/wooper/model-choices
    /// for an hour; with --refresh, read from the CLI now (src/ask_chat.rs).
    #[command(name = "ask-choices")]
    AskChoices {
        #[arg(long)]
        refresh: bool,
        ai: String,
    },
    /// Chooses the model, effort, and context budget, as JSON such as {"ai": "devin", "model": "m"},
    /// that the Ask conversation --chat names runs from its next message, printing it as show --asks
    /// does; either way the choice the review's new Ask conversations start with. Refused for a
    /// swarm agent's, a capture's, or the fix agent's chat, another AI than the chat's, an effort on
    /// Devin, a budget the AI doesn't take, and a model or effort the AI's list doesn't offer when
    /// Wooper already holds that list (src/ask_chat.rs).
    #[command(name = "ask-choose")]
    AskChoose {
        run_id: String,
        #[arg(long)]
        chat: Option<String>,
        choice: String,
    },
    /// Reviews work in one of your checkouts before it is a pull request, with the review a PR gets:
    /// [path] [--repo owner/repo] [--base REF] [--committed] [--ai AI] [--model M] [--sessions N]
    /// [--skills a,b] [--timeout MIN] [--skip steps] [--swarm N] [--swarm-ai AI] [--swarm-model M]
    /// [--swarm-angles a,b] [--swarm-timeout MIN] [--capture] [--follow-up RUN] [--wait] [--json].
    /// --follow-up RUN makes it a follow-up of RUN, a finished review of the same repo's local work:
    /// it judges each finding of RUN and of the reviews RUN followed up on (fixed, fixed_incorrectly,
    /// open, doesnt_hold) and reviews what changed since RUN's head, in RUN's checkout and repo unless
    /// a path says; work rebased or amended since RUN is refused. Changes nothing in the checkout and
    /// posts nothing.
    #[command(name = "review-local-work")]
    ReviewLocalWork {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Starts an agent that shows what a review's change does by running it at the merge base and at
    /// the head, saving each pair of screenshots or outputs as a frame: <run-id> [--ai AI] [--model M]
    /// [--timeout MIN] [--json], on the swarm's AI and model unless they say. Returns once its ask has
    /// started; posts nothing.
    Capture {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Starts an agent that fixes the review's included comments that have no fix yet, one commit per
    /// comment, which Wooper saves as patches under their comments: <run-id> [--json]. Returns once
    /// its ask has started; posts and pushes nothing.
    Fixes {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Starts several agents at once that each try to break a review's PR from one angle, as asks in
    /// checkouts of their own: <run-id> [--agents N] [--angles a,b] [--ai AI] [--model M] [--timeout
    /// MIN] [--json], [swarm] agents and angles unless they say, at most 6. Returns once each ask has
    /// started; posts nothing.
    Swarm {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Explains one changed function, or hunk, of a finished review for the page's explain button:
    /// what it does, what the PR changed in it and why, its callers, and questions to ask next, with
    /// the AI [jobs] rewrite_places names, on its ask model, reading the review's head read-only; saves it
    /// in the run's folder, and prints a saved one at once: <run-id> --file <path> --name <name>
    /// --lines <first>-<last>; --stop instead of --lines stops one. Posts nothing.
    #[command(name = "explain-code")]
    ExplainCode {
        #[arg(allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Reads for an agent, which writes nothing on GitHub, of the config's repos only: github <gh read>,
    /// one of gh's read commands such as pr view <n> -R <owner/repo>, or a REST endpoint under
    /// repos/<owner>/<repo>/ with GET; pr <owner/repo> <n>, which fetches PR n's head into Wooper's
    /// clone and prints its commit; or git <owner/repo>
    /// <log|show|diff|grep|ls-tree|blame|merge-base|rev-parse> [args] in that clone. In an agent's
    /// program it sends the read to its job's broker, which reads with your gh login.
    #[command(name = "ask-read")]
    AskRead {
        #[arg(allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Runs a failed cleanup's teardown script again, as it ran, once nothing holds its checkout
    /// folder; wooper status lists failed cleanups.
    Cleanup {
        #[arg(allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// For an ask's agent: runs the repo's setup script for the ask's checkout folder, which
    /// WOOPER_ASK_WORKSPACE names, and prints how to use the variables it leaves; teardown runs the
    /// teardown script.
    #[command(name = "ask-setup")]
    AskSetup {
        #[arg(allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Runs a command with only the GitHub access Wooper's agents get: no login, and reads through a
    /// broker of its own. `wooper agent-env gh pr view <n> -R <owner/repo>` reads through Wooper, and
    /// `wooper agent-env gh api user` is refused.
    #[command(name = "agent-env")]
    AgentEnv {
        #[arg(allow_hyphen_values = true, num_args = 1.., trailing_var_arg = true, required = true)]
        args: Vec<String>,
    },
    /// Answers an approval a review's agent waits on (at [agents.<agent>] review_level ask, or at auto
    /// on Devin), with one of its options, as the review's page does: <run-id> <id> <option-id>, and
    /// with --guide, the reject-once option and text the agent gets as its next message. wooper
    /// status lists them in the running review's progress. Posts nothing.
    /// Prompting Time confirms it first, as a submit: --print writes the request and prints its
    /// fingerprint, answering nothing, and --expect <sha256> answers only that request.
    Approval {
        run_id: String,
        id: String,
        option: String,
        /// Answers the approval or question an Ask conversation's chat waits on (src/ask_chat.rs);
        /// a question with the option `answers` and an --answer for each of its questions.
        #[arg(long)]
        chat: Option<String>,
        #[arg(long = "answer")]
        answers: Vec<String>,
        /// Rejects the call once and gives the agent this text as its next message, about the call.
        #[arg(long)]
        guide: Option<String>,
        /// Writes what the confirmation shows to the approval's request file in Wooper's state and
        /// prints its fingerprint; answers nothing.
        #[arg(long)]
        print: bool,
        /// Answers only when the request rebuilt now has this fingerprint.
        #[arg(long)]
        expect: Option<String>,
    },
    /// Serves the Ask conversations' turns until none has work, unless wooper run or another
    /// command already does; the commands that write to a conversation start it (src/ask_chat.rs).
    #[command(name = "chat-host", hide = true)]
    ChatHost,
    /// Serves Wooper's tools to an Ask conversation's agent over MCP (src/ask_tools.rs); its CLI
    /// starts it: --state <state folder>.
    #[command(hide = true)]
    Mcp {
        #[arg(allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Checks a review's overview.json, given it or its run directory, against the diff.patch beside
    /// it, as Wooper will once the review ends, and prints each part it would leave out or change;
    /// fails when it finds any. Reads only.
    CheckOverview { path: std::path::PathBuf },
    /// Deletes Wooper's caches, which only save time: cache clear.
    Cache { action: String },
    /// Lists the checkouts that reviews which no longer run left, with sizes, and the sizes of the
    /// caches and run folders; with --yes removes those checkouts, trims the reviews' Go build cache, and
    /// drops the file contents a repo's clone fetched once it takes more than [cache] clone_gb. With
    /// --devin-sessions it lists the sessions Wooper's runs left in Devin's session list instead, and
    /// with --yes deletes them.
    Clean {
        /// Removes what it lists instead of only listing it.
        #[arg(long)]
        yes: bool,
        /// Lists the Devin sessions Wooper's runs left in the user's session store.
        #[arg(long)]
        devin_sessions: bool,
        /// Deletes what the review with this run ID made on its provider, as a stop of the review
        /// starts it doing, within 30 seconds.
        #[arg(long, hide = true)]
        run: Option<String>,
        /// The review's process, which it waits up to 10 seconds for, so what the review made as it
        /// stopped goes too.
        #[arg(long, hide = true)]
        after: Option<i32>,
        /// With --run, deletes only what that ask made on its provider (src/ask_place.rs,
        /// src/swarm_place.rs), and takes it out of the users of the run's snapshot.
        #[arg(long, hide = true)]
        ask: Option<u64>,
        /// With --run, deletes only the run's setup snapshot, as Remove has it do, leaving an ask that
        /// runs from it to end on its own.
        #[arg(long, hide = true)]
        snapshot: bool,
    },
    /// Fetches the file contents of the last [cache] history_days days of each repo's default branch
    /// into its clone, in batches, and drops the contents a clone fetched once it takes more than
    /// [cache] clone_gb; wooper run does this every 30 minutes. With --quiet it says nothing of a
    /// clone that needed nothing.
    Backfill {
        #[arg(long)]
        quiet: bool,
    },
    /// Dependency stores, which eevee owns and reviews on a provider start from (src/stores.rs):
    /// status lists each repo's stores, its builds, and how many recent reviews started from one;
    /// sync reports what Wooper's runs use and runs eevee's sync, which starts a build for each repo
    /// whose default branch's lockfiles match no store, and evicts, as wooper run does every 15
    /// minutes; rebuild <owner/name> builds the repo's store now.
    Store {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// eevee-env's command (`eevee-env store ...`), which eevee's sync starts builds with.
    #[command(name = "eevee-env", hide = true)]
    EeveeEnv {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Environment files: init <owner/name> writes a starter file for the repo from the lockfiles on
    /// its default branch in Wooper's clone, refusing to replace one (src/env_init.rs).
    Env {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Writes the user's open GitHub review requests to <state>/poll/github.json.
    #[command(hide = true)]
    Fetch,
    /// Lists the review work in <state>/poll/<time>.json and prints its path.
    #[command(hide = true)]
    Poll,
    /// Prints the work items a round starts, one JSON object a line.
    #[command(hide = true)]
    Select,
    /// Reviews one work item and prints its run directory, as for a replay with --as-of.
    #[command(hide = true)]
    Review {
        item: std::path::PathBuf,
        #[arg(long = "as-of")]
        as_of: Option<String>,
        #[arg(long = "dry-run", hide = true)]
        dry_run: bool,
    },
    /// Starts a provider's command (`<command> serve`) in a session of its own and becomes it, so the
    /// TERM a round or Prompting Time sends a review's group leaves the provider to delete the
    /// review's environments (src/review/env_place.rs).
    #[command(name = "provider-serve", hide = true)]
    ProviderServe {
        #[arg(allow_hyphen_values = true, num_args = 1.., trailing_var_arg = true, required = true)]
        args: Vec<String>,
    },
    /// Checks a review's commits out in a review checkout folder and hands it to its fix generation's
    /// conversation, for tests (ask_workspace::hand_over_command).
    #[command(name = "hand-over", hide = true)]
    HandOver {
        run_id: String,
        fixes: u64,
        #[arg(long)]
        env: Vec<String>,
    },
    /// Runs one of a review's steps on its run directory: connections, test-gaps, examples, or mutation.
    #[command(hide = true)]
    Step {
        name: String,
        run: std::path::PathBuf,
        /// The step's time limit in seconds instead of its own: [review] test_gaps_minutes for
        /// the test-gaps step, and any step's in tests.
        #[arg(long, hide = true)]
        seconds: Option<f64>,
    },
}

#[derive(Subcommand)]
enum ReviewMessageAction {
    /// Prints the posted review's message as GitHub has it now, with the one Wooper last set and
    /// the edits Wooper made, as JSON. Reads GitHub; posts nothing.
    Show { run_id: String },
    /// Replaces the posted review's message on GitHub with the text, as written.
    #[command(group(clap::ArgGroup::new("message").required(true).args(["text", "file"])))]
    Edit {
        run_id: String,
        /// The new message.
        #[arg(allow_hyphen_values = true)]
        text: Option<String>,
        /// A file holding the new message.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
        /// The `was` show printed: refuses, and posts nothing, when GitHub's message changed since.
        #[arg(long)]
        was: Option<String>,
        #[arg(long)]
        print: bool,
        #[arg(long)]
        expect: Option<String>,
    },
    /// Posts the text, as written, as a comment on the PR, for a review submitted without a message,
    /// which GitHub can't add one to.
    #[command(group(clap::ArgGroup::new("message").required(true).args(["text", "file"])))]
    Comment {
        run_id: String,
        /// The comment.
        #[arg(allow_hyphen_values = true)]
        text: Option<String>,
        /// A file holding the comment.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
        #[arg(long)]
        print: bool,
        #[arg(long)]
        expect: Option<String>,
    },
}

#[derive(Subcommand)]
enum ReviewDecisionAction {
    /// Prints the posted review's decision now, the changes made, the commit it was on, and the PR's
    /// head on GitHub now, as JSON. Reads GitHub; posts nothing.
    Show { run_id: String },
    /// Approves the PR with a new review at its head now, for a posted review that does not approve.
    Approve {
        run_id: String,
        /// The approval's message; none by default.
        #[arg(long, allow_hyphen_values = true, conflicts_with = "file")]
        message: Option<String>,
        /// A file holding the approval's message.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
        /// The PR head the user saw: refuses, and posts nothing, when the head is another now.
        #[arg(long)]
        head: Option<String>,
        #[arg(long)]
        print: bool,
        #[arg(long)]
        expect: Option<String>,
    },
    /// Withdraws the approval: dismisses it, or when GitHub refuses that, requests changes, which
    /// replaces it. GitHub requires the message for both.
    #[command(group(clap::ArgGroup::new("text").required(true).args(["message", "file"])))]
    Withdraw {
        run_id: String,
        /// Why you withdraw the approval.
        #[arg(long, allow_hyphen_values = true)]
        message: Option<String>,
        /// A file holding the message.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
        #[arg(long)]
        print: bool,
        #[arg(long)]
        expect: Option<String>,
    },
}

#[derive(Subcommand)]
enum QueueAction {
    /// Moves a PR's waiting review before or after another's, or to the top or the bottom of the
    /// queue. A review that waits for a later round, moved among the running round's queue, joins
    /// that round there, unless something holds it back, which the move then says.
    #[command(group(clap::ArgGroup::new("to").required(true).args(["before", "after", "top", "bottom"])))]
    Move {
        /// The PR whose review moves, as owner/repo#123.
        pr: String,
        /// The PR whose waiting review it goes ahead of.
        #[arg(long)]
        before: Option<String>,
        /// The PR whose waiting review it goes right after.
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        top: bool,
        #[arg(long)]
        bottom: bool,
        /// Prints {"pr", "queued", "pulled"}, the order it saved and whether the review joined the
        /// running round, as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// The refs a command such as rerun, park, or done acts on, each a run ID or owner/repo#123
/// (work::PrRef): the one given, or each --item once, in order.
fn refs_of(mut items: Vec<String>, pr_ref: Option<String>, command: &str) -> Result<Vec<String>> {
    match pr_ref {
        Some(id) if items.is_empty() => Ok(vec![id]),
        None if !items.is_empty() => {
            let mut seen = std::collections::HashSet::new();
            items.retain(|id| seen.insert(id.clone()));
            Ok(items)
        }
        _ => Err(fsx::Exit::new(1, usage(command).unwrap_or_default())),
    }
}

/// Runs act on each ref, one after another, and prints what it did (print_each).
fn each(runs: &[String], act: impl Fn(&str) -> Result<String>) -> Result<()> {
    print_each(runs, runs.iter().map(|run| act(run)).collect())
}

/// Prints what a command did for each run, given as done, in order: for one run, its line, failing as
/// it failed; for several, as Prompting Time's page reads them, {"format": 1, "results": [...]} with
/// each run's line as result or why it refused as error, and succeeds, since the results say which
/// refused.
fn print_each(runs: &[String], done: Vec<Result<String>>) -> Result<()> {
    if runs.len() == 1 {
        println!("{}", done.into_iter().next().unwrap()?);
        return Ok(());
    }
    let results: Vec<serde_json::Value> = runs
        .iter()
        .zip(done)
        .map(|(run, done)| match done {
            Ok(line) => serde_json::json!({"item": run, "result": line}),
            Err(refusal) => serde_json::json!({"item": run, "error": refusal.message}),
        })
        .collect();
    println!(
        "{}",
        fsx::pretty(&serde_json::json!({"format": 1, "results": results}))
    );
    Ok(())
}

/// The name of a command Prompting Time runs as an action marked `confirm: true` in
/// prompting-time-plugin.json, with whether this run only prints its request (--print); None for any
/// other command.
fn confirmed_action(command: &Command) -> Option<(&'static str, bool)> {
    use ReviewDecisionAction as Decision;
    use ReviewMessageAction as Message;
    Some(match command {
        Command::Approval { print, .. } => ("wooper approval", *print),
        Command::Submit { print, .. } => ("wooper submit", *print),
        Command::ReviewMessage {
            action: Message::Edit { print, .. },
        } => ("wooper review-message edit", *print),
        Command::ReviewMessage {
            action: Message::Comment { print, .. },
        } => ("wooper review-message comment", *print),
        Command::ReviewDecision {
            action: Decision::Approve { print, .. },
        } => ("wooper review-decision approve", *print),
        Command::ReviewDecision {
            action: Decision::Withdraw { print, .. },
        } => ("wooper review-decision withdraw", *print),
        _ => return None,
    })
}

fn run(cli: Cli) -> Result<()> {
    // The user confirms these in Prompting Time. Every agent Wooper starts runs with
    // eevee_os::agent::AGENT_VAR set (an Ask conversation's by eevee-chat, every other by agent::marker),
    // and many run shell commands without asking (Claude's auto mode, Devin's smart mode, a fix agent
    // at full), so one that ran these could answer its own approval or post as the user. A run that
    // acts is refused whether or not it has --expect, since submit and the review-message and
    // review-decision commands act without it; --print only shows the request. The marker is no
    // boundary: an agent can unset it. --expect is also refused unless Prompting Time is this
    // process's parent (submit::expected, through prompting_time_plugin's confirm).
    if let Some((command, false)) = confirmed_action(&cli.command)
        && let Some(agent) = std::env::var_os(eevee_os::agent::AGENT_VAR)
    {
        fail!(
            "{command}: refused: an agent Wooper started ran this ({}={}); the user confirms it in \
             Prompting Time",
            eevee_os::agent::AGENT_VAR,
            agent.to_string_lossy()
        )
    }
    match cli.command {
        Command::Settings { args } => {
            let config = config::load()?;
            match args.as_slice() {
                [get] if get == "get" => {
                    println!("{}", fsx::pretty(&config::read_settings(&config.values)?))
                }
                [set, values] if set == "set" => {
                    let values: serde_json::Value = serde_json::from_str(values).map_err(|e| {
                        fsx::Exit::new(1, format!("wooper-settings: the values are not JSON: {e}"))
                    })?;
                    config::write_settings(&values)?;
                }
                _ => fail!("usage: wooper settings get | set <json>"),
            }
            return Ok(());
        }
        Command::Run => return round::run(),
        Command::Processes { json, stop, clear } => {
            return processes::command(json, stop.as_deref(), clear);
        }
        Command::Cache { action } if action == "clear" => return cache::clear(),
        Command::Cache { .. } => fail!("usage: wooper cache clear"),
        Command::Clean {
            run: Some(run),
            after,
            ask,
            snapshot,
            ..
        } => return clean::reap(&run, after, ask, snapshot),
        Command::Clean {
            yes,
            devin_sessions: true,
            ..
        } => return agent::clean_devin_sessions(yes),
        Command::Clean { yes, .. } => {
            signals::catch();
            return clean::clean(yes);
        }
        Command::Backfill { quiet } => {
            signals::catch();
            return backfill::backfill(quiet);
        }
        Command::Store { args } => return stores::command(&args),
        Command::Check { args } if !args.is_empty() => return Err(sandbox_check::not_check(&args)),
        Command::Sandbox { args } => return sandbox_check::command(&args),
        Command::SandboxKeeper { args } => return kept::keeper_command(&args),
        Command::EeveeEnv { args } => return stores::eevee_env(&args),
        Command::Env { args } => return env_init::command(&args),
        Command::Round { user } => return round::round(user),
        Command::Ask { args } => return ask::ask(&args),
        Command::ChatHost => return ask_chat::chat_host(),
        Command::AskChoices { refresh, ai } => {
            println!(
                "{}",
                fsx::pretty(&serde_json::json!(ask_chat::choices(&ai, refresh)?))
            );
            return Ok(());
        }
        Command::AskChoose {
            run_id,
            chat,
            choice,
        } => {
            let wooper = config::Wooper::load()?;
            let chosen = ask_chat::choose(
                &wooper.state,
                &run_id,
                chat.as_deref(),
                &choice,
                &wooper.values,
            )?;
            println!("{}", fsx::pretty(&chosen));
            return Ok(());
        }
        Command::Swarm { args } => return swarm::swarm(&args),
        Command::Capture { args } => return capture::capture(&args),
        Command::Fixes { args } => return fixes::fixes(&args),
        Command::ReviewLocalWork { args } => return local::review_local(&args),
        Command::AskRead { args } => return ask_read::ask_read(&args),
        Command::Mcp { args } => return ask_tools::mcp(&args),
        Command::AskSetup { args } => return ask_workspace::ask_setup(&args),
        Command::HandOver { run_id, fixes, env } => {
            return ask_workspace::hand_over_command(&run_id, fixes, &env);
        }
        Command::Cleanup { args } => return cleanups::cleanup(&args),
        Command::AgentEnv { args } => return agent::github::agent_env(&args),
        Command::ProviderServe { args } => {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid takes no arguments and touches no memory of ours.
            unsafe { libc::setsid() };
            let e = std::process::Command::new(&args[0]).args(&args[1..]).exec();
            fail!("wooper-provider-serve: can't start {}: {e}", args[0])
        }
        Command::ExplainCode { args } => return code_explain::explain_code(&args),
        Command::CheckOverview { path } => return diff::check_command(&path),
        Command::Approval {
            run_id,
            id,
            option,
            chat,
            answers,
            guide,
            print,
            expect,
        } => {
            return answer::command(
                &config::state_dir()?,
                &run_id,
                chat.as_deref(),
                &id,
                &option,
                guide.as_deref(),
                &answers,
                print,
                expect.as_deref(),
            );
        }
        Command::Review { item, as_of, .. } => {
            signals::catch();
            return review::review(&item, as_of.as_deref());
        }
        Command::Step { name, run, seconds } => {
            signals::catch();
            let Some((step, limit)) = review::steps().get(name.as_str()).copied() else {
                fail!("wooper: no step {name}")
            };
            // A step of a review on a provider runs in an environment of its own, which goes once
            // the step ends, however it ends.
            review::env_step::init(&name)?;
            let ended = step(&run, seconds.unwrap_or(limit));
            review::env_step::end();
            return ended;
        }
        Command::Fetch => {
            signals::catch();
            return poll::fetch(&config::Wooper::load()?);
        }
        Command::Poll => {
            signals::catch();
            return poll::poll(&config::Wooper::load()?);
        }
        Command::Request {
            text,
            queue,
            pick,
            rereview,
        } => {
            let wooper = config::Wooper::load()?;
            let printed = request::request(&wooper, &text.join(" "), queue, &pick, rereview)?;
            println!("{}", fsx::pretty(&printed));
            return Ok(());
        }
        Command::Details { run_id } => {
            config::load_checked()?;
            signals::catch();
            return details::command(&config::state_dir()?, &run_id);
        }
        Command::Sync {
            run,
            no_start,
            start_synced,
        } => {
            signals::catch();
            let starts = match (no_start, start_synced) {
                (true, _) => sync::Starts::None,
                (_, true) => sync::Starts::Synced,
                _ => sync::Starts::All,
            };
            return sync::command(&config::Wooper::load()?, run.as_deref(), starts);
        }
        Command::Start { item, pr_ref } => {
            let runs = refs_of(item, pr_ref, "start")?;
            return print_each(&runs, work::start(&config::Wooper::load()?, &runs)?);
        }
        Command::Select => {
            let wooper = config::Wooper::load()?;
            for item in select::select(&wooper.state, &config::Reviewed::of(&wooper.values))? {
                println!("{}", serde_json::to_string(&item)?);
            }
            return Ok(());
        }
        command => {
            let (config, _) = config::load_checked()?;
            let repos = &config::Reviewed::of(&config.values);
            let state = config::state_dir()?;
            match command {
                Command::Status { reviews } => {
                    let unset = status::unset(&config.values);
                    println!(
                        "{}",
                        fsx::pretty(&status::read_status(&state, repos, &unset, reviews)?)
                    )
                }
                Command::Show {
                    run_id,
                    file: Some(path),
                    side,
                    lines,
                    ..
                } => println!(
                    "{}",
                    fsx::pretty(&status::show_lines(
                        &state,
                        &run_id,
                        &path,
                        side.as_deref() == Some("base"),
                        lines.as_deref(),
                    )?)
                ),
                Command::Show {
                    run_id,
                    diff: Some(parts),
                    ..
                } => println!(
                    "{}",
                    fsx::pretty(&status::show_diff_parts(&state, &run_id, &parts)?)
                ),
                Command::Show {
                    run_id,
                    image: Some(n),
                    ..
                } => println!(
                    "{}",
                    fsx::pretty(&description::show_image(&state, &run_id, n)?)
                ),
                Command::Show {
                    run_id,
                    capture: Some(capture),
                    ..
                } => {
                    let bad = || {
                        fsx::Exit::new(
                            1,
                            "wooper-show: --capture takes a capture's number, a frame's number, and base or head",
                        )
                    };
                    let n = capture[0].parse().map_err(|_| bad())?;
                    let frame = capture[1].parse().map_err(|_| bad())?;
                    println!(
                        "{}",
                        fsx::pretty(&capture::show_frame(
                            &state,
                            &run_id,
                            n,
                            frame,
                            &capture[2]
                        )?)
                    )
                }
                Command::Show {
                    run_id,
                    asks: true,
                    chat,
                    before,
                    limit,
                    ..
                } => {
                    let window = eevee_chat::store::Window {
                        before,
                        after: None,
                        limit: limit.map_or(eevee_chat::store::WINDOW_DEFAULT, |n| n as usize),
                    };
                    let shown = status::show_asks(
                        &state,
                        &run_id,
                        &window,
                        chat.as_deref(),
                        &config.values,
                    )?;
                    println!("{}", fsx::pretty(&shown));
                }
                Command::Show {
                    run_id,
                    versions: true,
                    ..
                } => println!(
                    "{}",
                    fsx::pretty(&status::show_versions(&state, repos, &run_id)?)
                ),
                Command::Show {
                    run_id,
                    activity: true,
                    ..
                } => println!("{}", fsx::pretty(&status::show_activity(&state, &run_id)?)),
                Command::Show { run_id, .. } => println!(
                    "{}",
                    fsx::pretty(&status::show_review(
                        &state,
                        &run_id,
                        &config::github_login(&config.values),
                        &config.values,
                    )?)
                ),
                Command::Draft { args } => submit::draft(&state, &args)?,
                Command::Submit {
                    run_id,
                    posted_by_hand: true,
                    ..
                } => submit::posted_by_hand(&state, &run_id)?,
                Command::Submit {
                    run_id,
                    print,
                    expect,
                    post_only: true,
                    ..
                } => submit::post_only(
                    &state,
                    &run_id,
                    &config::github_login(&config.values),
                    print,
                    expect.as_deref(),
                )?,
                Command::Submit {
                    run_id,
                    print,
                    allow_mentions,
                    approve_anyway,
                    expect,
                    with_fixes,
                    ..
                } => submit::submit(
                    &state,
                    &run_id,
                    &config::github_login(&config.values),
                    &submit::SubmitFlags {
                        print,
                        allow_mentions,
                        approve_anyway,
                        expect,
                        with_fixes,
                    },
                )?,
                Command::ReviewMessage {
                    action: ReviewMessageAction::Show { run_id },
                } => println!("{}", fsx::pretty(&review_message::show(&state, &run_id)?)),
                Command::ReviewMessage {
                    action:
                        ReviewMessageAction::Edit {
                            run_id,
                            text,
                            file,
                            was,
                            print,
                            expect,
                        },
                } => review_message::edit(
                    &state,
                    &run_id,
                    &review_message::Message {
                        text,
                        file,
                        print,
                        expect,
                    },
                    was.as_deref(),
                )?,
                Command::ReviewMessage {
                    action:
                        ReviewMessageAction::Comment {
                            run_id,
                            text,
                            file,
                            print,
                            expect,
                        },
                } => review_message::comment(
                    &state,
                    &run_id,
                    &review_message::Message {
                        text,
                        file,
                        print,
                        expect,
                    },
                )?,
                Command::ReviewDecision {
                    action: ReviewDecisionAction::Show { run_id },
                } => println!("{}", fsx::pretty(&review_decision::show(&state, &run_id)?)),
                Command::ReviewDecision {
                    action:
                        ReviewDecisionAction::Approve {
                            run_id,
                            message,
                            file,
                            head,
                            print,
                            expect,
                        },
                } => review_decision::approve(
                    &state,
                    &run_id,
                    &config::github_login(&config.values),
                    &review_message::Message {
                        text: message,
                        file,
                        print,
                        expect,
                    },
                    head.as_deref(),
                )?,
                Command::ReviewDecision {
                    action:
                        ReviewDecisionAction::Withdraw {
                            run_id,
                            message,
                            file,
                            print,
                            expect,
                        },
                } => review_decision::withdraw(
                    &state,
                    &run_id,
                    &review_message::Message {
                        text: message,
                        file,
                        print,
                        expect,
                    },
                )?,
                Command::Reviews {
                    since,
                    past,
                    query,
                    limit,
                    cursor,
                } => {
                    let since = since.as_deref().map(status::since_time).transpose()?;
                    let login = config::github_login(&config.values);
                    let wanted = if past {
                        status::Wanted::Past {
                            query: query.as_deref().unwrap_or(""),
                            limit: limit.map_or(status::PAST_LIMIT, |n| n as usize),
                            cursor: cursor.as_deref(),
                        }
                    } else {
                        status::Wanted::Reviews
                    };
                    let listed = status::list_reviews(&state, repos, &login, since, wanted)?;
                    println!("{}", fsx::pretty(&listed))
                }
                Command::Rerun { item, pr_ref, full } => {
                    // Each rerun is queued first, then wooper run is asked once to start them all.
                    let runs = refs_of(item, pr_ref, "rerun")?;
                    let queued: Vec<Result<work::Rerun>> = runs
                        .iter()
                        .map(|run| work::rerun(&state, run, full))
                        .collect();
                    let items: Vec<fsx::Object> = queued
                        .iter()
                        .filter_map(|r| r.as_ref().ok().map(|r| r.item.clone()))
                        .collect();
                    // A rerun starts next, ahead of the order the user set; a failed write only leaves
                    // the PR at its place in that order.
                    let prs: Vec<String> = items.iter().map(round::pr_of).collect();
                    let _ = queue_order::forget(&state, &prs);
                    let mut starts = if items.is_empty() {
                        vec![]
                    } else {
                        round::start_now(&state, &items)
                    }
                    .into_iter();
                    let done = queued
                        .into_iter()
                        .map(|r| r.map(|r| r.line(starts.next().unwrap_or(round::Start::Pending))))
                        .collect();
                    print_each(&runs, done)?
                }
                Command::Stop { item, pr_ref } => {
                    each(&refs_of(item, pr_ref, "stop")?, |r| work::stop(&state, r))?
                }
                Command::Park { item, pr_ref, undo } => {
                    each(&refs_of(item, pr_ref, "park")?, |r| {
                        work::park(&state, r, undo)
                    })?
                }
                Command::Done { item, pr_ref, undo } => {
                    each(&refs_of(item, pr_ref, "done")?, |r| {
                        work::done(&state, r, undo)
                    })?
                }
                Command::Remove { item, pr_ref, undo } => {
                    each(&refs_of(item, pr_ref, "remove")?, |r| {
                        work::remove(&state, r, undo, &|| status::queued(&state, repos))
                    })?
                }
                Command::Unqueue { item, pr_ref } => {
                    each(&refs_of(item, pr_ref, "unqueue")?, |r| {
                        queue_order::unqueue(&state, r, || status::queued(&state, repos))
                    })?
                }
                Command::Queue {
                    action:
                        QueueAction::Move {
                            pr,
                            before,
                            after,
                            top,
                            bottom: _,
                            json,
                        },
                } => {
                    let place = match (before, after, top) {
                        (Some(other), _, _) => queue_order::Place::Before(other),
                        (None, Some(other), _) => queue_order::Place::After(other),
                        (None, None, true) => queue_order::Place::Top,
                        (None, None, false) => queue_order::Place::Bottom,
                    };
                    let schedule = config::read_schedule(&config.values)?;
                    let moved = queue_order::move_pr(&state, &pr, &place, &schedule, || {
                        status::queued(&state, repos)
                    })?;
                    // wooper run, or the round it runs, takes the review it pulled into the round's
                    // queue within moments; this waits for that, so wooper status agrees once it ends.
                    if let Some(item) = &moved.pulled {
                        round::start_now(&state, std::slice::from_ref(item));
                    }
                    println!("{}", queue_order::moved_text(&pr, &place, &moved, json));
                }
                Command::Pause => {
                    std::fs::create_dir_all(&state)?;
                    std::fs::write(state.join("paused"), "")?;
                }
                Command::Resume => {
                    let _ = std::fs::remove_file(state.join("paused"));
                }
                Command::Restart => round::restart(&state)?,
                Command::Check { .. } if config::github_login(&config.values).is_empty() => {
                    fail!(
                        "wooper-check: no round polls until you set your GitHub login in Settings"
                    )
                }
                Command::Check { .. } => check::check(&state)?,
                _ => unreachable!(),
            }
        }
    }
    Ok(())
}

/// The usage line each command prints for arguments it does not take.
fn usage(command: &str) -> Option<&'static str> {
    Some(match command {
        "status" => "usage: wooper status [--reviews]",
        "processes" => "usage: wooper processes [--json] | --stop <id> | --clear",
        "show" => {
            "usage: wooper show <run-id> [--asks [--chat <id> [--before <seq>]] [--limit <n>] | --activity | --versions | --diff <parts> | --image <n> | --capture <n> <frame> base|head | --file <path> [--side head|base] [--lines <first>-<last>]]"
        }
        "details" => "usage: wooper details <run-id>",
        "draft" => submit::DRAFT_USAGE,
        "submit" => {
            "wooper-submit: usage: wooper submit <run-id> [--print] [--allow-mentions] [--approve-anyway] [--with-fixes] [--expect <fingerprint>] | <run-id> --post-only [--print | --expect <fingerprint>] | <run-id> --posted-by-hand"
        }
        "reviews" => {
            "usage: wooper reviews [--since <time>] [--past [--query <text>] [--limit <n>] [--cursor <next_cursor>]]"
        }
        "review-message" => {
            "usage: wooper review-message show <run-id> | edit <run-id> (<text> | --file <path>) [--was <sha256>] [--print] [--expect <fingerprint>] | comment <run-id> (<text> | --file <path>) [--print] [--expect <fingerprint>]"
        }
        "rerun" => {
            "usage: wooper rerun (<ref> | --item <ref>...) [--full], a ref being a run ID or owner/repo#123"
        }
        "stop" => {
            "usage: wooper stop (<ref> | --item <ref>...), a ref being a run ID or owner/repo#123"
        }
        "park" => {
            "usage: wooper park (<ref> | --item <ref>...) [--undo], a ref being a run ID or owner/repo#123"
        }
        "done" => {
            "usage: wooper done (<ref> | --item <ref>...) [--undo], a ref being a run ID or owner/repo#123"
        }
        "remove" => {
            "usage: wooper remove (<ref> | --item <ref>...) [--undo], a ref being a run ID or owner/repo#123"
        }
        "unqueue" => {
            "usage: wooper unqueue (<ref> | --item <ref>...), a ref being owner/repo#123 or a run ID"
        }
        "queue" => {
            "usage: wooper queue move <owner/repo#123> (--before <owner/repo#123> | --after <owner/repo#123> | --top | --bottom) [--json]"
        }
        "settings" => "usage: wooper settings get | set <json>",
        "sync" => "usage: wooper sync [--run <run-id>]",
        "sandbox" => sandbox_check::USAGE,
        "start" => {
            "usage: wooper start (<ref> | --item <ref>...), a ref being a run ID or owner/repo#123"
        }
        "cache" => "usage: wooper cache clear",
        "check-overview" => "usage: wooper check-overview <overview.json or run directory>",
        "clean" => "usage: wooper clean [--devin-sessions] [--yes]",
        "backfill" => "usage: wooper backfill [--quiet]",
        "request" => {
            "usage: wooper request <PR links, stack links, owner/repo#123, #123, or a description> [--queue] [--pick <owner/repo#123>]..."
        }
        "review" => "wooper-review: usage: wooper review <work-item.json> [--as-of <time>]",
        _ => return None,
    })
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(e) if e.use_stderr() => {
            match args.get(1).and_then(|c| usage(&c.to_string_lossy())) {
                Some(line) => eprintln!("{line}"),
                None => {
                    let _ = e.print();
                }
            }
            return ExitCode::from(1);
        }
        Err(e) => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
    };
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(exit) => {
            if !exit.message.is_empty() {
                eprintln!("{}", exit.message);
            }
            ExitCode::from(exit.code as u8)
        }
    }
}
